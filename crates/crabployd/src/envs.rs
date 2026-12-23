//! Server envs (ADR 0029): the API handlers for `crabploy env ...` and the rule that says what a
//! running version still needs. Values are sealed in the store (`envcrypt`); nothing here writes
//! one to a log, an audit entry or an error message.

use std::sync::Arc;

use crabploy_types::{
    build_secret_warning, can, code, default_scope, looks_secret, validate_build_arg_name,
    validate_env_key, Action, EnvChangeResponse, EnvChanges, EnvInfo, EnvListResponse, EnvScope,
    EnvTarget, EnvValue, ErrorBody, MissingEnv, PreviewNeeds, MAX_ENV_KEYS, MAX_ENV_TOTAL_BYTES,
    MAX_ENV_VALUE_BYTES,
};
use hyper::body::Incoming;
use hyper::{Request, Response, StatusCode};

use crate::accounts::{record, Identity, PeerIp};
use crate::api::{error, error_for, json, read_json, refuse, ApiBody};
use crate::state::State;
use crate::store::{DeployRow, EnvRenameRow, EnvRow, RenameRefused};
use crate::util::rfc3339;

fn bad(msg: impl Into<String>) -> Response<ApiBody> {
    error_for(ErrorBody::new(code::BAD_REQUEST, msg))
}

fn internal(e: impl std::fmt::Display) -> Response<ApiBody> {
    // a store error can name a row, never a value
    error_for(ErrorBody::new(code::INTERNAL, e.to_string()))
}

/// An app name in a URL: the names Crabploy makes (letters, digits, `-`, `_`, `.`).
fn valid_app(app: &str) -> bool {
    !app.is_empty()
        && app.len() <= 80
        && app
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// The store key of an app's server envs: its root id (ADR 0045). Accepts the display name of a
/// single app, of a group, or a preview; falls back to the name itself before the first deploy.
pub fn env_source(state: &State, app: &str) -> String {
    if let Ok(Some(row)) = state.store.get_app(app) {
        if !row.spec.id.is_empty() {
            return crabploy_types::env_source_name(&row.spec);
        }
    }
    if let Ok(list) = state.store.list_group(app) {
        if let Some(row) = list.first() {
            if !row.spec.id.is_empty() {
                return crabploy_types::env_source_name(&row.spec);
            }
        }
    }
    app.to_owned()
}

fn query_flag(query: Option<&str>, name: &str) -> bool {
    query
        .unwrap_or("")
        .split('&')
        .any(|kv| kv == name || kv == format!("{name}=1") || kv == format!("{name}=true"))
}

/// What the running version of an app needs to pick up changes to its server envs:
/// `rebuild` (a build-scope change, for a service that builds on the server), `restart` (a
/// runtime change), or nothing. A preview deployment is measured against the preview target's
/// revisions, production against production's: changing a preview-only value never asks
/// production for anything.
pub fn needs(state: &State, live: &DeployRow) -> &'static str {
    let source = crabploy_types::env_source_name(&live.spec);
    let target = EnvTarget::of_spec(&live.spec);
    let Ok((runtime, build)) = state.store.env_revs(&source, target) else {
        return "";
    };
    if live.spec.build.is_some() && build != live.build_rev {
        "rebuild"
    } else if runtime != live.runtime_rev {
        "restart"
    } else {
        ""
    }
}

fn needs_of_app(state: &State, app: &str) -> String {
    state
        .store
        .get_app(app)
        .ok()
        .flatten()
        .and_then(|row| row.live_deploy)
        .and_then(|id| state.store.get_deploy(&id).ok().flatten())
        .map(|live| needs(state, &live).to_owned())
        .unwrap_or_default()
}

/// The preview deployments of `app` that are behind its server envs.
fn previews_needing(state: &State, app: &str) -> Vec<PreviewNeeds> {
    let mut out = Vec::new();
    let source = env_source(state, app);
    for row in state.store.list_previews().unwrap_or_default() {
        if crabploy_types::env_source_name(&row.spec) != source {
            continue;
        }
        let Some(live) = row
            .live_deploy
            .as_ref()
            .and_then(|id| state.store.get_deploy(id).ok().flatten())
        else {
            continue;
        };
        let n = needs(state, &live);
        if !n.is_empty() {
            out.push(PreviewNeeds {
                name: row.spec.name.clone(),
                preview: row.spec.preview.clone(),
                needs: n.to_owned(),
            });
        }
    }
    out
}

