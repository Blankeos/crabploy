//! The build context of `build = "."` (ADR 0028): the directory the Dockerfile builds from,
//! packed into one `.tar.gz` for upload, honouring `.dockerignore` the way Docker does.
//!
//! Always left out unless `.dockerignore` says `!.git`: the `.git` directory. The Dockerfile
//! and `.dockerignore` are always kept, because the build needs them.

use std::path::{Path, PathBuf};

/// A packed context in a temporary file; the file is removed when this is dropped.
pub struct Packed {
    pub path: PathBuf,
    /// Size of the compressed archive.
    pub bytes: u64,
    /// Files and symlinks in it.
    pub files: usize,
}

impl Drop for Packed {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// One line of `.dockerignore`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Rule {
    pattern: String,
    /// A `!` line: put back what an earlier line left out.
    negate: bool,
}

/// The longest `.dockerignore` pattern used; no real one comes near it.
const MAX_PATTERN: usize = 1024;

/// Read `.dockerignore` text: comments (`#`) and blank lines are skipped, a leading `/` or `./`
/// is dropped, `!` negates. The default `.git` line comes first, so the file can undo it.
fn parse_rules(text: &str) -> Vec<Rule> {
    let mut rules = vec![Rule {
        pattern: ".git".into(),
        negate: false,
    }];
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (negate, mut p) = match line.strip_prefix('!') {
            Some(rest) => (true, rest.trim()),
            None => (false, line),
        };
        while let Some(rest) = p.strip_prefix("./").or_else(|| p.strip_prefix('/')) {
            p = rest;
        }
        let p = p.trim_end_matches('/');
        if p.is_empty() || p == "." || p.len() > MAX_PATTERN {
            continue;
        }
        rules.push(Rule {
            pattern: p.to_owned(),
            negate,
        });
    }
    rules
}

/// Docker's `filepath.Match` with `**`: `*` is any run of characters except `/`, `?` one
/// character except `/`, `**` anything including `/`, `**/` zero or more directories,
/// `[a-z]` / `[^a-z]` a class, `\x` a literal.
fn glob(pat: &[u8], txt: &[u8]) -> bool {
    glob_from(pat, txt, &mut Failed::new())
}

/// The (pattern, text) lengths left at a `*` that are known not to match, so a pattern with many
/// stars is not tried over and over.
type Failed = std::collections::HashSet<(usize, usize)>;

fn glob_from(pat: &[u8], txt: &[u8], failed: &mut Failed) -> bool {
    if pat.first() == Some(&b'*') && failed.contains(&(pat.len(), txt.len())) {
        return false;
    }
    let hit = match pat.first() {
        None => txt.is_empty(),
        Some(b'*') if pat.get(1) == Some(&b'*') => {
            if pat.get(2) == Some(&b'/') {
                let rest = &pat[3..];
                if glob_from(rest, txt, failed) {
                    return true;
                }
                // `(.*/)?`: any text that ends with a slash
                txt.iter()
                    .enumerate()
                    .filter(|(_, c)| **c == b'/')
                    .any(|(i, _)| glob_from(rest, &txt[i + 1..], failed))
            } else {
                let rest = &pat[2..];
                (0..=txt.len()).any(|i| glob_from(rest, &txt[i..], failed))
            }
        }
        Some(b'*') => {
            let rest = &pat[1..];
            let mut i = 0;
            loop {
                if glob_from(rest, &txt[i..], failed) {
                    return true;
                }
                if i == txt.len() || txt[i] == b'/' {
                    return false;
                }
                i += 1;
            }
        }
        Some(b'?') => {
            matches!(txt.first(), Some(c) if *c != b'/') && glob_from(&pat[1..], &txt[1..], failed)
        }
        Some(b'[') => match (class_end(pat), txt.first()) {
            (Some(end), Some(c)) if *c != b'/' => {
                class_matches(&pat[1..end], *c) && glob_from(&pat[end + 1..], &txt[1..], failed)
            }
            // no closing bracket: a literal `[`
            (None, Some(b'[')) => glob_from(&pat[1..], &txt[1..], failed),
            _ => false,
        },
        Some(b'\\') if pat.len() > 1 => {
            txt.first() == Some(&pat[1]) && glob_from(&pat[2..], &txt[1..], failed)
        }
        Some(c) => txt.first() == Some(c) && glob_from(&pat[1..], &txt[1..], failed),
    };
    if !hit && pat.first() == Some(&b'*') {
        failed.insert((pat.len(), txt.len()));
    }
    hit
}

