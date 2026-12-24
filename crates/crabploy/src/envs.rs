//! `crabploy env ls | get | set | rm | edit | pull | push` and `crabploy restart`: server envs
//! (ADR 0029). Values travel only over the TLS API. Nothing here prints a value unless the person
//! asked for it (`get`, `pull`, `ls --reveal`, or the file they are editing), and a masked diff is
//! all `edit` and `push` show about what changed.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use crabploy_types::{
    build_secret_warning, default_scope, exit, looks_secret, masked, service_app_name,
    validate_env_key, EnvChangeResponse, EnvChanges, EnvListResponse, EnvRemove, EnvRename,
    EnvScope, EnvSet, EnvTarget, EnvValue,
};
use hyper::Method;

use crate::appfile::AppFile;
use crate::cli::{api_failure, run_stream, Cli, EnvAction, EnvApp};
use crate::http::Api;
use crate::output::Out;
use crate::{input, wait};

// ---- which app ------------------------------------------------------------------------------

/// The app name the server keeps the envs under: `--app`, or the name in crabploy.toml. A
/// multi-service app keeps its envs per service, so `--service` is needed there.
fn resolve_app(out: &Out, t: &EnvApp) -> Result<String, i32> {
    if let Some(app) = &t.app {
        return Ok(match &t.service {
            Some(s) => service_app_name(app, s),
            None => app.clone(),
        });
    }
    let file = AppFile::load(&t.file).map_err(|m| {
        out.fail(
            "usage",
            m,
            Some("Run this next to crabploy.toml, or name the app with --app."),
        )
    })?;
    if file.services.is_empty() {
        if t.service.is_some() {
            return Err(out.fail(
                "usage",
                format!(
                    "{} is not a multi-service app, so --service does not apply",
                    file.name
                ),
                None,
            ));
        }
        return Ok(file.name);
    }
    let names: Vec<&str> = file.services.keys().map(String::as_str).collect();
    match &t.service {
        Some(s) if names.contains(&s.as_str()) => Ok(service_app_name(&file.name, s)),
        Some(s) => Err(out.fail(
            "usage",
            format!("{} has no service {s:?}", file.name),
            Some(&format!("Its services: {}", names.join(", "))),
        )),
        None => Err(out.fail(
            "usage",
            format!(
                "{} has several services and each keeps its own server envs: pick one with --service",
                file.name
            ),
            Some(&format!("Its services: {}", names.join(", "))),
        )),
    }
}

// ---- dotenv text ------------------------------------------------------------------------------