/// The names `app`'s newest deploy was told are required (its `.env.schema`, sent with the
/// deploy as names) that have no value for `target`: that deploy did not send one, and `server`
/// (the server envs of the app it takes them from) has none that applies.
fn unset_required(state: &State, app: &str, target: EnvTarget, server: &[EnvRow]) -> Vec<String> {
    let Some(newest) = state
        .store
        .list_deploys(app)
        .ok()
        .and_then(|d| d.into_iter().next())
    else {
        return Vec::new();
    };
    newest
        .spec
        .required_env
        .iter()
        .filter(|k| {
            !newest.sent_env.contains_key(*k)
                && !server
                    .iter()
                    .any(|r| &r.key == *k && r.target.applies_to(target))
        })
        .cloned()
        .collect()
}

/// What `GET /v1/apps/{app}/envs` reports as missing: for an app, its production and its
/// preview deployments; for a preview deployment, itself. Only names declared as required.
fn missing_of(state: &State, app: &str) -> Vec<MissingEnv> {
    let Some(row) = state.store.get_app(app).ok().flatten() else {
        return Vec::new();
    };
    if !row.spec.preview.is_empty() {
        let source = crabploy_types::env_source_name(&row.spec);
        let server = state.store.env_list(&source).unwrap_or_default();
        return unset_required(state, app, EnvTarget::Preview, &server)
            .into_iter()
            .map(|key| MissingEnv {
                key,
                target: EnvTarget::Preview,
                previews: vec![row.spec.preview.clone()],
            })
            .collect();
    }
    let source = env_source(state, app);
    let server = state.store.env_list(&source).unwrap_or_default();
    let mut out: Vec<MissingEnv> = unset_required(state, app, EnvTarget::Production, &server)
        .into_iter()
        .map(|key| MissingEnv {
            key,
            target: EnvTarget::Production,
            previews: Vec::new(),
        })
        .collect();
    let mut previews = state.store.list_previews().unwrap_or_default();
    previews.retain(|p| crabploy_types::env_source_name(&p.spec) == source);
    previews.sort_by(|a, b| a.spec.preview.cmp(&b.spec.preview));
    for p in previews {
        for key in unset_required(state, &p.spec.name, EnvTarget::Preview, &server) {
            match out
                .iter_mut()
                .find(|m| m.key == key && m.target == EnvTarget::Preview)
            {
                Some(m) => m.previews.push(p.spec.preview.clone()),
                None => out.push(MissingEnv {
                    key,
                    target: EnvTarget::Preview,
                    previews: vec![p.spec.preview.clone()],
                }),
            }
        }
    }
    out
}

/// `KEY` for a variable that applies everywhere, `KEY (preview)` for one target.
pub fn label(key: &str, target: EnvTarget) -> String {
    if target == EnvTarget::All {
        key.to_owned()
    } else {
        format!("{key} ({})", target.as_str())
    }
}

/// The answer for a name that is not there (for the target that was named).
fn no_variable(app: &str, key: &str, target: Option<EnvTarget>) -> Response<ApiBody> {
    error(
        StatusCode::NOT_FOUND,
        ErrorBody::new(
            code::NOT_FOUND,
            match target {
                Some(t) => format!("{app} has no variable {key} for {}", t.as_str()),
                None => format!("{app} has no variable {key}"),
            },
        ),
    )
}

/// The refusal for a name that exists for several targets when one was not named.
fn ambiguous(key: &str, targets: &[EnvTarget]) -> Response<ApiBody> {
    let list: Vec<&str> = targets.iter().map(|t| t.as_str()).collect();
    error_for(
        ErrorBody::new(
            code::BAD_REQUEST,
            format!(
                "{key} exists for several targets ({}): say which with --target",
                list.join(", ")
            ),
        )
        .hint("For example `--target production`. `--target all` means the value that applies to both."),
    )
}

