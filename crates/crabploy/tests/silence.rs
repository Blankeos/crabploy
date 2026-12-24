//! No command waits or ends in silence: prompts at a terminal, a line for a slow server, a limit
//! on every wait, and a line for every empty result. The terminal is a real one (a pty), and the
//! server a stand-in that answers only when the test lets it.

use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use crabploy::http::{Api, ApiError, Quiet};

use super::golden::{fixed, mock, run_with, workdir, Handler, Run, Seen};

/// Far longer than any step takes; only a hang reaches it.
const HANG: Duration = Duration::from_secs(20);

/// The CLI in a terminal of its own: stdin and stderr are the terminal, stdout is a pipe, so a
/// test sees what a person reads apart from what a script would get.
struct Terminal {
    child: Child,
    screen: std::fs::File,
    bytes: mpsc::Receiver<Vec<u8>>,
    shown: String,
}

impl Terminal {
    fn run(dir: &std::path::Path, envs: &[(&str, &str)], args: &[&str]) -> Terminal {
        let (mut screen, mut tty) = (0, 0);
        // SAFETY: valid out pointers; the name, settings and size may be null.
        let made = unsafe {
            libc::openpty(
                &mut screen,
                &mut tty,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(made, 0, "{}", std::io::Error::last_os_error());
        // SAFETY: openpty just opened both, and nothing else owns them.
        let (screen, tty) = unsafe {
            (
                std::fs::File::from_raw_fd(screen),
                OwnedFd::from_raw_fd(tty),
            )
        };
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_crabploy"));
        cmd.current_dir(dir)
            .args(args)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("CRABPLOY_CONFIG_DIR", dir.join("cfg"))
            .stdin(tty.try_clone().unwrap())
            .stderr(tty)
            .stdout(Stdio::piped());
        for (k, v) in envs {
            cmd.env(k, v);
        }
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = cmd.spawn().unwrap();
        let mut reader = screen.try_clone().unwrap();
        let (tx, bytes) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0; 4096];
            while let Ok(n @ 1..) = reader.read(&mut buf) {
                if tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        Terminal {
            child,
            screen,
            bytes,
            shown: String::new(),
        }
    }

    /// Read the screen until `text` is on it.
    fn wait_for(&mut self, text: &str) {
        let end = Instant::now() + HANG;
        while !self.shown.contains(text) {
            let left = end.saturating_duration_since(Instant::now());
            match self.bytes.recv_timeout(left) {
                Ok(b) => self.shown.push_str(&String::from_utf8_lossy(&b)),
                Err(_) => {
                    let _ = self.child.kill();
                    panic!("no {text:?} on the screen: {:?}", self.shown);
                }
            }
        }
    }

    /// Wait until the CLI has turned echo off (`false`), as a person who sees the prompt has.
    fn wait_for_echo(&self, on: bool) {
        let end = Instant::now() + HANG;
        while self.echo() != on {
            assert!(Instant::now() < end, "echo is still {}", !on);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn echo(&self) -> bool {
        // SAFETY: a zeroed termios is a valid out value for tcgetattr.
        let mut t: libc::termios = unsafe { std::mem::zeroed() };
        // SAFETY: an open terminal and a valid pointer.
        assert_eq!(
            unsafe { libc::tcgetattr(self.screen.as_raw_fd(), &mut t) },
            0
        );
        t.c_lflag & libc::ECHO != 0
    }

    fn type_(&mut self, keys: &str) {
        self.screen.write_all(keys.as_bytes()).unwrap();
    }

    /// Wait for the end. `code` is minus the signal number when a signal ended it.
    fn end(mut self) -> Run {
        let mut stdout = String::new();
        let mut pipe = self.child.stdout.take().unwrap();
        let end = Instant::now() + HANG;
        let status = loop {
            if let Some(s) = self.child.try_wait().unwrap() {
                break s;
            }
            if Instant::now() > end {
                let _ = self.child.kill();
                panic!("still running; on the screen: {:?}", self.shown);
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        pipe.read_to_string(&mut stdout).unwrap();
        while let Ok(b) = self.bytes.recv_timeout(Duration::from_millis(50)) {
            self.shown.push_str(&String::from_utf8_lossy(&b));
        }
        Run {
            code: status
                .code()
                .unwrap_or_else(|| -status.signal().unwrap_or(0)),
            stdout,
            stderr: self.shown,
        }
    }
}

const SET_OK: &str = "{\"ok\":true,\"app\":\"myapp\",\"set\":[\"API_KEY\"],\"removed\":[]}";

fn sent(seen: &Seen) -> Vec<serde_json::Value> {
    let requests = seen.requests.lock().unwrap();
    requests
        .iter()
        .map(|r| serde_json::from_str(&r.3).unwrap_or_default())
        .collect()
}

/// A stand-in server, a folder with a crabploy.toml, and the environment that points there.
struct Stage {
    seen: Seen,
    dir: std::path::PathBuf,
    url: String,
}

impl Stage {
    async fn new(name: &str, handler: Handler) -> Stage {
        let (addr, seen) = mock(handler).await;
        Stage {
            seen,
            dir: workdir(name),
            url: format!("http://{addr}"),
        }
    }
    fn envs(&self) -> [(&str, &str); 2] {
        [
            ("CRABPLOY_SERVER", self.url.as_str()),
            ("CRABPLOY_TOKEN", "cb_key"),
        ]
    }
    fn at_terminal(&self, args: &[&str]) -> Terminal {
        Terminal::run(&self.dir, &self.envs(), args)
    }
    fn piped(&self, stdin: &str, args: &[&str]) -> Run {
        run_with(&self.dir, &self.envs(), stdin, args)
    }
}

// ---- values from standard input -----------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn env_set_at_a_terminal_asks_for_the_value_hides_it_and_takes_one_line() {
    let s = Stage::new("ask", fixed(200, SET_OK)).await;
    let mut t = s.at_terminal(&["env", "set", "API_KEY", "-"]);
    t.wait_for("Value for API_KEY (hidden), then Enter: ");
    t.wait_for_echo(false);
    t.type_("s3cret-value\r");
    let r = t.end();
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout, "Set API_KEY.\n");
    assert!(!r.stderr.contains("s3cret"), "{}", r.stderr);
    assert_eq!(sent(&s.seen)[0]["set"][0]["value"], "s3cret-value");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pasted_value_with_several_lines_is_refused_not_cut_to_its_first() {
    let s = Stage::new("paste", fixed(200, SET_OK)).await;
    let mut t = s.at_terminal(&["env", "set", "API_KEY", "-"]);
    t.wait_for("Value for API_KEY");
    t.wait_for_echo(false);
    t.type_("line one\rline two\r");
    let r = t.end();
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains("more than one line"), "{}", r.stderr);
    assert!(sent(&s.seen).is_empty(), "nothing may be sent");
}

#[tokio::test(flavor = "multi_thread")]
async fn ctrl_c_at_the_hidden_prompt_ends_the_command_and_gives_the_terminal_back() {
    let s = Stage::new("ctrlc", fixed(200, SET_OK)).await;
    let mut t = s.at_terminal(&["env", "set", "API_KEY", "-"]);
    t.wait_for("Value for API_KEY");
    t.wait_for_echo(false);
    t.type_("half\u{3}");
    t.wait_for_echo(true);
    let r = t.end();
    assert_eq!(r.code, -libc::SIGINT, "{}", r.stderr);
    assert!(sent(&s.seen).is_empty(), "nothing may be sent");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_piped_value_keeps_its_lines_and_prints_no_prompt() {
    let s = Stage::new("pipe", fixed(200, SET_OK)).await;
    let r = s.piped("line one\nline two\n", &["env", "set", "API_KEY", "-"]);
    assert_eq!((r.code, r.stderr.as_str()), (0, ""));
    assert_eq!(sent(&s.seen)[0]["set"][0]["value"], "line one\nline two");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_piped_value_is_refused_and_says_how_to_set_one_on_purpose() {
    let s = Stage::new("empty", fixed(200, SET_OK)).await;
    let r = s.piped("\n", &["env", "set", "API_KEY", "-"]);
    assert_eq!(r.code, 2);
    assert!(
        r.stderr.contains("crabploy env set API_KEY="),
        "{}",
        r.stderr
    );
    assert!(sent(&s.seen).is_empty(), "nothing may be sent");
}

#[tokio::test(flavor = "multi_thread")]
async fn password_stdin_at_a_terminal_asks_for_the_password() {
    let s = Stage::new(
        "pwask",
        fixed(
            401,
            "{\"ok\":false,\"error\":{\"code\":\"UNAUTHORIZED\",\"message\":\"no\"}}",
        ),
    )
    .await;
    let args = ["login", &s.url, "--email", "a@example.com"];
    let mut t = Terminal::run(&s.dir, &[], &[&args[..], &["--password-stdin"]].concat());
    t.wait_for("Password: ");
    t.wait_for_echo(false);
    t.type_("correct horse battery\r");
    let r = t.end();
    assert!(!r.stderr.contains("correct horse"), "{}", r.stderr);
    assert_eq!(sent(&s.seen)[0]["password"], "correct horse battery");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stray_enter_while_signing_in_does_not_switch_off_the_way_to_a_password() {
    let s = Stage::new(
        "stray",
        Arc::new(|_, path| {
            let body = if path.ends_with("/poll") {
                "{\"ok\":true,\"pending\":true}"
            } else {
                "{\"ok\":true,\"provider\":\"google\",\"device_code\":\"d\",\"user_code\":\"AB-CD\",\"verification_url\":\"https://crabploy.example.com/x\",\"interval_secs\":1,\"expires_in_secs\":600}"
            };
            (200, body.to_owned())
        }),
    )
    .await;
    let mut t = Terminal::run(&s.dir, &[], &["login", &s.url, "--no-browser"]);
    t.wait_for("type p and Enter");
    t.type_("\rp\r");
    t.wait_for("Email: ");
    t.type_("\u{3}");
    assert_eq!(t.end().code, -libc::SIGINT);
}

// ---- slow and silent servers --------------------------------------------------------------------

/// A server that holds every answer back until the test sends one.
fn held() -> (mpsc::Sender<(u16, String)>, Handler) {
    let (answer, answers) = mpsc::channel();
    let answers = Mutex::new(answers);
    let handler: Handler =
        Arc::new(move |_, _| answers.lock().unwrap().recv_timeout(HANG).unwrap());
    (answer, handler)
}

#[tokio::test(flavor = "multi_thread")]
async fn env_rm_says_it_waits_for_a_slow_server_and_then_what_it_removed() {
    let (answer, handler) = held();
    let s = Stage::new("slow", handler).await;
    let mut t = s.at_terminal(&["env", "rm", "API_KEY", "--target", "all"]);
    t.wait_for(&format!(
        "Waiting for {} to answer. Ctrl+C stops.",
        &s.url["http://".len()..]
    ));
    let body = "{\"ok\":true,\"app\":\"myapp\",\"set\":[],\"removed\":[\"API_KEY\"]}";
    answer.send((200, body.into())).unwrap();
    let r = t.end();
    assert_eq!((r.code, r.stdout.as_str()), (0, "Removed API_KEY.\n"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_the_server_never_starts_is_given_up() {
    let (_answer, handler) = held();
    let s = Stage::new("nostart", handler).await;
    let quiet = Quiet {
        after: HANG,
        text: "",
    };
    let api = Api::new(&s.url, "cb_key");
    let start = Duration::from_millis(50);
    let work = api.stream_lines_within(
        start,
        hyper::Method::GET,
        "/v1/apps/myapp/logs",
        None::<&()>,
        &quiet,
        |_| {},
    );
    let r = tokio::time::timeout(HANG, work).await.expect("it hangs");
    assert!(matches!(r, Err(ApiError::Unreachable(_))), "{r:?}");
}

/// Both services are read at the same time: the first one asked for is held back until the other
/// one's line is on the screen, so following them one after the other never gets there. A service
/// with nothing running says so and does not stop the rest.
#[tokio::test(flavor = "multi_thread")]
async fn logs_follow_reads_every_service_at_once() {
    let app = |service: &str| {
        format!(
            r#"{{"name":"shop-{service}","kind":"app","protected":false,"domain":"","deploy_id":"d_1","image":"x:1","health":"healthy","since":"2026-12-17T10:00:00Z","group":"shop","service":"{service}"}}"#
        )
    };
    let status = format!(
        "{{\"apps\":[{},{},{}]}}",
        app("api"),
        app("web"),
        app("worker")
    );
    let (web_asked, wait_for_web) = mpsc::channel();
    let wait_for_web = Mutex::new(wait_for_web);
    let handler: Handler = Arc::new(move |_, path| {
        match path {
        "/v1/status" => (200, status.clone()),
        "/v1/apps/shop-api/logs?lines=100&follow=true" => {
            // hands this worker's other tasks on first: the request it waits for may be one
            let both = tokio::task::block_in_place(|| {
                wait_for_web.lock().unwrap().recv_timeout(HANG).is_ok()
            });
            (200, format!("both at once: {both}\n"))
        }
        "/v1/apps/shop-web/logs?lines=100&follow=true" => {
            web_asked.send(()).unwrap();
            (200, "GET / 200\n".into())
        }
        _ => (
            404,
            r#"{"ok":false,"error":{"code":"not_found","message":"shop-worker has no running version"}}"#.into(),
        ),
    }
    });
    let s = Stage::new("followall", handler).await;
    let r = s.piped("", &["logs", "shop", "-f"]);
    let mut lines: Vec<&str> = r.stdout.lines().collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        ["api | both at once: true", "web | GET / 200"],
        "{}",
        r.stderr
    );
    assert!(
        r.stderr.contains("shop-worker has no running version"),
        "{}",
        r.stderr
    );
    assert_eq!(r.code, 1, "{}", r.stderr);
}

// ---- empty results ------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_name_that_is_not_set_says_so_once_and_names_the_target() {
    let body = "{\"ok\":true,\"app\":\"myapp\",\"set\":[],\"removed\":[]}";
    let s = Stage::new("rmnone", fixed(200, body)).await;
    let r = s.piped("", &["env", "rm", "API_KEY", "--target", "production"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.stdout,
        "Nothing removed: myapp has no API_KEY for production. `crabploy env ls` shows what is set, and for which target.\n"
    );
}

/// Commands whose answer has nothing in it: each says so, and keeps its exit code.
#[tokio::test(flavor = "multi_thread")]
async fn an_empty_answer_is_put_into_words() {
    let done = |more: &str| {
        format!(
            "{{\"id\":\"j\",\"kind\":\"x\",\"running\":false,\"progress\":[],\"ok\":true{more}}}"
        )
    };
    let nothing_made = done(",\"backup\":{\"ok\":true,\"made\":[],\"pruned\":0,\"failures\":[]}");
    let no_result = done("");
    let backups = "{\"configured\":true,\"objects\":[]}";
    let envs = "{\"ok\":true,\"app\":\"myapp\",\"envs\":[]}";
    let revoked = "{\"ok\":true,\"revoked\":0}";
    let cases: [(&[&str], &str, i32, &str); 6] = [
        (&["logs", "myapp"], "", 0, "myapp has no log lines yet."),
        (&["env", "pull"], envs, 0, "myapp has no server envs"),
        (&["backup", "ls"], backups, 0, "No backups in the bucket"),
        (
            &["backup", "now"],
            &nothing_made,
            0,
            "Nothing was backed up",
        ),
        (&["backup", "now"], &no_result, 1, "without a result"),
        (
            &["key", "revoke", "--user", "a@example.com", "--yes"],
            revoked,
            0,
            "Nothing revoked",
        ),
    ];
    for (args, body, code, says) in cases {
        let body = body.to_owned();
        let handler: Handler = Arc::new(move |_, path| match path {
            "/v1/status" => (200, "{\"apps\":[]}".into()),
            "/v1/backups/run" => (200, "{\"ok\":true,\"job\":\"j\"}".into()),
            _ => (200, body.clone()),
        });
        let s = Stage::new("nothing", handler).await;
        let r = s.piped("", args);
        let all = format!("{}{}", r.stdout, r.stderr);
        assert!(all.contains(says), "{args:?}: {all:?}");
        assert_eq!(r.code, code, "{args:?}: {all:?}");
    }
}