/// A value as it is written in a dotenv file: plain when it can be, otherwise double quoted with
/// `\\`, `\"` and `\n` escapes.
fn dotenv_value(v: &str) -> String {
    let plain = !v.is_empty()
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_./:@%+=,-".contains(c));
    if plain {
        return v.to_owned();
    }
    let mut out = String::from("\"");
    for c in v.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The text of a quoted value up to its closing quote, and what follows that quote. `None` when
/// `v` does not start with a quote, or the quote is never closed.
///
/// Single quotes: everything is literal (`'\''` is a quote inside). Double quotes: `\\`, `\"`,
/// `\n` and `\r` are escapes.
fn read_quoted(v: &str) -> Option<(String, &str)> {
    let quote = v.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let mut rest = &v[1..];
    let mut out = String::new();
    while let Some(c) = rest.chars().next() {
        if quote == '\'' && rest.starts_with("'\\''") {
            out.push('\'');
            rest = &rest[4..];
            continue;
        }
        rest = &rest[c.len_utf8()..];
        if c == quote {
            return Some((out, rest));
        }
        if c != '\\' || quote == '\'' {
            out.push(c);
            continue;
        }
        let Some(escaped) = rest.chars().next() else {
            out.push('\\');
            break;
        };
        rest = &rest[escaped.len_utf8()..];
        match escaped {
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            '"' | '\\' => out.push(escaped),
            other => {
                out.push('\\');
                out.push(other);
            }
        }
    }
    None
}

/// A value that sits on one line. Text after a closing quote (a comment) is ignored.
fn read_dotenv_value(raw: &str) -> String {
    let v = raw.trim();
    if let Some((value, _)) = read_quoted(v) {
        return value;
    }
    if let Some(rest) = v.strip_prefix('\'') {
        return rest.to_owned(); // never closed: take it as written
    }
    if v.starts_with('"') {
        return v.to_owned(); // never closed: take it as written
    }
    // unquoted: a trailing ` # comment` is not part of the value
    v.split_once(" #")
        .map(|(a, _)| a.trim_end())
        .unwrap_or(v)
        .to_owned()
}

/// A quoted value that closes on a later line (a private key): the value, and how many of
/// `following` it takes. Only a comment may come after its closing quote, so a forgotten quote
/// does not swallow the variables below it.
fn read_multiline_value(first: &str, following: &[&str]) -> Option<(String, usize)> {
    let first = first.trim_start();
    if !first.starts_with(['"', '\'']) || read_quoted(first).is_some() {
        return None;
    }
    let text = format!("{first}\n{}", following.join("\n"));
    let (value, rest) = read_quoted(&text)?;
    let after = rest.lines().next().unwrap_or("").trim();
    if !after.is_empty() && !after.starts_with('#') {
        return None;
    }
    let taken = text[..text.len() - rest.len()].matches('\n').count();
    Some((value, taken))
}

/// One line of a section marker: `# [runtime]` / `# [build]` (scope) or `# target: preview`.
enum Marker {
    Scope(EnvScope),
    Target(EnvTarget),
}

fn marker(line: &str) -> Option<Marker> {
    let body = line.trim().strip_prefix('#')?.trim();
    match body {
        "[runtime]" => return Some(Marker::Scope(EnvScope::Runtime)),
        "[build]" => return Some(Marker::Scope(EnvScope::Build)),
        _ => {}
    }
    let word = body.strip_prefix("target:")?.trim();
    EnvTarget::parse(word).map(Marker::Target)
}

/// One variable read from a dotenv file: name, value, the scope and the target its section marker
/// gave it (`None` when it sits above any marker).
pub type FileEntry = (String, String, Option<EnvScope>, Option<EnvTarget>);

/// Read dotenv text. Comments and blank lines are skipped, `export ` is allowed, and the marker
/// lines that `pull` and `edit` write set the scope (`# [runtime]`, `# [build]`) and the target
/// (`# target: production|preview|all`) of the names below them. A new `# target:` line resets the
/// scope. A quoted value may span lines. A name written twice for one target: the last one wins.
///
/// The dashboard reads a pasted `.env` by the same rules (`ui/src/dotenv.ts`); both are held to
/// `testdata/dotenv-cases.json`.
pub fn parse_env_file(text: &str) -> Vec<FileEntry> {
    let mut out: Vec<FileEntry> = Vec::new();
    let (mut scope, mut target) = (None, None);
    let lines: Vec<&str> = text.lines().collect();
    let mut next = 0;
    while let Some(raw) = lines.get(next) {
        next += 1;
        let line = raw.trim();
        match marker(line) {
            Some(Marker::Scope(s)) => {
                scope = Some(s);
                continue;
            }
            Some(Marker::Target(t)) => {
                target = Some(t);
                scope = None;
                continue;
            }
            None => {}
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line
            .strip_prefix("export ")
            .map(str::trim_start)
            .unwrap_or(line);
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        let name = name.trim();
        if validate_env_key(name).is_err() {
            continue;
        }
        let untrimmed = raw.split_once('=').map_or(value, |(_, v)| v);
        let value = match read_multiline_value(untrimmed, &lines[next..]) {
            Some((value, taken)) => {
                next += taken;
                value
            }
            None => read_dotenv_value(value),
        };
        out.retain(|(n, _, _, t)| !(n == name && *t == target));
        out.push((name.to_owned(), value, scope, target));
    }
    out
}

/// A variable as the server holds it.
pub type Row = (String, EnvTarget, EnvScope, String);

/// The envs as dotenv text with target and scope markers. `header` is for `env edit`: it adds a
/// comment and always shows the sections for `all`, so there is somewhere to type.
fn to_env_file(app: &str, rows: &[Row], header: bool) -> String {
    let mut s = String::new();
    if header {
        s.push_str(&format!(
            "# Server envs of {app}. `# target:` says which deployments a section is for\n# (all, production or preview); `# [build]` is build scope (baked into the image), the rest is\n# runtime. A name can appear once per target. Add, change or delete lines, then save.\n"
        ));
    }
    for target in [EnvTarget::All, EnvTarget::Production, EnvTarget::Preview] {
        let any = rows.iter().any(|(_, t, ..)| *t == target);
        if !any && !(header && target == EnvTarget::All) {
            continue;
        }
        s.push_str(&format!("# target: {}\n", target.as_str()));
        for scope in [EnvScope::Runtime, EnvScope::Build] {
            let group: Vec<_> = rows
                .iter()
                .filter(|(_, t, sc, _)| *t == target && *sc == scope)
                .collect();
            if group.is_empty() && !(header && target == EnvTarget::All) {
                continue;
            }
            s.push_str(&format!("# [{}]\n", scope.as_str()));
            for (k, _, _, v) in group {
                s.push_str(&format!("{k}={}\n", dotenv_value(v)));
            }
        }
    }
    s
}

// ---- helpers ------------------------------------------------------------------------------------

fn interactive() -> bool {
    input::at_terminal()
}

fn confirm(question: &str) -> bool {
    eprint!("{question} [y/N] ");
    let _ = std::io::stderr().flush();
    let mut s = String::new();
    let _ = std::io::stdin().read_line(&mut s);
    matches!(s.trim(), "y" | "Y" | "yes")
}

fn needs_line(needs: &str, app: &str, preview: Option<&str>) -> Option<String> {
    let (who, cmd_restart, cmd_deploy) = match preview {
        None => (
            app.to_owned(),
            format!("crabploy restart {app}"),
            "crabploy deploy".to_owned(),
        ),
        Some(label) => (
            format!("preview {label}"),
            format!("crabploy restart {app} --preview {label}"),
            format!("crabploy deploy --preview {label}"),
        ),
    };
    match needs {
        "restart" => Some(format!(
            "restart needed: {who} still runs with the old values. `{cmd_restart}` applies them without a rebuild."
        )),
        "rebuild" => Some(format!(
            "rebuild needed: {who} was built with the old build values. `{cmd_deploy}` rebuilds it."
        )),
        _ => None,
    }
}

/// One line per target for the names the app's `.env.schema` marks as required that have no
/// value there (the newest deploy sent none and no server env holds one).
fn missing_lines(missing: &[crabploy_types::MissingEnv]) -> Vec<String> {
    let mut out = Vec::new();
    for target in EnvTarget::EACH {
        let here: Vec<&crabploy_types::MissingEnv> =
            missing.iter().filter(|m| m.target == target).collect();
        if here.is_empty() {
            continue;
        }
        let names: Vec<&str> = here.iter().map(|m| m.key.as_str()).collect();
        let mut labels: Vec<&str> = here
            .iter()
            .flat_map(|m| m.previews.iter().map(String::as_str))
            .collect();
        labels.sort_unstable();
        labels.dedup();
        let whose = match target {
            EnvTarget::Preview => format!("previews ({})", labels.join(", ")),
            _ => "production".to_owned(),
        };
        out.push(format!(
            "missing: {} {} required by .env.schema, with no value for {whose}. `crabploy env set {}=... --target {}` adds it.",
            names.join(", "),
            if names.len() == 1 { "is" } else { "are" },
            names[0],
            target.as_str()
        ));
    }
    out
}

/// The `--target` words as one target, or `None` when none were given.
fn parse_targets(out: &Out, targets: &[String]) -> Result<Option<EnvTarget>, i32> {
    if targets.is_empty() {
        return Ok(None);
    }
    let mut v = Vec::new();
    for w in targets {
        match EnvTarget::parse(w) {
            Some(x) => v.push(x),
            None => {
                return Err(out.fail(
                    "usage",
                    format!("a target is production, preview or all, not {w:?}"),
                    Some(
                        "Repeat it to name both: `--target production --target preview` is `all`.",
                    ),
                ))
            }
        }
    }
    Ok(Some(EnvTarget::union(&v)))
}

/// A restart that follows a change: production when it is behind, and every preview deployment
/// that is behind on a runtime value. Anything that needs a rebuild is only pointed at.
async fn finish_change(out: &Out, api: &Api, app: &str, r: &EnvChangeResponse, apply: bool) -> i32 {
    if out.json {
        out.json_value(r);
    } else {
        if r.set.is_empty() && r.removed.is_empty() && r.renamed.is_empty() && r.moved.is_empty() {
            println!("Nothing changed: those values are already set.");
        }
        if !r.set.is_empty() {
            println!("Set {}.", r.set.join(", "));
        }
        if !r.renamed.is_empty() {
            println!("Renamed {}.", r.renamed.join(", "));
        }
        if !r.moved.is_empty() {
            println!("Moved {}.", r.moved.join(", "));
        }
        if !r.removed.is_empty() {
            println!("Removed {}.", r.removed.join(", "));
        }
        for w in &r.warnings {
            eprintln!("warning: {w}");
        }
    }
    settle(out, api, app, r, apply).await
}

/// The restarts a change asks for (`--apply`), or a line for each one that is still needed.
async fn settle(out: &Out, api: &Api, app: &str, r: &EnvChangeResponse, apply: bool) -> i32 {
    let mut code = exit::OK;
    if apply {
        if r.needs == "restart" {
            code = restart_app(out, api, app).await;
        }
        for p in r.previews.iter().filter(|p| p.needs == "restart") {
            if code != exit::OK {
                break;
            }
            code = restart_app(out, api, &p.name).await;
        }
    }
    if !out.json && code == exit::OK {
        let done = |needs: &str| apply && needs == "restart";
        if let Some(l) = needs_line(&r.needs, app, None).filter(|_| !done(&r.needs)) {
            println!("{l}");
        }
        for p in r.previews.iter().filter(|p| !done(&p.needs)) {
            if let Some(l) = needs_line(&p.needs, app, Some(&p.preview)) {
                println!("{l}");
            }
        }
    }
    code
}

async fn send_changes(
    out: &Out,
    api: &Api,
    app: &str,
    changes: &EnvChanges,
) -> Result<EnvChangeResponse, i32> {
    api.json::<EnvChangeResponse>(Method::PUT, &format!("/v1/apps/{app}/envs"), Some(changes))
        .await
        .map_err(|e| api_failure(out, e))
}

async fn restart_app(out: &Out, api: &Api, app: &str) -> i32 {
    if !out.json {
        println!("-> restarting {app} with the current server envs");
    }
    run_stream(
        out,
        api,
        &format!("/v1/apps/{app}/restart"),
        &serde_json::json!({}),
    )
    .await
    .0
}

/// `crabploy restart <app> [--service s] [--preview label]`.
pub async fn restart(
    out: &Out,
    api: &Api,
    app: &str,
    service: Option<&str>,
    preview: Option<&str>,
) -> i32 {
    // a preview's services are named from the renamed group, like `deploy --preview` makes them
    let base = match preview {
        Some(label) => crabploy_types::preview_name(app, label),
        None => app.to_owned(),
    };
    let name = match service {
        Some(s) => service_app_name(&base, s),
        None => base,
    };
    restart_app(out, api, &name).await
}

async fn fetch(out: &Out, api: &Api, app: &str, reveal: bool) -> Result<EnvListResponse, i32> {
    let path = format!(
        "/v1/apps/{app}/envs{}",
        if reveal { "?reveal=1" } else { "" }
    );
    api.json::<EnvListResponse>(Method::GET, &path, None::<&()>)
        .await
        .map_err(|e| api_failure(out, e))
}

// ---- commands -------------------------------------------------------------------------------------

pub async fn run(out: &Out, api: &Api, cli: &Cli, action: &EnvAction) -> i32 {
    match action {
        EnvAction::Init { .. } => unreachable!("`env init` is local"),
        EnvAction::Ls { target, reveal } => ls(out, api, target, *reveal).await,
        EnvAction::Get { key, target } => get(out, api, target, key).await,
        EnvAction::Set {
            pairs,
            target,
            build,
            runtime,
            apply,
        } => set(out, api, target, pairs, *build, *runtime, *apply).await,
        EnvAction::Rm {
            keys,
            target,
            apply,
        } => rm(out, api, target, keys, *apply).await,
        EnvAction::Mv {
            old,
            new,
            to,
            target,
            apply,
        } => {
            let new = new.as_deref().unwrap_or(old);
            mv(out, api, target, old, new, to, *apply).await
        }
        EnvAction::Edit { target, apply } => edit(out, api, cli, target, *apply).await,
        EnvAction::Pull {
            target,
            out: file,
            force,
        } => pull(out, api, target, file.as_deref(), *force).await,
        EnvAction::Push {
            target,
            from,
            prune,
            apply,
        } => push(out, api, cli, target, from.as_deref(), *prune, *apply).await,
    }
}

fn rows_of(r: &EnvListResponse) -> Vec<Row> {
    r.envs
        .iter()
        .map(|e| {
            (
                e.key.clone(),
                e.target,
                e.scope,
                e.value.clone().unwrap_or_default(),
            )
        })
        .collect()
}

async fn ls(out: &Out, api: &Api, t: &EnvApp, reveal: bool) -> i32 {
    let app = match resolve_app(out, t) {
        Ok(a) => a,
        Err(c) => return c,
    };
    let filter = match parse_targets(out, &t.targets) {
        Ok(f) => f,
        Err(c) => return c,
    };
    let mut r = match fetch(out, api, &app, reveal).await {
        Ok(r) => r,
        Err(c) => return c,
    };
    // `--target production` shows what applies to production: its own rows and the `all` rows;
    // `--target all` shows only the `all` rows
    if let Some(f) = filter {
        r.envs.retain(|e| match f {
            EnvTarget::All => e.target == EnvTarget::All,
            f => e.target.applies_to(f),
        });
        r.missing.retain(|m| f == EnvTarget::All || m.target == f);
    }
    if out.json {
        out.json_value(&r);
        return exit::OK;
    }
    if r.envs.is_empty() {
        println!("{app} has no server envs here yet. Add one with `crabploy env set KEY=value`.");
    } else if reveal {
        println!(
            "{:<28} {:<8} {:<8} {:<10} {:<20} VALUE",
            "NAME", "TARGET", "SCOPE", "BY", "UPDATED"
        );
    } else {
        println!(
            "{:<28} {:<8} {:<8} {:<10} UPDATED",
            "NAME", "TARGET", "SCOPE", "BY"
        );
    }
    for e in &r.envs {
        if reveal {
            println!(
                "{:<28} {:<8} {:<8} {:<10} {:<20} {}",
                e.key,
                e.target.short(),
                e.scope.as_str(),
                e.updated_by,
                e.updated_at,
                e.value.as_deref().unwrap_or("")
            );
        } else {
            println!(
                "{:<28} {:<8} {:<8} {:<10} {}",
                e.key,
                e.target.short(),
                e.scope.as_str(),
                e.updated_by,
                e.updated_at
            );
        }
    }
    if let Some(l) = needs_line(&r.needs, &app, None) {
        println!("{l}");
    }
    for p in &r.previews {
        if let Some(l) = needs_line(&p.needs, &app, Some(&p.preview)) {
            println!("{l}");
        }
    }
    for l in missing_lines(&r.missing) {
        println!("{l}");
    }
    exit::OK
}

async fn get(out: &Out, api: &Api, t: &EnvApp, key: &str) -> i32 {
    let app = match resolve_app(out, t) {
        Ok(a) => a,
        Err(c) => return c,
    };
    let target = match parse_targets(out, &t.targets) {
        Ok(f) => f,
        Err(c) => return c,
    };
    let q = target
        .map(|t| format!("?target={}", t.as_str()))
        .unwrap_or_default();
    match api
        .json::<EnvValue>(
            Method::GET,
            &format!("/v1/apps/{app}/envs/{key}{q}"),
            None::<&()>,
        )
        .await
    {
        Ok(v) => {
            if out.json {
                out.json_value(&v);
            } else {
                println!("{}", v.value);
                if v.value.is_empty() {
                    wait::say(&format!("note: {key} is set, to an empty value."));
                }
            }
            exit::OK
        }
        Err(e) => api_failure(out, e),
    }
}

/// The value of `KEY -`: one hidden line from a person, everything from a pipe (so a value may
/// have several lines). An empty one is refused: it is a slip far more often than a wish.
fn value_from_stdin(out: &Out, key: &str) -> Result<String, i32> {
    let fail = |m: String, hint: Option<&str>| Err(out.fail("usage", m, hint));
    let value = if interactive() {
        match input::hidden_line(&format!("Value for {key} (hidden), then Enter: ")) {
            Ok(v) => v,
            Err(e) => {
                return fail(
                    format!("no value read for {key}, nothing was changed: {e}"),
                    Some(&format!(
                        "For a value with several lines, use a file: `crabploy env set {key} - < FILE`."
                    )),
                )
            }
        }
    } else {
        match input::piped(&format!("the value of {key}")) {
            Ok(v) => v,
            Err(e) => {
                return fail(
                    format!("cannot read the value from standard input: {e}"),
                    None,
                )
            }
        }
    };
    // one trailing newline is the shell's, not part of the value
    let value = match value.strip_suffix('\n') {
        Some(v) => v.strip_suffix('\r').unwrap_or(v).to_owned(),
        None => value,
    };
    if value.is_empty() {
        return fail(
            format!("the value for {key} is empty, nothing was changed"),
            Some(&format!(
                "`crabploy env set {key}=` sets an empty value; `crabploy env rm {key}` removes it."
            )),
        );
    }
    Ok(value)
}

/// `KEY=value` pairs, or `KEY -` for a value read from standard input.
fn parse_pairs(out: &Out, pairs: &[String]) -> Result<(Vec<(String, String)>, bool), i32> {
    let mut sets = Vec::new();
    let mut on_command_line = false;
    let mut i = 0;
    while i < pairs.len() {
        let p = &pairs[i];
        if let Some((k, v)) = p.split_once('=') {
            if validate_env_key(k).is_err() {
                return Err(out.fail("usage", format!("{k:?} is not a variable name"), None));
            }
            sets.push((k.to_owned(), v.to_owned()));
            on_command_line = true;
            i += 1;
        } else if pairs.get(i + 1).map(String::as_str) == Some("-") {
            if validate_env_key(p).is_err() {
                return Err(out.fail("usage", format!("{p:?} is not a variable name"), None));
            }
            sets.push((p.clone(), value_from_stdin(out, p)?));
            i += 2;
        } else if i == 0 && pairs.len() > 1 && pairs[1].contains('=') {
            // `crabploy env set myapp KEY=value`: the app is a flag (or comes from crabploy.toml)
            return Err(out.fail(
                "usage",
                format!("{p:?} is not KEY=value. To pick the app, use --app {p}"),
                None,
            ));
        } else {
            return Err(out.fail(
                "usage",
                format!("{p:?}: write KEY=value, or KEY - to read the value from standard input"),
                None,
            ));
        }
    }
    Ok((sets, on_command_line))
}

async fn set(
    out: &Out,
    api: &Api,
    t: &EnvApp,
    pairs: &[String],
    build: bool,
    runtime: bool,
    apply: bool,
) -> i32 {
    let app = match resolve_app(out, t) {
        Ok(a) => a,
        Err(c) => return c,
    };
    let target = match parse_targets(out, &t.targets) {
        Ok(f) => f.unwrap_or_default(),
        Err(c) => return c,
    };
    let (sets, on_command_line) = match parse_pairs(out, pairs) {
        Ok(x) => x,
        Err(c) => return c,
    };
    if on_command_line {
        eprintln!(
            "note: a value on the command line stays in your shell history. `crabploy env set KEY -` reads it from standard input, and `crabploy env push` from a file."
        );
    }
    let explicit = if build {
        Some(EnvScope::Build)
    } else if runtime {
        Some(EnvScope::Runtime)
    } else {
        None
    };
    for (k, _) in &sets {
        let scope = explicit.unwrap_or_else(|| default_scope(k));
        if scope == EnvScope::Build && looks_secret(k) && !out.json {
            eprintln!("warning: {}", build_secret_warning(k));
        }
    }
    let changes = EnvChanges {
        set: sets
            .into_iter()
            .map(|(key, value)| EnvSet {
                key,
                value,
                scope: explicit,
                target,
            })
            .collect(),
        remove: vec![],
        ..EnvChanges::default()
    };
    match send_changes(out, api, &app, &changes).await {
        // the server repeats the warning in its answer; stderr already has it from above
        Ok(mut r) => {
            if !out.json {
                r.warnings.clear();
            }
            finish_change(out, api, &app, &r, apply).await
        }
        Err(c) => c,
    }
}

async fn rm(out: &Out, api: &Api, t: &EnvApp, keys: &[String], apply: bool) -> i32 {
    let app = match resolve_app(out, t) {
        Ok(a) => a,
        Err(c) => return c,
    };
    let target = match parse_targets(out, &t.targets) {
        Ok(f) => f,
        Err(c) => return c,
    };
    let changes = EnvChanges {
        rename: vec![],
        set: vec![],
        remove: keys
            .iter()
            .map(|k| EnvRemove {
                key: k.clone(),
                target,
            })
            .collect(),
    };
    match send_changes(out, api, &app, &changes).await {
        Ok(r) => {
            if r.removed.is_empty() && !out.json {
                // a name can be set for one target only: say which one was looked at
                let place = target.map_or(String::new(), |t| match t {
                    EnvTarget::All => " for `all` (one value for production and preview)".into(),
                    t => format!(" for {}", t.as_str()),
                });
                println!(
                    "Nothing removed: {app} has no {}{place}. `crabploy env ls` shows what is set, and for which target.",
                    keys.join(", ")
                );
                return settle(out, api, &app, &r, apply).await;
            }
            finish_change(out, api, &app, &r, apply).await
        }
        Err(c) => c,
    }
}

async fn mv(
    out: &Out,
    api: &Api,
    t: &EnvApp,
    old: &str,
    new: &str,
    to: &[String],
    apply: bool,
) -> i32 {
    let app = match resolve_app(out, t) {
        Ok(a) => a,
        Err(c) => return c,
    };
    let (target, to_target) = match (parse_targets(out, &t.targets), parse_targets(out, to)) {
        (Ok(from), Ok(to)) => (from, to),
        (Err(c), _) | (_, Err(c)) => return c,
    };
    let changes = EnvChanges {
        rename: vec![EnvRename {
            key: old.to_owned(),
            to: new.to_owned(),
            target,
            to_target,
            scope: None,
        }],
        ..EnvChanges::default()
    };
    match send_changes(out, api, &app, &changes).await {
        Ok(r) => {
            if !r.renamed.is_empty() && !out.json {
                println!("Your app must read {new} from now on.");
            }
            finish_change(out, api, &app, &r, apply).await
        }
        Err(c) => c,
    }
}

/// What the person's edit does, row by row. A row is a name for one target. A name above any
/// `# target:` line gets `default_target`. The scope is the marker above it, or the row's scope on
/// the server, or the default for the name. `only` limits the comparison (and any removal) to the
/// rows of that exact target. Without `remove_missing` a row that is not in the file stays.
fn plan_changes(
    before: &[Row],
    after: Vec<FileEntry>,
    default_target: EnvTarget,
    only: Option<EnvTarget>,
    remove_missing: bool,
) -> (EnvChanges, Vec<String>) {
    let tag = |t: EnvTarget| t.short().to_string();
    let mut changes = EnvChanges::default();
    let mut lines = Vec::new();
    let mut seen: Vec<(String, EnvTarget)> = Vec::new();
    for (k, v, sc, t) in after {
        let target = t.unwrap_or(default_target);
        if only.is_some_and(|o| o != target) {
            continue;
        }
        seen.push((k.clone(), target));
        let old = before.iter().find(|(bk, bt, ..)| *bk == k && *bt == target);
        let scope = sc
            .or_else(|| old.map(|(_, _, s, _)| *s))
            .unwrap_or_else(|| default_scope(&k));
        match old {
            None => lines.push(format!(
                "+ {k} ({}, {}) {}",
                tag(target),
                scope.as_str(),
                masked(&v)
            )),
            Some((_, _, os, ov)) => {
                if *ov != v {
                    lines.push(format!(
                        "~ {k} ({}, {}) value changed, now {}",
                        tag(target),
                        scope.as_str(),
                        masked(&v)
                    ));
                } else if *os != scope {
                    lines.push(format!(
                        "~ {k} ({}) moved from {} to {} scope",
                        tag(target),
                        os.as_str(),
                        scope.as_str()
                    ));
                } else {
                    continue;
                }
            }
        }
        changes.set.push(EnvSet {
            key: k,
            value: v,
            scope: Some(scope),
            target,
        });
    }
    if remove_missing {
        for (k, t, ..) in before {
            if only.is_some_and(|o| o != *t) {
                continue;
            }
            if !seen.iter().any(|(sk, st)| sk == k && st == t) {
                lines.push(format!("- {k} ({})", tag(*t)));
                changes.remove.push(EnvRemove {
                    key: k.clone(),
                    target: Some(*t),
                });
            }
        }
    }
    (changes, lines)
}

/// A private temporary file for the editor: a 0700 directory and a 0600 file. It is overwritten
/// and removed when this is dropped, however the command ends.
struct Scratch {
    dir: PathBuf,
    file: PathBuf,
}

impl Scratch {
    fn new(text: &str) -> std::io::Result<Self> {
        let mut rnd = [0u8; 8];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut rnd)?;
        let name: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
        let dir = std::env::temp_dir().join(format!("crabploy-env-{name}"));
        let mut b = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            b.mode(0o700);
        }
        b.create(&dir)?;
        let file = dir.join("envs.env");
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&file)?;
        f.write_all(text.as_bytes())?;
        sweep_stale_scratch(&std::env::temp_dir(), &dir, STALE_SCRATCH);
        Ok(Self { dir, file })
    }
}

