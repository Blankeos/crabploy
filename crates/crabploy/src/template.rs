//! `crabploy template ls | info | use` (ADR 0046): use one ready-made app without cloning the
//! templates repository. Its CI publishes a generated index on the `index` branch:
//!
//! - `index/index.json`: every template, for `ls` and for close names;
//! - `index/templates/<slug>.json`: one template's inputs, its files with their hashes, and the
//!   commit they are at. The files are then read at `<commit>/templates/<slug>/<path>`.
//!
//! Everything comes from raw.githubusercontent.com, which needs no login and is not GitHub's
//! rate-limited API.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use crabploy_types::{code, exit};
use http_body_util::{BodyExt, Full};
use hyper::Request;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::cli::{shell_word, template_env, write_private, TemplateAction};
use crate::http::{client, error_chain, HttpClient};
use crate::output::Out;

const SOURCE: &str = "https://raw.githubusercontent.com/Blankeos/crabploy-templates";
/// The index format this client reads.
const VERSION: u32 = 1;
/// More than any template needs; a broken or hostile index cannot fill the disk or the memory.
const MAX_INDEX: usize = 8 << 20;
const MAX_TEMPLATE: usize = 8 << 20;
const MAX_FILES: usize = 500;
const PARALLEL: usize = 8;

#[derive(Deserialize)]
struct Index {
    #[serde(default)]
    templates: Vec<Entry>,
}

#[derive(Deserialize, serde::Serialize, Clone)]
struct Entry {
    slug: String,
    name: String,
    description: String,
    category: String,
    status: String,
}

#[derive(Deserialize)]
struct Detail {
    #[serde(flatten)]
    entry: Entry,
    commit: String,
    inputs: Vec<Input>,
    files: Vec<TemplateFile>,
}

#[derive(Deserialize, serde::Serialize)]
struct Input {
    name: String,
    description: String,
    required: bool,
}

#[derive(Deserialize, Clone)]
struct TemplateFile {
    path: String,
    size: usize,
    sha256: String,
}

/// Why a command stops: an error code, a message and a hint.
struct Fail(&'static str, String, Option<String>);

impl Fail {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Fail(code, message.into(), None)
    }
    fn hint(mut self, hint: impl Into<String>) -> Self {
        self.2 = Some(hint.into());
        self
    }
}

pub async fn run(out: &Out, action: &TemplateAction) -> i32 {
    let source = Source::from_env();
    let result = match action {
        TemplateAction::Ls { words } => ls(out, &source, words).await,
        TemplateAction::Info { name } => info(out, &source, name).await,
        TemplateAction::Use { name, dir, set } => {
            use_template(out, &source, name, dir.as_deref(), set).await
        }
    };
    match result {
        Ok(()) => exit::OK,
        Err(Fail(code, message, hint)) => out.fail(code, message, hint.as_deref()),
    }
}

// ---------------------------------------------------------------------------------------
// The three commands
// ---------------------------------------------------------------------------------------

async fn ls(out: &Out, source: &Source, words: &[String]) -> Result<(), Fail> {
    let index = source.index().await?;
    let total = index.templates.len();
    let found = search(index.templates, words);
    if out.json {
        out.json_value(&serde_json::json!({"ok": true, "templates": found}));
        return Ok(());
    }
    if found.is_empty() {
        println!("No template matches. `crabploy template ls` lists all {total}.");
        return Ok(());
    }
    let width = |f: fn(&Entry) -> &str| found.iter().map(|e| f(e).chars().count()).max();
    let slug = width(|e| &e.slug).unwrap_or(0);
    let cat = width(|e| &e.category).unwrap_or(0);
    for e in &found {
        println!(
            "{:slug$}  {:9}  {:cat$}  {}",
            e.slug, e.status, e.category, e.description
        );
    }
    Ok(())
}

async fn info(out: &Out, source: &Source, name: &str) -> Result<(), Fail> {
    let t = source.template(name).await?;
    let page = format!("{}/tree/{}/templates/{}", REPO_PAGE, t.commit, t.entry.slug);
    if out.json {
        out.json_value(&serde_json::json!({
            "ok": true,
            "template": t.entry,
            "commit": t.commit,
            "url": page,
            "inputs": t.inputs,
            "files": t.files.iter().map(|f| &f.path).collect::<Vec<_>>(),
        }));
        return Ok(());
    }
    println!("{} ({})", t.entry.name, t.entry.category);
    if !t.entry.description.is_empty() {
        println!("{}", t.entry.description);
    }
    println!("\nStatus: {}", status_text(&t.entry.status));
    if !t.inputs.is_empty() {
        println!("\nInputs:");
        for i in &t.inputs {
            let optional = if i.required { "" } else { " (optional)" };
            println!("  {}{optional}  {}", i.name, i.description);
        }
    }
    println!("\nFiles:");
    for f in &t.files {
        println!("  {}", f.path);
    }
    println!("\n{page}");
    println!("\nUse it: {}", use_command(&t));
    Ok(())
}

