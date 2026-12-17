//! What a webhook delivery asks for (ADR 0037), decided from the event name, its payload and the
//! apps connected to the repository. Pure: no I/O, so every rule is tested here.
//!
//! - `push` to a connected branch: deploy that exact commit to production.
//! - `pull_request` opened, synchronize (a new push to it) or reopened: deploy the head commit
//!   as the preview `pr-<number>`; closed: remove that preview.
//! - A pull request from a fork runs code the repository's owners did not write, with the preview
//!   envs: ignored unless the connection allows forks.

use crabploy_types::CommitInfo;
use serde_json::Value;

/// An app's link to a repository, as the router needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conn {
    pub app: String,
    pub repo: String,
    pub branch: String,
    pub path: String,
    pub allow_forks: bool,
    pub installation_id: u64,
}

/// Where a deploy goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Production,
    /// `pr-<n>`.
    Preview {
        pr: u64,
    },
}

impl Target {
    pub fn label(&self) -> Option<String> {
        match self {
            Target::Production => None,
            Target::Preview { pr } => Some(format!("pr-{pr}")),
        }
    }
}

/// Work for one connected app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Work {
    Deploy {
        conn: Conn,
        target: Target,
        commit: CommitInfo,
    },
    /// The pull request closed: remove its preview.
    RemovePreview { conn: Conn, pr: u64, sender: String },
}

impl Work {
    pub fn conn(&self) -> &Conn {
        match self {
            Work::Deploy { conn, .. } | Work::RemovePreview { conn, .. } => conn,
        }
    }

    /// The queue key: one line of work per app and environment, so a newer push replaces an
    /// older one that has not started, and a close replaces a pending preview deploy.
    pub fn key(&self) -> String {
        match self {
            Work::Deploy {
                conn,
                target: Target::Production,
                ..
            } => format!("{}#production", conn.app),
            Work::Deploy {
                conn,
                target: Target::Preview { pr },
                ..
            }
            | Work::RemovePreview { conn, pr, .. } => format!("{}#pr-{pr}", conn.app),
        }
    }

    /// One line for the delivery log and the audit log.
    pub fn describe(&self) -> String {
        match self {
            Work::Deploy {
                conn,
                target,
                commit,
            } => format!(
                "deploying {} to {} ({})",
                commit.short_sha(),
                target
                    .label()
                    .map(|l| format!("the preview {l}"))
                    .unwrap_or_else(|| "production".into()),
                conn.app
            ),
            Work::RemovePreview { conn, pr, .. } => {
                format!("removing the preview pr-{pr} ({})", conn.app)
            }
        }
    }
}

/// What a delivery leads to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// GitHub's `ping` when the webhook is created.
    Pong,
    Work(Vec<Work>),
    /// Nothing to do, and why (shown in the delivery log).
    Ignore(String),
}

fn s<'a>(v: &'a Value, path: &[&str]) -> &'a str {
    let mut cur = v;
    for p in path {
        cur = &cur[*p];
    }
    cur.as_str().unwrap_or("")
}

fn first_line(m: &str) -> String {
    m.lines().next().unwrap_or("").chars().take(200).collect()
}