/// `GET /v1/apps/{app}/envs[?reveal=1]`: names and scope for every role; values only with
/// `reveal` and a role that may read them.
pub fn list(
    state: &Arc<State>,
    who: &Identity,
    ip: &PeerIp,
    app: &str,
    query: Option<&str>,
) -> Response<ApiBody> {
    if !valid_app(app) {
        return bad("that is not an app name");
    }
    let reveal = query_flag(query, "reveal");
    if reveal && !can(who.role, Action::EnvRead) {
        return refuse(state, who, ip, "env.read", app, Action::EnvRead);
    }
    let source = env_source(state, app);
    let rows = match state.store.env_list(&source) {
        Ok(r) => r,
        Err(e) => return internal(e),
    };
    // every row opened, one by one, so each value is paired with its own target
    let mut revealed: Vec<(String, EnvTarget, String)> = Vec::new();
    if reveal {
        for r in &rows {
            match state.store.env_rows_of(&source, &r.key) {
                Ok(v) => revealed.extend(
                    v.into_iter()
                        .filter(|(t, ..)| *t == r.target)
                        .map(|(t, _, v)| (r.key.clone(), t, v)),
                ),
                Err(e) => return internal(e),
            }
        }
    }
    let envs: Vec<EnvInfo> = rows
        .into_iter()
        .map(|r| {
            let value = revealed
                .iter()
                .find(|(k, t, ..)| *k == r.key && *t == r.target)
                .map(|(.., v)| v.clone());
            EnvInfo {
                key: r.key,
                scope: r.scope,
                target: r.target,
                updated_by: r.updated_by,
                updated_at: rfc3339(r.updated_at),
                value,
            }
        })
        .collect();
    if reveal {
        record(
            state,
            Some(who),
            ip,
            "env.read",
            app,
            "ok",
            &format!("{} values revealed", envs.len()),
        );
    }
    json(
        StatusCode::OK,
        &EnvListResponse {
            ok: true,
            app: app.to_owned(),
            envs,
            needs: needs_of_app(state, app),
            previews: previews_needing(state, app),
            missing: missing_of(state, app),
        },
    )
}

/// `GET /v1/apps/{app}/envs/{key}[?target=T]`: one value (roles that may read values). A name that
/// exists for several targets needs `target`.
pub fn get(
    state: &Arc<State>,
    who: &Identity,
    ip: &PeerIp,
    app: &str,
    key: &str,
    query: Option<&str>,
) -> Response<ApiBody> {
    if !valid_app(app) || validate_env_key(key).is_err() {
        return bad("that is not an app or variable name");
    }
    if !can(who.role, Action::EnvRead) {
        return refuse(state, who, ip, "env.read", app, Action::EnvRead);
    }
    let wanted = query
        .unwrap_or("")
        .split('&')
        .find_map(|kv| kv.strip_prefix("target="))
        .and_then(EnvTarget::parse);
    let source = env_source(state, app);
    let rows = match state.store.env_rows_of(&source, key) {
        Ok(r) => r,
        Err(e) => return internal(e),
    };
    let row = match (wanted, rows.as_slice()) {
        (_, []) => None,
        (Some(t), _) => rows.iter().find(|(x, ..)| *x == t),
        (None, [one]) => Some(one),
        (None, many) => {
            let targets: Vec<EnvTarget> = many.iter().map(|(t, ..)| *t).collect();
            return ambiguous(key, &targets);
        }
    };
    match row {
        Some((target, scope, value)) => {
            record(
                state,
                Some(who),
                ip,
                "env.read",
                app,
                "ok",
                &label(key, *target),
            );
            json(
                StatusCode::OK,
                &EnvValue {
                    ok: true,
                    key: key.to_owned(),
                    scope: *scope,
                    target: *target,
                    value: value.clone(),
                },
            )
        }
        None => no_variable(app, key, wanted),
    }
}