async fn use_template(
    out: &Out,
    source: &Source,
    name: &str,
    dir: Option<&Path>,
    set: &[String],
) -> Result<(), Fail> {
    let t = source.template(name).await?;
    let slug = &t.entry.slug;
    let dir = dir
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(slug));
    let shown = dir.display().to_string();
    // before any download: nothing of the person's is ever replaced
    let taken = match std::fs::read_dir(&dir) {
        Ok(mut entries) => entries.next().is_some(),
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    };
    if taken {
        return Err(
            Fail::new("usage", format!("{shown} already exists and is not empty")).hint(format!(
                "Give another folder: crabploy template use {slug} <folder>"
            )),
        );
    }
    let files = source.files(&t).await?;
    let text = |name: &str| {
        let bytes = files.get(name).map_or(&[][..], |b| b);
        String::from_utf8_lossy(bytes).into_owned()
    };
    // everything is worked out in memory first, so a missing input leaves no half-made folder
    let mut again = format!("crabploy template use {slug}");
    if shown != *slug {
        again.push_str(&format!(" {}", shell_word(&shown)));
    }
    let (vars, app) = (text("vars.toml"), text("crabploy.toml"));
    let env = template_env(&vars, "vars.toml", &app, &BTreeMap::new(), set, &again)
        .map_err(|(m, h)| Fail("usage", m, h))?;
    write_all(&dir, &files, &env.text)
        .map_err(|e| Fail::new(code::INTERNAL, format!("cannot write {shown}: {e}")))?;

    for w in &env.warnings {
        eprintln!("warning: {w}");
    }
    if out.json {
        out.json_value(&serde_json::json!({
            "ok": true,
            "template": t.entry,
            "commit": t.commit,
            "dir": shown,
            "files": files.keys().collect::<Vec<_>>(),
            "generated": env.generated,
            "set": env.set,
            "warnings": env.warnings,
        }));
        return Ok(());
    }
    println!(
        "{} is in {shown} ({}, {} generated).",
        t.entry.name,
        count(files.len(), "file"),
        count(env.generated.len(), "secret")
    );
    println!("Keep .env out of git; it holds your secrets.");
    if t.entry.status == "review" {
        println!("Read REPORT.md first: this template has something for you to decide.");
    }
    println!("\nNext:");
    if shown != "." {
        println!("  cd {}", shell_word(&shown));
    }
    println!("  crabploy deploy");
    Ok(())
}

const REPO_PAGE: &str = "https://github.com/Blankeos/crabploy-templates";

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn status_text(status: &str) -> &str {
    match status {
        "deployed" => "deployed for real, and it answered",
        "validated" => "passes the dry run; not deployed yet",
        "review" => "has something for you to decide (REPORT.md)",
        other => other,
    }
}

fn use_command(t: &Detail) -> String {
    let mut cmd = format!("crabploy template use {}", t.entry.slug);
    for i in t.inputs.iter().filter(|i| i.required) {
        let v = if i.name == "DOMAIN" {
            format!("{}.example.com", t.entry.slug)
        } else {
            "...".to_owned()
        };
        cmd.push_str(&format!(" --set {}={v}", i.name));
    }
    cmd
}

/// Templates that contain every word, those named like the search first; otherwise in the index's
/// order (deployed for real first).
fn search(all: Vec<Entry>, words: &[String]) -> Vec<Entry> {
    let words: Vec<String> = words
        .iter()
        .flat_map(|w| w.split_whitespace())
        .map(str::to_lowercase)
        .collect();
    let mut hits: Vec<(u8, Entry)> = all
        .into_iter()
        .filter_map(|e| {
            let name = format!("{} {}", e.slug, e.name).to_lowercase();
            let text = format!("{name} {} {}", e.description, e.category).to_lowercase();
            if !words.iter().all(|w| text.contains(w)) {
                return None;
            }
            let in_name = words.iter().all(|w| name.contains(w));
            let rank = match words.first() {
                Some(w) if in_name && name.starts_with(w.as_str()) => 0,
                Some(_) if in_name => 1,
                _ => 2,
            };
            Some((rank, e))
        })
        .collect();
    hits.sort_by_key(|(rank, _)| *rank);
    hits.into_iter().map(|(_, e)| e).collect()
}

