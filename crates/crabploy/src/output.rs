//! What the CLI prints. With `--json`, stdout carries machine output only (one JSON value per
//! line); human text goes to stdout/stderr otherwise. Errors in JSON mode use the same
//! `{"ok":false,"error":{...}}` shape as the daemon, so agents parse one format.

use crabploy_types::{code, exit, ErrorBody, ErrorResponse, Event};

use crate::cfg::ResolveError;

#[derive(Clone, Copy)]
pub struct Out {
    pub json: bool,
}

/// The exit code for an error code the daemon (or the CLI itself) reported.
pub fn exit_code_for(code_str: &str) -> i32 {
    match code_str {
        code::UNAUTHORIZED | code::FORBIDDEN | code::PROTECTED | code::RATE_LIMITED => {
            exit::NOT_ALLOWED
        }
        c if code::is_deploy_rejection(c) => exit::DEPLOY_REJECTED,
        code::CONFLICT => exit::DEPLOY_REJECTED,
        code::BAD_REQUEST
        | code::ALREADY_EXISTS
        | code::STATE_CONFLICT
        | code::TOO_LARGE
        | "usage" => exit::USAGE,
        "unreachable" => exit::UNREACHABLE,
        _ => exit::UNEXPECTED,
    }
}

pub fn unresolved_body(e: &ResolveError) -> ErrorBody {
    let mut body = ErrorBody::new(
        match e {
            ResolveError::Other(_) => "usage",
            ResolveError::Keychain { .. } => "keychain_unavailable",
            _ => code::UNAUTHORIZED,
        },
        e.to_string(),
    );
    body.hint = e.hint();
    body
}

impl Out {
    pub fn error(&self, err: &ErrorBody) {
        if self.json {
            println!(
                "{}",
                serde_json::to_string(&ErrorResponse::new(err.clone())).expect("serializable")
            );
        } else {
            eprintln!("error: {}", err.message);
            for l in &err.last_logs {
                eprintln!("  | {l}");
            }
            if let Some(h) = &err.hint {
                eprintln!("hint: {h}");
            }
        }
    }

    /// A client-side problem (usage error, missing file, unreachable server).
    pub fn fail(&self, code_str: &str, message: impl Into<String>, hint: Option<&str>) -> i32 {
        let mut e = ErrorBody::new(code_str, message);
        if let Some(h) = hint {
            e = e.hint(h);
        }
        self.error(&e);
        exit_code_for(code_str)
    }

    /// No server to talk to, or no token for it.
    pub fn unresolved(&self, e: &ResolveError) -> i32 {
        let e = unresolved_body(e);
        self.error(&e);
        exit_code_for(&e.code)
    }

    pub fn json_value(&self, v: &impl serde::Serialize) {
        println!("{}", serde_json::to_string(v).expect("serializable"));
    }

    pub fn info(&self, text: impl AsRef<str>) {
        if !self.json {
            println!("{}", text.as_ref());
        }
    }

    pub fn progress(&self, e: &Event) {
        if self.json {
            return;
        }
        let msg = e.message.as_deref().unwrap_or("");
        let line = match (e.event.as_str(), e.status.as_str()) {
            ("build", "queued") => format!("-> {msg}"),
            ("build", "started") => "-> building the image on the server".to_owned(),
            ("build", "log") => format!("   | {msg}"),
            ("build", "ok") => "-> built the image".to_owned(),
            ("pull", "started") => format!("-> pulling {msg}"),
            ("pull", "skipped") => "-> image already on the server".to_owned(),
            ("stop", "started") => {
                "-> stopping the old version first: a short gap until the new one is up".to_owned()
            }
            ("restore", "started") => "-> starting the previous version again".to_owned(),
            ("start", "ok") => "-> started the new version".to_owned(),
            ("health", "waiting") => match e.attempt {
                Some(n) if n == 1 || n % 5 == 0 => {
                    format!("-> waiting for the health check (try {n})")
                }
                _ => return,
            },
            ("health", "ok") => "-> healthy".to_owned(),
            ("swap", "ok") => "-> traffic switched to the new version".to_owned(),
            ("drain", "timeout") => format!("-> old version drained with a warning: {msg}"),
            ("restart", "started") => format!("-> restarting: {msg}"),
            ("rollback", "started") => format!("-> rolling back {msg}"),
            _ => return,
        };
        println!("{line}");
    }
}

pub fn color_off(no_color: bool) -> bool {
    no_color || std::env::var_os("NO_COLOR").is_some()
}