/// Index of the `]` that closes the class starting at `pat[0] == '['`.
fn class_end(pat: &[u8]) -> Option<usize> {
    let mut i = 1;
    if matches!(pat.get(i), Some(b'^' | b'!')) {
        i += 1;
    }
    // a `]` right after the opening is a member, not the end
    if pat.get(i) == Some(&b']') {
        i += 1;
    }
    while i < pat.len() {
        match pat[i] {
            b'\\' => i += 2,
            b']' => return Some(i),
            _ => i += 1,
        }
    }
    None
}

fn class_matches(body: &[u8], c: u8) -> bool {
    let (negate, body) = match body.first() {
        Some(b'^' | b'!') => (true, &body[1..]),
        _ => (false, body),
    };
    let mut hit = false;
    let mut i = 0;
    while i < body.len() {
        let mut lo = body[i];
        if lo == b'\\' && i + 1 < body.len() {
            i += 1;
            lo = body[i];
        }
        if body.get(i + 1) == Some(&b'-') && i + 2 < body.len() {
            let hi = body[i + 2];
            if lo <= c && c <= hi {
                hit = true;
            }
            i += 3;
        } else {
            if lo == c {
                hit = true;
            }
            i += 1;
        }
    }
    hit != negate
}

/// Does a rule's pattern match this path, or one of the directories above it?
fn rule_hits(pattern: &str, path: &str) -> bool {
    if glob(pattern.as_bytes(), path.as_bytes()) {
        return true;
    }
    // a pattern that matches a parent directory leaves out everything inside it
    let mut end = path.len();
    while let Some(i) = path[..end].rfind('/') {
        if glob(pattern.as_bytes(), &path.as_bytes()[..i]) {
            return true;
        }
        end = i;
    }
    false
}

/// A local env file with real values (`.env`, `.env.production`, `.env.local`, ...), which is
/// how Crabploy itself tells people to keep their values next to `crabploy.toml`. It is never
/// sent with the build context unless `.dockerignore` puts it back (`!.env`): a `COPY . .` would
/// otherwise bake every secret into the image. Examples and schemas hold no values and are sent.
fn local_env_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.strip_prefix(".env") {
        Some("") => true,
        Some(rest) => {
            rest.starts_with('.')
                && !matches!(
                    &rest[1..],
                    "example" | "sample" | "template" | "schema" | "dist" | "defaults"
                )
        }
        None => false,
    }
}

/// Is `path` (relative, `/`-separated) left out? Later lines win, the way Docker applies them.
fn excluded(rules: &[Rule], path: &str) -> bool {
    let mut out = local_env_file(path);
    for r in rules {
        if rule_hits(&r.pattern, path) {
            out = !r.negate;
        }
    }
    out
}