/// Up to three templates whose name is close to what was typed.
fn close_names(all: &[Entry], typed: &str) -> Vec<String> {
    let typed = typed.to_lowercase();
    let mut scored: Vec<(f64, &str)> = all
        .iter()
        .map(|e| {
            let near = |s: &str| strsim::jaro_winkler(&typed, s);
            let score = near(&e.slug).max(near(&e.name.to_lowercase()));
            (score, e.slug.as_str())
        })
        .filter(|(score, _)| *score >= 0.85)
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored.iter().take(3).map(|(_, s)| s.to_string()).collect()
}

// ---------------------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------------------

/// A path from the index that stays inside the new folder: plain names only.
fn safe_path(path: &str) -> bool {
    !path.is_empty()
        && !path.contains(['\\', ':', '\0'])
        && !path.split('/').any(str::is_empty)
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
        && path != ".env"
}

fn write_all(dir: &Path, files: &BTreeMap<String, Vec<u8>>, env: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    for (path, bytes) in files {
        let dest = dir.join(path);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // create_new: fails rather than replacing something that appeared meanwhile
        let mut f = std::fs::File::create_new(&dest)?;
        std::io::Write::write_all(&mut f, bytes)?;
    }
    write_private(&dir.join(".env"), env)
}

// ---------------------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------------------

#[derive(Clone)]
struct Source {
    /// Holds `index/...` and `<commit>/...`, like raw.githubusercontent.com does for a repository.
    base: String,
    client: HttpClient,
}

impl Source {
    /// The templates repository, or a fork, mirror or stand-in with the same layout
    /// (`CRABPLOY_TEMPLATES_URL`).
    fn from_env() -> Self {
        let base = std::env::var("CRABPLOY_TEMPLATES_URL")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| SOURCE.to_owned());
        Self {
            base: base.trim_end_matches('/').to_owned(),
            client: client(),
        }
    }

    async fn index(&self) -> Result<Index, Fail> {
        let bytes = self
            .get("index/index.json", MAX_INDEX)
            .await?
            .ok_or_else(|| Fail::new(code::NOT_FOUND, "the template index is not there"))?;
        parse(&bytes)
    }

    async fn template(&self, name: &str) -> Result<Detail, Fail> {
        let slug = name.trim().to_lowercase();
        let valid = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
        let found = if !slug.is_empty() && !slug.starts_with('.') && slug.chars().all(valid) {
            self.get(&format!("index/templates/{slug}.json"), MAX_INDEX)
                .await?
        } else {
            None
        };
        let Some(bytes) = found else {
            let close = close_names(&self.index().await?.templates, name);
            let hint = if close.is_empty() {
                "Look for it: crabploy template ls <words>".to_owned()
            } else {
                format!("Did you mean {}?", close.join(", "))
            };
            return Err(Fail::new("usage", format!("there is no template {name:?}")).hint(hint));
        };
        let t: Detail = parse(&bytes)?;
        let hex = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_hexdigit());
        let sound = t.entry.slug == slug
            && hex(&t.commit, 40)
            && t.files.len() <= MAX_FILES
            && t.files.iter().map(|f| f.size).sum::<usize>() <= MAX_TEMPLATE
            && t.files.iter().all(|f| hex(&f.sha256, 64));
        if !sound {
            return Err(Fail::new(
                code::INTERNAL,
                format!("the index entry of {slug} is damaged"),
            ));
        }
        if let Some(f) = t.files.iter().find(|f| !safe_path(&f.path)) {
            return Err(Fail::new(
                code::INTERNAL,
                format!("the index lists a file outside the template: {:?}", f.path),
            ));
        }
        Ok(t)
    }

    /// Every file of the template, checked against its hash.
    async fn files(&self, t: &Detail) -> Result<BTreeMap<String, Vec<u8>>, Fail> {
        let permits = Arc::new(tokio::sync::Semaphore::new(PARALLEL));
        let mut tasks = tokio::task::JoinSet::new();
        for f in &t.files {
            let at = format!("{}/templates/{}/{}", t.commit, t.entry.slug, f.path);
            let (source, f, permits) = (self.clone(), f.clone(), permits.clone());
            tasks.spawn(async move {
                let _permit = permits.acquire().await.expect("never closed");
                let bytes = source.get(&at, f.size).await?;
                let matches = bytes.as_ref().is_some_and(|b| sha256(b) == f.sha256);
                match bytes {
                    Some(b) if matches => Ok((f.path, b)),
                    _ => Err(Fail::new(
                        code::INTERNAL,
                        format!("{} is not the file the index describes", f.path),
                    )
                    .hint("Nothing was written. Try again in a few minutes.")),
                }
            });
        }
        let mut files = BTreeMap::new();
        while let Some(done) = tasks.join_next().await {
            let (path, bytes) =
                done.map_err(|e| Fail::new(code::INTERNAL, format!("download: {e}")))??;
            files.insert(path, bytes);
        }
        Ok(files)
    }

    /// GET one file, at most `max` bytes of it. `None` when it does not exist.
    async fn get(&self, path: &str, max: usize) -> Result<Option<Vec<u8>>, Fail> {
        let url = format!("{}/{}", self.base, percent_encode(path));
        let host = self.base.split('/').nth(2).unwrap_or(&self.base).to_owned();
        let offline = |why: String| {
            Fail::new("unreachable", format!("cannot reach {host}: {why}"))
                .hint("Templates are downloaded when you use them. Check your network.")
        };
        let req = Request::get(&url)
            .header(
                "user-agent",
                concat!("crabploy/", env!("CARGO_PKG_VERSION")),
            )
            .header("accept-encoding", "gzip")
            .body(Full::new(Bytes::new()))
            .map_err(|e| Fail::new("usage", format!("bad address {url}: {e}")))?;
        let answer = async {
            let resp = self
                .client
                .request(req)
                .await
                .map_err(|e| offline(error_chain(&e)))?;
            match resp.status().as_u16() {
                200 => {}
                404 => return Ok(None),
                s => return Err(offline(format!("it answered {s}"))),
            }
            let gzip = resp
                .headers()
                .get("content-encoding")
                .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"gzip"));
            let mut body = resp.into_body();
            let mut raw = BytesMut::new();
            // gzip can add a few bytes to a tiny file
            let limit = max + 1024;
            while let Some(frame) = body.frame().await {
                let frame = frame.map_err(|e| offline(error_chain(&e)))?;
                raw.extend_from_slice(frame.data_ref().map_or(&[][..], |d| d));
                if raw.len() > limit {
                    return Err(too_large(path));
                }
            }
            if !gzip {
                return Ok(Some(raw.to_vec()));
            }
            let mut plain = Vec::new();
            flate2::read::GzDecoder::new(&raw[..])
                .take(limit as u64 + 1)
                .read_to_end(&mut plain)
                .map_err(|e| offline(format!("unreadable answer: {e}")))?;
            if plain.len() > limit {
                return Err(too_large(path));
            }
            Ok(Some(plain))
        };
        let text = format!("Waiting for {host} to answer. Ctrl+C stops.");
        crate::wait::during(&text, tokio::time::timeout(Duration::from_secs(30), answer))
            .await
            .unwrap_or_else(|_| Err(offline("no answer within 30 seconds".into())))
    }
}