/// Decide what to do with one verified delivery.
pub fn decide(event: &str, payload: &Value, conns: &[Conn]) -> Decision {
    let repo = s(payload, &["repository", "full_name"]);
    let mine: Vec<&Conn> = conns
        .iter()
        .filter(|c| c.repo.eq_ignore_ascii_case(repo))
        .collect();
    match event {
        "ping" => Decision::Pong,
        "push" => {
            if mine.is_empty() {
                return Decision::Ignore(format!("no app is connected to {repo}"));
            }
            let Some(branch) = s(payload, &["ref"]).strip_prefix("refs/heads/") else {
                return Decision::Ignore("a push of a tag, not a branch".into());
            };
            if payload["deleted"].as_bool() == Some(true) {
                return Decision::Ignore(format!("the branch {branch} was deleted"));
            }
            let sha = s(payload, &["after"]);
            if !is_sha(sha) {
                return Decision::Ignore("the push names no commit".into());
            }
            let work: Vec<Work> = mine
                .iter()
                .filter(|c| c.branch == branch)
                .map(|c| Work::Deploy {
                    conn: (*c).clone(),
                    target: Target::Production,
                    commit: CommitInfo {
                        sha: sha.to_owned(),
                        repo: c.repo.clone(),
                        message: first_line(s(payload, &["head_commit", "message"])),
                        author: pusher(payload),
                        trigger: "push".into(),
                        pr: None,
                    },
                })
                .collect();
            if work.is_empty() {
                let branches: Vec<&str> = mine.iter().map(|c| c.branch.as_str()).collect();
                return Decision::Ignore(format!(
                    "a push to {branch}; connected: {}",
                    branches.join(", ")
                ));
            }
            Decision::Work(work)
        }
        "pull_request" => {
            if mine.is_empty() {
                return Decision::Ignore(format!("no app is connected to {repo}"));
            }
            let action = s(payload, &["action"]);
            let pr = payload["number"]
                .as_u64()
                .or_else(|| payload["pull_request"]["number"].as_u64())
                .unwrap_or(0);
            if pr == 0 {
                return Decision::Ignore("a pull request with no number".into());
            }
            let pull = &payload["pull_request"];
            let head_repo = s(pull, &["head", "repo", "full_name"]);
            let base_repo = s(pull, &["base", "repo", "full_name"]);
            // a fork whose repository was deleted has no head repo at all: still a fork
            let fork = head_repo.is_empty() || !head_repo.eq_ignore_ascii_case(base_repo);
            let sender = s(payload, &["sender", "login"]).to_owned();
            let allowed: Vec<&&Conn> = mine.iter().filter(|c| !fork || c.allow_forks).collect();
            if allowed.is_empty() {
                return Decision::Ignore(format!(
                    "pull request #{pr} comes from the fork {}; previews of forks are off (crabploy git connect --allow-forks)",
                    if head_repo.is_empty() { "(deleted)" } else { head_repo }
                ));
            }
            match action {
                "opened" | "synchronize" | "reopened" => {
                    let sha = s(pull, &["head", "sha"]);
                    if !is_sha(sha) {
                        return Decision::Ignore("the pull request names no commit".into());
                    }
                    Decision::Work(
                        allowed
                            .iter()
                            .map(|c| Work::Deploy {
                                conn: (**c).clone(),
                                target: Target::Preview { pr },
                                commit: CommitInfo {
                                    sha: sha.to_owned(),
                                    repo: c.repo.clone(),
                                    message: first_line(s(pull, &["title"])),
                                    author: sender.clone(),
                                    trigger: "pull_request".into(),
                                    pr: Some(pr),
                                },
                            })
                            .collect(),
                    )
                }
                "closed" => Decision::Work(
                    allowed
                        .iter()
                        .map(|c| Work::RemovePreview {
                            conn: (**c).clone(),
                            pr,
                            sender: sender.clone(),
                        })
                        .collect(),
                ),
                other => Decision::Ignore(format!("pull request #{pr} was {other}")),
            }
        }
        "installation" | "installation_repositories" => Decision::Ignore(format!(
            "the app's installation changed ({})",
            s(payload, &["action"])
        )),
        other => Decision::Ignore(format!("the {other} event is not used")),
    }
}

fn pusher(payload: &Value) -> String {
    let p = s(payload, &["sender", "login"]);
    if p.is_empty() {
        s(payload, &["pusher", "name"]).to_owned()
    } else {
        p.to_owned()
    }
}

