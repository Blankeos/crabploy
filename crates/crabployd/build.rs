//! Stamps the build with a version string for `--version`: the crate version, plus the git
//! commit when the release scripts pass it in `CRABPLOY_GIT_SHA` (release builds are clean
//! checkouts, so reading it from the environment keeps builds reproducible).

fn main() {
    println!("cargo:rerun-if-env-changed=CRABPLOY_GIT_SHA");
    let pkg = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let sha = std::env::var("CRABPLOY_GIT_SHA").unwrap_or_default();
    let sha: String = sha
        .trim()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(12)
        .collect();
    let version = if sha.is_empty() {
        pkg
    } else {
        format!("{pkg} ({sha})")
    };
    println!("cargo:rustc-env=CRABPLOY_VERSION={version}");
}