fn too_large(path: &str) -> Fail {
    Fail::new(code::INTERNAL, format!("{path} is larger than expected"))
}

fn parse<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, Fail> {
    // the version first: a newer format may not fit the fields this client knows
    #[derive(Deserialize)]
    struct Versioned {
        version: u32,
    }
    let bad = |e| Fail::new(code::INTERNAL, format!("unreadable template index: {e}"));
    let v: Versioned = serde_json::from_slice(bytes).map_err(bad)?;
    if v.version != VERSION {
        return Err(
            Fail::new("usage", "the templates need a newer crabploy than this one")
                .hint("Run: crabploy upgrade"),
        );
    }
    serde_json::from_slice(bytes).map_err(bad)
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A path for a URL: everything but unreserved characters and `/` is escaped.
fn percent_encode(path: &str) -> String {
    path.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(slug: &str, name: &str, description: &str) -> Entry {
        Entry {
            slug: slug.into(),
            name: name.into(),
            description: description.into(),
            category: "Other".into(),
            status: "validated".into(),
        }
    }

    #[test]
    fn only_plain_paths_inside_the_folder_are_accepted() {
        for ok in ["crabploy.toml", "files/a/.gitkeep", "files/..name"] {
            assert!(safe_path(ok), "{ok}");
        }
        for bad in [
            "",
            ".env",
            "/etc/passwd",
            "../x",
            "files/../../x",
            "./x",
            "a//b",
            "a/",
            "a\\..\\b",
            "C:x",
        ] {
            assert!(!safe_path(bad), "{bad}");
        }
    }

    #[test]
    fn a_name_match_comes_before_a_description_match() {
        let all = vec![
            entry("tool", "Tool", "A dashboard for Ghost"),
            entry("my-ghost", "My Ghost", ""),
            entry("ghost", "Ghost", ""),
            entry("other", "Other", ""),
        ];
        let slugs = |words: &[&str]| -> Vec<String> {
            let words: Vec<String> = words.iter().map(|w| w.to_string()).collect();
            search(all.clone(), &words)
                .into_iter()
                .map(|e| e.slug)
                .collect()
        };
        assert_eq!(slugs(&["GHOST"]), ["ghost", "my-ghost", "tool"]);
        assert_eq!(slugs(&["ghost", "dashboard"]), ["tool"]);
        assert_eq!(slugs(&[]).len(), 4);
    }
}