fn is_sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()) && s.bytes().any(|b| b != b'0')
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const A: &str = "1111111111111111111111111111111111111111";
    const B: &str = "2222222222222222222222222222222222222222";

    fn conn(app: &str, branch: &str, forks: bool) -> Conn {
        Conn {
            app: app.into(),
            repo: "acme/shop".into(),
            branch: branch.into(),
            path: ".".into(),
            allow_forks: forks,
            installation_id: 7,
        }
    }

    /// The shape of GitHub's `push` payload, the fields the server reads.
    fn push(r#ref: &str, after: &str) -> Value {
        json!({
            "ref": r#ref, "after": after, "deleted": false,
            "repository": {"full_name": "acme/shop"},
            "head_commit": {"message": "Fix the cart\n\nLonger text"},
            "pusher": {"name": "carlo"}, "sender": {"login": "carlo"}
        })
    }

    fn pull(action: &str, head_repo: Option<&str>) -> Value {
        json!({
            "action": action, "number": 42,
            "repository": {"full_name": "acme/shop"},
            "pull_request": {
                "number": 42, "title": "New checkout",
                "head": {"sha": B, "ref": "checkout", "repo": head_repo.map(|r| json!({"full_name": r}))},
                "base": {"ref": "main", "repo": {"full_name": "acme/shop"}}
            },
            "sender": {"login": "mia"}
        })
    }

    #[test]
    fn a_push_to_the_connected_branch_deploys_that_commit_to_production() {
        let d = decide(
            "push",
            &push("refs/heads/main", A),
            &[conn("shop", "main", false)],
        );
        let Decision::Work(w) = d else {
            panic!("{d:?}")
        };
        assert_eq!(w.len(), 1);
        let Work::Deploy { target, commit, .. } = &w[0] else {
            panic!()
        };
        assert_eq!(*target, Target::Production);
        assert_eq!(commit.sha, A);
        assert_eq!(commit.message, "Fix the cart", "the first line only");
        assert_eq!(commit.author, "carlo");
        assert_eq!(w[0].key(), "shop#production");
    }

    #[test]
    fn pushes_that_deploy_nothing_say_why() {
        let c = [conn("shop", "main", false)];
        let cases = [
            (push("refs/heads/feature", A), "a push to feature"),
            (push("refs/tags/v1", A), "tag"),
            (
                json!({"ref": "refs/heads/main", "after": "0000000000000000000000000000000000000000", "deleted": true, "repository": {"full_name": "acme/shop"}}),
                "deleted",
            ),
            (
                json!({"ref": "refs/heads/main", "after": A, "repository": {"full_name": "acme/other"}}),
                "no app is connected to acme/other",
            ),
        ];
        for (payload, why) in cases {
            match decide("push", &payload, &c) {
                Decision::Ignore(m) => assert!(m.contains(why), "{m} / {why}"),
                d => panic!("{why}: {d:?}"),
            }
        }
    }

    #[test]
    fn a_pull_request_makes_and_removes_its_preview() {
        let c = [conn("shop", "main", false)];
        for action in ["opened", "synchronize", "reopened"] {
            let Decision::Work(w) = decide("pull_request", &pull(action, Some("acme/shop")), &c)
            else {
                panic!("{action}")
            };
            let Work::Deploy { target, commit, .. } = &w[0] else {
                panic!()
            };
            assert_eq!(*target, Target::Preview { pr: 42 }, "{action}");
            assert_eq!((commit.sha.as_str(), commit.pr), (B, Some(42)));
            assert_eq!(w[0].key(), "shop#pr-42");
        }
        let Decision::Work(w) = decide("pull_request", &pull("closed", Some("acme/shop")), &c)
        else {
            panic!()
        };
        assert!(matches!(&w[0], Work::RemovePreview { pr: 42, .. }));
        assert_eq!(
            w[0].key(),
            "shop#pr-42",
            "a close replaces a pending preview deploy"
        );
        assert!(matches!(
            decide("pull_request", &pull("labeled", Some("acme/shop")), &c),
            Decision::Ignore(_)
        ));
    }

    #[test]
    fn a_pull_request_from_a_fork_is_ignored_unless_the_app_allows_forks() {
        for head in [Some("stranger/shop"), None] {
            match decide(
                "pull_request",
                &pull("opened", head),
                &[conn("shop", "main", false)],
            ) {
                Decision::Ignore(m) => {
                    assert!(m.contains("fork") && m.contains("--allow-forks"), "{m}")
                }
                d => panic!("{head:?}: {d:?}"),
            }
            assert!(matches!(
                decide(
                    "pull_request",
                    &pull("opened", head),
                    &[conn("shop", "main", true)]
                ),
                Decision::Work(_)
            ));
        }
        // two apps on one repository: only the one that allows forks gets the preview
        let Decision::Work(w) = decide(
            "pull_request",
            &pull("opened", Some("stranger/shop")),
            &[conn("shop", "main", false), conn("docs", "main", true)],
        ) else {
            panic!()
        };
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].conn().app, "docs");
    }

    #[test]
    fn ping_and_other_events() {
        assert_eq!(decide("ping", &json!({"zen": "x"}), &[]), Decision::Pong);
        assert!(matches!(
            decide("issues", &json!({}), &[]),
            Decision::Ignore(_)
        ));
        assert!(matches!(
            decide("installation", &json!({"action": "created"}), &[]),
            Decision::Ignore(m) if m.contains("created")
        ));
    }
}