/// The most a context may weigh on the laptop before it is even uploaded.
const HARD_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Pack `dir` into a temporary `.tar.gz`. `dockerfile` is the path of the Dockerfile inside it.
pub fn pack(dir: &Path, dockerfile: &str) -> Result<Packed, String> {
    let root = dir
        .canonicalize()
        .map_err(|e| format!("the build context {} is not readable: {e}", dir.display()))?;
    if !root.is_dir() {
        return Err(format!(
            "the build context {} is not a directory",
            dir.display()
        ));
    }
    if !root.join(dockerfile).is_file() {
        return Err(format!(
            "no Dockerfile at {} in the build context {}",
            dockerfile,
            dir.display()
        ));
    }
    let rules =
        parse_rules(&std::fs::read_to_string(root.join(".dockerignore")).unwrap_or_default());
    let has_negation = rules.iter().any(|r| r.negate);
    let tmp = std::env::temp_dir().join(format!(
        "crabploy-context-{}-{}.tar.gz",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    // a new file only this user can read: never one another local user placed (or linked) there
    let file = {
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        o.open(&tmp)
            .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?
    };
    // From here on the temp file is removed on every path out, through `Packed`'s drop.
    let mut packed = Packed {
        path: tmp,
        bytes: 0,
        files: 0,
    };
    let gz = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
    let mut tar = tar::Builder::new(gz);
    tar.follow_symlinks(false);
    // Plain entries only: with sparse on (tar's default), a file with holes on Linux (a git
    // checkout can make one, e.g. a `bun.lockb`) goes in as a GNU sparse entry, which servers
    // before this fix skipped when unpacking, so the file was missing from the build.
    tar.sparse(false);
    let keep = [dockerfile.trim_start_matches("./"), ".dockerignore"];
    let mut stack: Vec<(PathBuf, String)> = vec![(root.clone(), String::new())];
    let mut seen_bytes = 0u64;
    while let Some((abs, rel)) = stack.pop() {
        let mut entries: Vec<_> = std::fs::read_dir(&abs)
            .map_err(|e| format!("cannot read {}: {e}", abs.display()))?
            .flatten()
            .collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            let rel_path = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            let ft = e
                .file_type()
                .map_err(|e| format!("cannot read {rel_path}: {e}"))?;
            let left_out = excluded(&rules, &rel_path) && !keep.contains(&rel_path.as_str());
            if ft.is_dir() {
                if left_out && !has_negation {
                    continue;
                }
                if !left_out {
                    tar.append_dir(&rel_path, e.path())
                        .map_err(|e| format!("cannot pack {rel_path}: {e}"))?;
                }
                stack.push((e.path(), rel_path));
            } else if left_out {
                continue;
            } else if ft.is_file() || ft.is_symlink() {
                if ft.is_file() {
                    seen_bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
                    if seen_bytes > HARD_MAX_BYTES * 4 {
                        return Err(
                            "the build context is far too big; add large folders to .dockerignore"
                                .into(),
                        );
                    }
                }
                tar.append_path_with_name(e.path(), &rel_path)
                    .map_err(|e| format!("cannot pack {rel_path}: {e}"))?;
                packed.files += 1;
            }
            // sockets, fifos and devices are not part of a context
        }
    }
    let gz = tar
        .into_inner()
        .map_err(|e| format!("cannot finish the archive: {e}"))?;
    gz.finish()
        .map_err(|e| format!("cannot finish the archive: {e}"))?;
    packed.bytes = std::fs::metadata(&packed.path)
        .map(|m| m.len())
        .map_err(|e| e.to_string())?;
    if packed.bytes > HARD_MAX_BYTES {
        return Err(format!(
            "the build context is {} MB compressed; add large folders (node_modules, build output) to .dockerignore",
            packed.bytes / 1024 / 1024
        ));
    }
    Ok(packed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::Read;

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "crabploy-ctx-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn put(dir: &Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    #[test]
    fn a_pattern_with_many_stars_is_quick() {
        let pat = format!("{}b", "**/*a".repeat(20));
        let txt = "a/".repeat(60) + "c";
        assert!(!glob(pat.as_bytes(), txt.as_bytes()));
        assert!(glob("*a*a*b".as_bytes(), "xaxaxxb".as_bytes()));
    }

    fn names(p: &Packed) -> Vec<String> {
        let f = File::open(&p.path).unwrap();
        let mut a = tar::Archive::new(flate2::read::GzDecoder::new(f));
        let mut v: Vec<String> = a
            .entries()
            .unwrap()
            .map(|e| e.unwrap().path().unwrap().to_string_lossy().into_owned())
            .map(|s| s.trim_end_matches('/').to_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn globs_follow_dockerignore_rules() {
        let yes = |p: &str, t: &str| assert!(glob(p.as_bytes(), t.as_bytes()), "{p} vs {t}");
        let no = |p: &str, t: &str| assert!(!glob(p.as_bytes(), t.as_bytes()), "{p} vs {t}");
        yes("*.md", "README.md");
        no("*.md", "docs/README.md"); // `*` stops at a slash
        yes("**/*.md", "docs/a/README.md");
        yes("**/*.md", "README.md"); // `**/` can be empty
        yes("docs/**", "docs/a/b.txt");
        yes("temp?", "temp1");
        no("temp?", "temp12");
        yes("[a-c]at", "bat");
        no("[^a-c]at", "bat");
        yes("a\\*b", "a*b");
        yes("node_modules", "node_modules");
        no("node_modules", "src/node_modules"); // patterns are rooted at the context
        yes("**/node_modules", "src/node_modules");
    }

    #[test]
    fn dockerignore_parsing_and_later_lines_win() {
        let rules = parse_rules("# comment\n\n/dist\n./tmp/\n*.log\n!keep.log\n");
        assert!(excluded(&rules, "dist"));
        assert!(
            excluded(&rules, "dist/app.js"),
            "a parent match leaves out the inside"
        );
        assert!(excluded(&rules, "tmp"));
        assert!(excluded(&rules, "x.log"));
        assert!(!excluded(&rules, "keep.log"), "`!` puts it back");
        assert!(excluded(&rules, ".git"), ".git is left out by default");
        assert!(excluded(&rules, ".git/HEAD"));
        let rules = parse_rules("!.git\n");
        assert!(!excluded(&rules, ".git/HEAD"), "`!.git` undoes the default");
    }

    #[test]
    fn local_env_files_stay_on_the_laptop_unless_dockerignore_puts_them_back() {
        let d = tmpdir("envfiles");
        put(&d, "Dockerfile", "FROM scratch\nCOPY . .\n");
        for f in [
            ".env",
            ".env.production",
            ".env.preview",
            ".env.local",
            "web/.env",
            ".env.example",
            ".env.schema",
            ".envrc",
            "src/env.ts",
        ] {
            put(&d, f, "SECRET=x\n");
        }
        let n = names(&pack(&d, "Dockerfile").unwrap());
        for gone in [
            ".env",
            ".env.production",
            ".env.preview",
            ".env.local",
            "web/.env",
        ] {
            assert!(
                !n.contains(&gone.to_owned()),
                "{gone} must stay home: {n:?}"
            );
        }
        for sent in [".env.example", ".env.schema", ".envrc", "src/env.ts"] {
            assert!(
                n.contains(&sent.to_owned()),
                "{sent} holds no values: {n:?}"
            );
        }
        put(&d, ".dockerignore", "!.env.production\n");
        let n = names(&pack(&d, "Dockerfile").unwrap());
        assert!(
            n.contains(&".env.production".to_owned()),
            "put back on purpose: {n:?}"
        );
        assert!(!n.contains(&".env".to_owned()), "{n:?}");
    }

    /// A file with holes goes in as a plain entry with all its bytes, never a GNU sparse one
    /// (which older servers skipped when unpacking, so the file was missing from the build).
    #[test]
    fn files_with_holes_are_packed_as_plain_files() {
        use std::io::{Seek, SeekFrom, Write};
        let d = tmpdir("sparse");
        put(&d, "Dockerfile", "FROM scratch\n");
        let mut f = std::fs::File::create(d.join("holes.bin")).unwrap();
        f.seek(SeekFrom::Start(1 << 20)).unwrap();
        f.write_all(b"end").unwrap();
        drop(f);
        let p = pack(&d, "Dockerfile").unwrap();
        let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(File::open(&p.path).unwrap()));
        let mut seen = false;
        for e in ar.entries().unwrap() {
            let mut e = e.unwrap();
            if e.path().unwrap().to_str() == Some("holes.bin") {
                assert_eq!(e.header().entry_type(), tar::EntryType::Regular);
                let mut body = Vec::new();
                e.read_to_end(&mut body).unwrap();
                assert_eq!(body.len(), (1 << 20) + 3);
                assert!(body.ends_with(b"end"));
                seen = true;
            }
        }
        assert!(seen, "holes.bin is in the context");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn packing_honours_dockerignore_and_keeps_the_dockerfile() {
        let d = tmpdir("pack");
        put(&d, "Dockerfile", "FROM scratch\n");
        put(&d, "server.js", "console.log(1)\n");
        put(&d, "node_modules/x/index.js", "x\n");
        put(&d, "dist/out.js", "y\n");
        put(&d, ".git/HEAD", "ref\n");
        put(&d, "src/keep.txt", "k\n");
        put(&d, "src/skip.log", "s\n");
        put(
            &d,
            ".dockerignore",
            "node_modules\ndist\n**/*.log\nDockerfile\n",
        );
        let p = pack(&d, "Dockerfile").unwrap();
        let n = names(&p);
        assert!(
            n.contains(&"Dockerfile".to_owned()),
            "the Dockerfile is always sent: {n:?}"
        );
        assert!(n.contains(&".dockerignore".to_owned()));
        assert!(n.contains(&"server.js".to_owned()));
        assert!(n.contains(&"src/keep.txt".to_owned()));
        for gone in [
            "node_modules",
            "dist",
            ".git",
            "src/skip.log",
            "node_modules/x/index.js",
        ] {
            assert!(
                !n.contains(&gone.to_owned()),
                "{gone} must be left out: {n:?}"
            );
        }
        assert!(p.bytes > 0 && p.files >= 4);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&p.path).unwrap().permissions().mode() & 0o777;
            assert_eq!(
                mode, 0o600,
                "the archive in the shared temp folder is the user's only"
            );
        }
        let path = p.path.clone();
        drop(p);
        assert!(!path.exists(), "the temporary archive is removed");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_negation_can_put_a_file_back_inside_a_left_out_folder() {
        let d = tmpdir("neg");
        put(&d, "Dockerfile", "FROM scratch\n");
        put(&d, "assets/a.png", "a\n");
        put(&d, "assets/keep/b.png", "b\n");
        put(&d, ".dockerignore", "assets/*\n!assets/keep\n");
        let p = pack(&d, "Dockerfile").unwrap();
        let n = names(&p);
        assert!(n.contains(&"assets/keep/b.png".to_owned()), "{n:?}");
        assert!(!n.contains(&"assets/a.png".to_owned()), "{n:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_missing_dockerfile_is_a_plain_error() {
        let d = tmpdir("nodf");
        put(&d, "server.js", "x\n");
        let e = pack(&d, "Dockerfile").err().unwrap();
        assert!(e.contains("no Dockerfile"), "{e}");
        let e = pack(&d.join("nope"), "Dockerfile").err().unwrap();
        assert!(e.contains("not readable"), "{e}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_dockerfile_in_a_subfolder_works() {
        let d = tmpdir("sub");
        put(&d, "docker/Dockerfile.prod", "FROM scratch\n");
        put(&d, "app.js", "1\n");
        let p = pack(&d, "docker/Dockerfile.prod").unwrap();
        let mut s = String::new();
        let f = File::open(&p.path).unwrap();
        let mut a = tar::Archive::new(flate2::read::GzDecoder::new(f));
        for e in a.entries().unwrap() {
            let mut e = e.unwrap();
            if e.path().unwrap().ends_with("Dockerfile.prod") {
                e.read_to_string(&mut s).unwrap();
            }
        }
        assert_eq!(s, "FROM scratch\n");
        let _ = std::fs::remove_dir_all(&d);
    }
}