/// A scratch folder older than this was left by an `env edit` that was killed (Ctrl-C while the
/// editor was open ends crabploy without running `Drop`).
const STALE_SCRATCH: std::time::Duration = std::time::Duration::from_secs(3600);

/// Remove the scratch folders that earlier `env edit` runs left behind in `tmp`: only ours (the
/// same owner as `mine`, the folder just made), only old ones, overwritten before they go.
fn sweep_stale_scratch(tmp: &Path, mine: &Path, older_than: std::time::Duration) {
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    #[cfg(unix)]
    let Ok(me) = std::fs::metadata(mine).map(|m| m.uid()) else {
        return;
    };
    let Ok(rd) = std::fs::read_dir(tmp) else {
        return;
    };
    for e in rd.flatten() {
        let path = e.path();
        if path == mine || !e.file_name().to_string_lossy().starts_with("crabploy-env-") {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        #[cfg(unix)]
        if meta.uid() != me {
            continue;
        }
        let old = meta
            .modified()
            .ok()
            .and_then(|m| m.elapsed().ok())
            .is_some_and(|age| age >= older_than);
        if meta.is_dir() && old {
            // dropping a Scratch overwrites its files with zeros and removes the folder
            drop(Scratch {
                file: path.join("envs.env"),
                dir: path,
            });
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // An editor may leave files of its own next to the one we made (swap files, backups,
        // `file~`): overwrite every file in the private folder with zeros before unlinking, so the
        // values do not linger in a freed block, then remove the folder with whatever is in it.
        if let Ok(rd) = std::fs::read_dir(&self.dir) {
            for e in rd.flatten() {
                let Ok(meta) = e.metadata() else { continue };
                if !meta.is_file() {
                    continue;
                }
                if let Ok(mut f) = std::fs::OpenOptions::new().write(true).open(e.path()) {
                    let _ = f.write_all(&vec![0u8; meta.len() as usize]);
                    let _ = f.sync_all();
                }
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn edit(out: &Out, api: &Api, cli: &Cli, t: &EnvApp, apply: bool) -> i32 {
    let app = match resolve_app(out, t) {
        Ok(a) => a,
        Err(c) => return c,
    };
    let only = match parse_targets(out, &t.targets) {
        Ok(f) => f,
        Err(c) => return c,
    };
    let before_resp = match fetch(out, api, &app, true).await {
        Ok(r) => r,
        Err(c) => return c,
    };
    let before = rows_of(&before_resp);
    let shown: Vec<Row> = before
        .iter()
        .filter(|(_, tg, ..)| only.is_none_or(|o| o == *tg))
        .cloned()
        .collect();
    let mut text = to_env_file(&app, &shown, true);
    // `edit --target preview`: the file starts in that target, so a new name lands there
    if let Some(o) = only.filter(|o| *o != EnvTarget::All) {
        if !shown.iter().any(|(_, tg, ..)| *tg == o) {
            text.push_str(&format!("# target: {}\n# [runtime]\n", o.as_str()));
        }
    }
    let scratch = match Scratch::new(&text) {
        Ok(s) => s,
        Err(e) => {
            return out.fail(
                "unexpected",
                format!("cannot make a private temporary file: {e}"),
                None,
            )
        }
    };
    let editor = std::env::var("VISUAL")
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var("EDITOR").ok().filter(|v| !v.is_empty()))
        .unwrap_or_else(|| "vi".into());
    let file = scratch.file.clone();
    wait::say(&format!(
        "Opening the envs of {app} in {editor}. Save and close the file to continue."
    ));
    let status = tokio::task::spawn_blocking(move || {
        std::process::Command::new("sh")
            .arg("-c")
            .arg(format!("{editor} \"$1\""))
            .arg("sh")
            .arg(&file)
            .status()
    })
    .await;
    match status {
        Ok(Ok(s)) if s.success() => {}
        Ok(Ok(_)) => {
            return out.fail(
                "usage",
                "the editor exited with an error: nothing was changed",
                None,
            )
        }
        Ok(Err(e)) => {
            return out.fail(
                "usage",
                format!("cannot start the editor: {e}"),
                Some("Set $EDITOR."),
            )
        }
        Err(e) => return out.fail("unexpected", e.to_string(), None),
    }
    let text = match std::fs::read_to_string(&scratch.file) {
        Ok(t) => t,
        Err(e) => {
            return out.fail(
                "unexpected",
                format!("cannot read the edited file: {e}"),
                None,
            )
        }
    };
    let (changes, lines) = plan_changes(&shown, parse_env_file(&text), EnvTarget::All, only, true);
    if lines.is_empty() {
        if out.json {
            out.json_value(&serde_json::json!({"ok": true, "changed": false}));
        } else {
            println!("No changes.");
        }
        return exit::OK;
    }
    if !out.json {
        println!("Changes (values are masked):");
        for l in &lines {
            println!("  {l}");
        }
    }
    if !cli.yes {
        if !interactive() {
            return out.fail(
                "usage",
                "refusing to apply the changes without --yes in a non-interactive session",
                Some("Add --yes if you are sure."),
            );
        }
        if !confirm("Apply these changes?") {
            return out.fail("usage", "not confirmed, nothing was changed", None);
        }
    }
    drop(scratch);
    match send_changes(out, api, &app, &changes).await {
        Ok(r) => finish_change(out, api, &app, &r, apply).await,
        Err(c) => c,
    }
}

fn warn_git(file: &Path) {
    let dir = file
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ignored = std::fs::read_to_string(dir.join(".gitignore"))
        .map(|t| {
            t.lines()
                .any(|l| l.trim().trim_start_matches('/') == name || l.trim() == ".env*")
        })
        .unwrap_or(false);
    if !ignored {
        eprintln!(
            "warning: {name} now holds secrets in plain text, and {} has no line for it. Add `{name}` to .gitignore so it is never committed.",
            dir.join(".gitignore").display()
        );
    }
}

async fn pull(out: &Out, api: &Api, t: &EnvApp, file: Option<&Path>, force: bool) -> i32 {
    let app = match resolve_app(out, t) {
        Ok(a) => a,
        Err(c) => return c,
    };
    let only = match parse_targets(out, &t.targets) {
        Ok(f) => f,
        Err(c) => return c,
    };
    let r = match fetch(out, api, &app, true).await {
        Ok(r) => r,
        Err(c) => return c,
    };
    // `--target preview`: only the rows for that target, so the file can be pushed back to it
    let rows: Vec<Row> = rows_of(&r)
        .into_iter()
        .filter(|(_, tg, ..)| only.is_none_or(|o| o == *tg))
        .collect();
    let mut text = to_env_file(&app, &rows, false);
    if rows.is_empty() {
        if let Some(o) = only {
            text = format!("# target: {}\n", o.as_str());
        }
    }
    match file {
        None => {
            // standard output: the person chose where it goes (`> .env`)
            print!("{text}");
            if rows.is_empty() && !out.json {
                eprintln!("note: {app} has no server envs here yet.");
            }
            exit::OK
        }
        Some(path) => {
            if path.exists() && !force {
                return out.fail(
                    "usage",
                    format!("{} already exists and was not touched", path.display()),
                    Some("Add --force to overwrite it."),
                );
            }
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            // `mode` only applies to a new file: an existing one (--force) is made 0600 before
            // any value is written to it
            match opts.open(path).and_then(|mut f| {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
                }
                f.write_all(text.as_bytes())
            }) {
                Ok(()) => {
                    if out.json {
                        out.json_value(
                            &serde_json::json!({"ok": true, "file": path, "count": rows.len()}),
                        );
                    } else {
                        println!("Wrote {} variables to {}.", rows.len(), path.display());
                    }
                    warn_git(path);
                    exit::OK
                }
                Err(e) => out.fail(
                    "unexpected",
                    format!("cannot write {}: {e}", path.display()),
                    None,
                ),
            }
        }
    }
}

async fn push(
    out: &Out,
    api: &Api,
    cli: &Cli,
    t: &EnvApp,
    from: Option<&Path>,
    prune: bool,
    apply: bool,
) -> i32 {
    let app = match resolve_app(out, t) {
        Ok(a) => a,
        Err(c) => return c,
    };
    let only = match parse_targets(out, &t.targets) {
        Ok(f) => f,
        Err(c) => return c,
    };
    let text = match from {
        Some(p) => match std::fs::read_to_string(p) {
            Ok(t) => t,
            Err(e) => return out.fail("usage", format!("cannot read {}: {e}", p.display()), None),
        },
        None => {
            if interactive() {
                return out.fail(
                    "usage",
                    "nothing to push: give --from FILE or pipe a dotenv file in (`crabploy env push < .env`)",
                    None,
                );
            }
            match input::piped("a dotenv file") {
                Ok(s) => s,
                Err(e) => {
                    return out.fail("usage", format!("cannot read standard input: {e}"), None)
                }
            }
        }
    };
    let parsed = parse_env_file(&text);
    if parsed.is_empty() && !prune {
        return out.fail("usage", "the file has no KEY=value lines", None);
    }
    let before = match fetch(out, api, &app, true).await {
        Ok(r) => rows_of(&r),
        Err(c) => return c,
    };
    // `--target T` is the target of names above any `# target:` line, and with --prune the only
    // target whose other rows are removed
    let default_target = only.unwrap_or_default();
    let (changes, lines) = plan_changes(&before, parsed, default_target, None, prune);
    let (changes, lines) = match only {
        Some(o) if prune => {
            // prune only inside the named target
            let keep_removal = |r: &EnvRemove| r.target == Some(o);
            let mut c = changes;
            c.remove.retain(keep_removal);
            let l: Vec<String> = lines
                .into_iter()
                .filter(|l| !l.starts_with("- ") || l.ends_with(&format!("({})", o.short())))
                .collect();
            (c, l)
        }
        _ => (changes, lines),
    };
    if lines.is_empty() {
        if out.json {
            out.json_value(&serde_json::json!({"ok": true, "changed": false}));
        } else {
            println!("No changes: the server already has these values.");
        }
        return exit::OK;
    }
    if !out.json {
        println!("Changes (values are masked):");
        for l in &lines {
            println!("  {l}");
        }
    }
    if prune && !changes.remove.is_empty() && !cli.yes {
        if !interactive() {
            return out.fail(
                "usage",
                "--prune deletes server envs: refusing without --yes in a non-interactive session",
                Some("Add --yes if you are sure."),
            );
        }
        if !confirm(&format!(
            "Delete {} variable(s) that are not in the file?",
            changes.remove.len()
        )) {
            return out.fail("usage", "not confirmed, nothing was changed", None);
        }
    }
    match send_changes(out, api, &app, &changes).await {
        Ok(r) => finish_change(out, api, &app, &r, apply).await,
        Err(c) => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use EnvTarget::{All, Preview, Production};

    #[test]
    fn a_value_survives_the_dotenv_round_trip() {
        for v in [
            "plain",
            "with space",
            "quote\"inside",
            "back\\slash",
            "line1\nline2",
            "hash # not a comment",
            "$dollar and 'single'",
            "",
            "postgres://u:p@h:5432/db?x=1",
        ] {
            let text = format!("K={}\n", dotenv_value(v));
            let parsed = parse_env_file(&text);
            assert_eq!(
                parsed,
                vec![("K".to_owned(), v.to_owned(), None, None)],
                "{v:?} via {text:?}"
            );
        }
    }

    /// The cases the dashboard's reader is held to as well (`ui/tests/dotenv.test.ts`).
    #[test]
    fn dotenv_text_is_read_as_the_shared_cases_say() {
        #[derive(serde::Deserialize)]
        struct Case {
            name: String,
            text: String,
            entries: Vec<(String, String, Option<EnvScope>, Option<EnvTarget>)>,
        }
        let cases: Vec<Case> =
            serde_json::from_str(include_str!("../testdata/dotenv-cases.json")).unwrap();
        for c in cases {
            assert_eq!(parse_env_file(&c.text), c.entries, "{}", c.name);
        }
    }

    #[test]
    fn markers_set_the_scope_and_target_and_comments_and_exports_are_read() {
        let p = parse_env_file(
            "# a comment\nEARLY=1\n# [build]\nNEXT_PUBLIC_A=x\nexport B='it'\\''s'\n# target: preview\nP=1\n# [runtime]\nC=\"q\\\"z\" # trailing\nD=e # note\nnot a line\n=bad\n1BAD=x\nA-B=1\n",
        );
        assert_eq!(
            p,
            vec![
                ("EARLY".into(), "1".into(), None, None),
                (
                    "NEXT_PUBLIC_A".into(),
                    "x".into(),
                    Some(EnvScope::Build),
                    None
                ),
                ("B".into(), "it's".into(), Some(EnvScope::Build), None),
                // a new `# target:` line resets the scope
                ("P".into(), "1".into(), None, Some(Preview)),
                (
                    "C".into(),
                    "q\"z".into(),
                    Some(EnvScope::Runtime),
                    Some(Preview)
                ),
                (
                    "D".into(),
                    "e".into(),
                    Some(EnvScope::Runtime),
                    Some(Preview)
                ),
            ]
        );
        // a name twice for one target: the last wins; for two targets both stay
        let p = parse_env_file("X=1\nX=2\n# target: production\nX=3\n");
        assert_eq!(
            p,
            vec![
                ("X".into(), "2".into(), None, None),
                ("X".into(), "3".into(), None, Some(Production)),
            ]
        );
    }

    fn rows() -> Vec<Row> {
        vec![
            (
                "DATABASE_URL".into(),
                Production,
                EnvScope::Runtime,
                "postgres://prod".into(),
            ),
            (
                "DATABASE_URL".into(),
                Preview,
                EnvScope::Runtime,
                "postgres://preview".into(),
            ),
            ("PORT".into(), All, EnvScope::Runtime, "3000".into()),
            (
                "NEXT_PUBLIC_API".into(),
                Production,
                EnvScope::Build,
                "https://api".into(),
            ),
            (
                "NEXT_PUBLIC_API".into(),
                Preview,
                EnvScope::Build,
                "https://api-preview".into(),
            ),
        ]
    }

    #[test]
    fn the_file_the_editor_gets_has_a_section_per_target_and_reads_back_the_same() {
        let text = to_env_file("shop", &rows(), true);
        for want in [
            "# target: all",
            "# target: production",
            "# target: preview",
            "# [build]",
        ] {
            assert!(text.contains(want), "{want} in {text}");
        }
        let (changes, lines) = plan_changes(&rows(), parse_env_file(&text), All, None, true);
        assert!(
            lines.is_empty() && changes.set.is_empty() && changes.remove.is_empty(),
            "{lines:?}"
        );
        // an empty server still gives somewhere to type: the all section
        let empty = to_env_file("shop", &[], true);
        assert!(
            empty.contains("# target: all") && empty.contains("# [runtime]"),
            "{empty}"
        );
        assert!(!empty.contains("# target: preview"));
    }

    #[test]
    fn a_pulled_target_file_pushes_back_to_the_same_target() {
        let only_preview: Vec<Row> = rows()
            .into_iter()
            .filter(|(_, t, ..)| *t == Preview)
            .collect();
        let text = to_env_file("shop", &only_preview, false);
        assert!(
            text.contains("# target: preview") && !text.contains("postgres://prod"),
            "{text}"
        );
        let (c, l) = plan_changes(&rows(), parse_env_file(&text), Preview, Some(Preview), true);
        assert!(
            l.is_empty() && c.set.is_empty() && c.remove.is_empty(),
            "{l:?}"
        );
        // a file with no marker, pushed `--target preview`, lands in preview
        let plain = parse_env_file("DATABASE_URL=postgres://new\n");
        let (c, l) = plan_changes(&rows(), plain, Preview, Some(Preview), false);
        assert_eq!(c.set.len(), 1);
        assert_eq!(
            (c.set[0].key.as_str(), c.set[0].target),
            ("DATABASE_URL", Preview)
        );
        assert!(l[0].contains("(preview, runtime)"), "{l:?}");
    }

    #[test]
    fn a_diff_masks_values_and_names_the_target_of_every_row() {
        let before = vec![
            (
                "A".to_owned(),
                Production,
                EnvScope::Runtime,
                "old-secret-value".to_owned(),
            ),
            ("B".to_owned(), All, EnvScope::Runtime, "keep".to_owned()),
            (
                "C".to_owned(),
                Preview,
                EnvScope::Runtime,
                "gone".to_owned(),
            ),
            ("D".to_owned(), All, EnvScope::Runtime, "stay".to_owned()),
        ];
        let after = vec![
            (
                "A".to_owned(),
                "new-secret-value!".to_owned(),
                None,
                Some(Production),
            ),
            ("B".to_owned(), "keep".to_owned(), None, Some(All)),
            (
                "D".to_owned(),
                "stay".to_owned(),
                Some(EnvScope::Build),
                Some(All),
            ),
            (
                "NEXT_PUBLIC_E".to_owned(),
                "hello".to_owned(),
                None,
                Some(Preview),
            ),
            // the same name for another target is a different row
            ("A".to_owned(), "preview-a".to_owned(), None, Some(Preview)),
        ];
        let (changes, lines) = plan_changes(&before, after, All, None, true);
        let all = lines.join("\n");
        assert!(
            !all.contains("secret-value") && !all.contains("hello") && !all.contains("preview-a"),
            "values never show: {all}"
        );
        assert!(
            all.contains("~ A (prod, runtime) value changed, now ******** (17 chars)"),
            "{all}"
        );
        assert!(
            all.contains("- C (preview)")
                && all.contains("~ D (both) moved from runtime to build scope"),
            "{all}"
        );
        assert!(all.contains("+ NEXT_PUBLIC_E (preview, build)"), "{all}");
        assert!(all.contains("+ A (preview, runtime)"), "{all}");
        assert!(
            !all.lines()
                .any(|l| l.starts_with("~ B") || l.starts_with("+ B")),
            "{all}"
        );
        assert_eq!(changes.remove.len(), 1);
        assert_eq!(
            (changes.remove[0].key.as_str(), changes.remove[0].target),
            ("C", Some(Preview))
        );
        assert_eq!(changes.set.len(), 4);
        // limited to one target, the others are neither compared nor removed
        let (c, _) = plan_changes(&before, vec![], All, Some(Production), true);
        assert_eq!(c.remove.len(), 1);
        assert_eq!(c.remove[0].key, "A");
    }

    #[test]
    fn the_scratch_file_is_private_and_gone_afterwards() {
        let path;
        {
            let s = Scratch::new("SECRET=1\n").unwrap();
            path = s.file.clone();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(
                    std::fs::metadata(&s.file).unwrap().permissions().mode() & 0o777,
                    0o600
                );
                assert_eq!(
                    std::fs::metadata(&s.dir).unwrap().permissions().mode() & 0o777,
                    0o700
                );
            }
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "SECRET=1\n");
            // a file the editor leaves beside ours (a swap file) goes with the folder
            std::fs::write(s.dir.join(".envs.env.swp"), "SECRET=1").unwrap();
        }
        assert!(!path.exists() && !path.parent().unwrap().exists());
    }

    /// Ctrl-C while the editor is open ends crabploy before it can clean up: the next `env edit`
    /// removes such old scratch folders, and leaves recent ones (another edit still open) alone.
    #[test]
    fn a_scratch_folder_left_by_a_killed_edit_is_removed_by_the_next_one() {
        let tmp = std::env::temp_dir().join(format!("crabploy-sweep-test-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let left = tmp.join("crabploy-env-left");
        let open = tmp.join("crabploy-env-open");
        let other = tmp.join("not-ours");
        let mine = tmp.join("crabploy-env-mine");
        for d in [&left, &open, &other, &mine] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("envs.env"), "SECRET=1\n").unwrap();
        }
        let hour_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
        for d in [&left, &other] {
            std::fs::File::open(d)
                .unwrap()
                .set_modified(hour_ago)
                .unwrap();
        }
        sweep_stale_scratch(&tmp, &mine, STALE_SCRATCH);
        assert!(!left.exists(), "the old scratch folder is still there");
        assert!(open.exists(), "a recent one (an edit still open) must stay");
        assert!(
            other.exists(),
            "a folder that is not a crabploy scratch must stay"
        );
        assert!(mine.exists());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