/// `PUT /v1/apps/{app}/envs` (a role that may edit envs): add, change, rename and remove in one
/// step.
pub async fn change(
    state: Arc<State>,
    who: &Identity,
    ip: &PeerIp,
    app: &str,
    req: Request<Incoming>,
) -> Response<ApiBody> {
    if !valid_app(app) {
        return bad("that is not an app name");
    }
    let body: EnvChanges = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    if body.set.is_empty() && body.remove.is_empty() && body.rename.is_empty() {
        return bad("nothing to change");
    }
    let source = env_source(&state, app);
    let existing = match state.store.env_list(&source) {
        Ok(r) => r,
        Err(e) => return internal(e),
    };
    let mut warnings = Vec::new();
    let mut renames: Vec<EnvRenameRow> = Vec::new();
    for r in &body.rename {
        if let Err(m) = validate_env_key(&r.key).and_then(|()| validate_env_key(&r.to)) {
            return bad(m);
        }
        let rows: Vec<&EnvRow> = existing
            .iter()
            .filter(|e| e.key == r.key && r.target.is_none_or(|t| t == e.target))
            .collect();
        let row = match rows.as_slice() {
            [] => return no_variable(app, &r.key, r.target),
            [one] => one,
            many => {
                let targets: Vec<EnvTarget> = many.iter().map(|e| e.target).collect();
                return ambiguous(&r.key, &targets);
            }
        };
        if r.scope.unwrap_or(row.scope) == EnvScope::Build {
            if let Err(m) = validate_build_arg_name(&r.to) {
                return bad(m);
            }
            if looks_secret(&r.to) {
                warnings.push(build_secret_warning(&r.to));
            }
        }
        renames.push(EnvRenameRow {
            key: r.key.clone(),
            to: r.to.clone(),
            target: row.target,
            to_target: r.to_target.unwrap_or(row.target),
            scope: r.scope,
        });
    }
    let mut sets: Vec<(String, String, EnvScope, EnvTarget)> = Vec::new();
    for s in &body.set {
        if let Err(m) = validate_env_key(&s.key) {
            return bad(m);
        }
        if s.value.len() > MAX_ENV_VALUE_BYTES || s.value.contains('\0') {
            return bad(format!(
                "the value of {} is too long (at most {} bytes) or contains a NUL",
                s.key, MAX_ENV_VALUE_BYTES
            ));
        }
        // an explicit scope wins, then the scope the name already has for this target, then the
        // default
        let scope = s
            .scope
            .or_else(|| {
                existing
                    .iter()
                    .find(|e| e.key == s.key && e.target == s.target)
                    .map(|e| e.scope)
            })
            .unwrap_or_else(|| default_scope(&s.key));
        if scope == EnvScope::Build {
            if let Err(m) = validate_build_arg_name(&s.key) {
                return bad(m);
            }
            let warning = build_secret_warning(&s.key);
            if looks_secret(&s.key) && !warnings.contains(&warning) {
                warnings.push(warning);
            }
        }
        if sets.iter().any(|(k, .., t)| *k == s.key && *t == s.target) {
            return bad(format!(
                "{} is set twice for {} in one request",
                s.key,
                s.target.as_str()
            ));
        }
        sets.push((s.key.clone(), s.value.clone(), scope, s.target));
    }
    // a removal names the row; without a target it must be the only row of that name
    let mut removes: Vec<(String, EnvTarget)> = Vec::new();
    for r in &body.remove {
        if let Err(m) = validate_env_key(&r.key) {
            return bad(m);
        }
        let targets: Vec<EnvTarget> = existing
            .iter()
            .filter(|e| e.key == r.key)
            .map(|e| e.target)
            .collect();
        match (r.target, targets.as_slice()) {
            (Some(t), _) => removes.push((r.key.clone(), t)),
            (None, []) => {}
            (None, [one]) => removes.push((r.key.clone(), *one)),
            (None, many) => return ambiguous(&r.key, many),
        }
    }
    // limits: the number of variables and the total size after the change
    let mut keys: std::collections::BTreeSet<(String, EnvTarget)> =
        existing.iter().map(|e| (e.key.clone(), e.target)).collect();
    for r in &removes {
        keys.remove(r);
    }
    for (k, .., t) in &sets {
        keys.insert((k.clone(), *t));
    }
    if keys.len() > MAX_ENV_KEYS {
        return bad(format!(
            "an app can have at most {MAX_ENV_KEYS} server envs"
        ));
    }
    let total: usize = sets.iter().map(|(k, v, ..)| k.len() + v.len()).sum();
    if total > MAX_ENV_TOTAL_BYTES {
        return bad(format!(
            "that is more than {} KiB of values in one request",
            MAX_ENV_TOTAL_BYTES / 1024
        ));
    }
    let changed = match state.store.env_change_renaming(
        &source,
        &renames,
        &sets,
        &removes,
        &who.username,
        state.now(),
    ) {
        Ok(c) => c,
        Err(e) => return internal(e),
    };
    match &changed.refused {
        Some(RenameRefused::Missing(key, t)) => return no_variable(app, key, Some(*t)),
        Some(RenameRefused::Taken(key, t)) => {
            return error_for(
                ErrorBody::new(
                    code::BAD_REQUEST,
                    format!(
                        "{key} already exists for {}. Nothing was changed.",
                        t.in_words()
                    ),
                )
                .hint("Pick another name or target, or remove that one first."),
            )
        }
        None => {}
    }
    // the audit log says who changed which NAMES, never a value
    let scope_of = |k: &str, t: EnvTarget| {
        sets.iter()
            .find(|(n, _, _, tt)| n == k && *tt == t)
            .map(|(_, _, s, _)| *s)
            // only its scope changed
            .or_else(|| renames.iter().find(|r| r.to == k && r.target == t)?.scope)
            .map(EnvScope::as_str)
            .unwrap_or("")
    };
    // one entry each for the rows with a new name and those that only changed target
    for (action, renamed) in [("env.rename", true), ("env.move", false)] {
        let rows: Vec<String> = changed
            .moved
            .iter()
            .filter(|m| (m.key != m.to) == renamed)
            .map(|m| {
                let name = if renamed {
                    format!("{} -> {}", m.key, m.to)
                } else {
                    m.key.clone()
                };
                let target = if m.target == m.to_target {
                    m.target.as_str().to_owned()
                } else {
                    format!("{} -> {}", m.target.as_str(), m.to_target.as_str())
                };
                format!("{name} ({}, {target})", m.scope.as_str())
            })
            .collect();
        if !rows.is_empty() {
            record(&state, Some(who), ip, action, app, "ok", &rows.join(", "));
        }
    }
    if !changed.set.is_empty() {
        let names: Vec<String> = changed
            .set
            .iter()
            .map(|(k, t)| format!("{k} ({}, {})", scope_of(k, *t), t.as_str()))
            .collect();
        record(
            &state,
            Some(who),
            ip,
            "env.set",
            app,
            "ok",
            &names.join(", "),
        );
    }
    if !changed.removed.is_empty() {
        let names: Vec<String> = changed.removed.iter().map(|(k, t)| label(k, *t)).collect();
        record(
            &state,
            Some(who),
            ip,
            "env.rm",
            app,
            "ok",
            &names.join(", "),
        );
    }
    json(
        StatusCode::OK,
        &EnvChangeResponse {
            ok: true,
            app: app.to_owned(),
            set: changed.set.iter().map(|(k, t)| label(k, *t)).collect(),
            removed: changed.removed.iter().map(|(k, t)| label(k, *t)).collect(),
            renamed: changed
                .moved
                .iter()
                .filter(|m| m.key != m.to)
                .map(|m| format!("{} to {}", m.key, label(&m.to, m.to_target)))
                .collect(),
            moved: changed
                .moved
                .iter()
                .filter(|m| m.target != m.to_target)
                .map(|m| {
                    format!(
                        "{} from {} to {}",
                        m.to,
                        m.target.as_str(),
                        m.to_target.as_str()
                    )
                })
                .collect(),
            needs: needs_of_app(&state, app),
            previews: previews_needing(&state, app),
            warnings,
        },
    )
}
