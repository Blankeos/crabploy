//! `crabploy init`: write a first `crabploy.toml` for the app in this folder. It asks nothing and
//! needs no server: what it cannot see in the folder has a flag, and everything it wrote is said.

use std::path::Path;

use crabploy_types::{exit, validate_app_name, validate_domain, AUTO_DOMAIN};

use crate::cli::InitArgs;
use crate::output::Out;

const FILE: &str = "crabploy.toml";

/// A folder name as an app name: `My App_2` is `my-app-2`. Empty when nothing usable is left.
fn name_from(folder: &str) -> String {
    let mut name = String::new();
    for c in folder.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            name.push(c);
        } else if !name.is_empty() && !name.ends_with('-') {
            name.push('-');
        }
    }
    name.truncate(40);
    name.trim_end_matches('-').to_owned()
}

/// The port the image's last stage says it listens on. Nothing when it names none, or a
/// variable: a wrong guess is worse than the default, which is said out loud.
fn exposed_port(dockerfile: &str) -> Option<u16> {
    let mut port = None;
    for line in dockerfile.lines() {
        let mut words = line.split_whitespace();
        match words.next().map(str::to_ascii_uppercase).as_deref() {
            Some("FROM") => port = None,
            Some("EXPOSE") if port.is_none() => {
                port = words
                    .filter_map(|w| w.strip_suffix("/tcp").unwrap_or(w).parse().ok())
                    .find(|p| *p != 0);
            }
            _ => {}
        }
    }
    port
}

fn file_text(name: &str, source: (&str, &str), domain: &str, port: u16) -> String {
    let (key, value) = source;
    // a TOML string: the values are checked, or typed by the person who runs this
    let quoted = |s: &str| toml::Value::from(s).to_string();
    let domain_note = if domain == AUTO_DOMAIN {
        "  # a generated address; or your own, like \"myapp.example.com\""
    } else {
        ""
    };
    format!(
        "name   = {}\n{key:<6} = {}\ndomain = {}{domain_note}\nport   = {port}\nhealth = \"tcp\"  # or a path that answers 2xx when the app is ready, like \"/up\"\n",
        quoted(name),
        quoted(value),
        quoted(domain),
    )
}

pub fn run(out: &Out, a: &InitArgs) -> i32 {
    let path = Path::new(FILE);
    let usage = |m: String, hint: &str| out.fail("usage", m, Some(hint));
    if path.exists() {
        return usage(
            format!("{FILE} is already here; nothing was changed"),
            "Check it with `crabploy config check`, ship it with `crabploy deploy`.",
        );
    }
    let name = match &a.name {
        Some(n) => n.clone(),
        None => std::env::current_dir()
            .ok()
            .and_then(|d| d.file_name().map(|n| name_from(&n.to_string_lossy())))
            .unwrap_or_default(),
    };
    if let Err(m) = validate_app_name(&name) {
        return usage(m, "Name the app: `crabploy init --name myapp`.");
    }
    let domain = a.domain.as_deref().unwrap_or(AUTO_DOMAIN);
    if let Err(m) = validate_domain(domain) {
        return usage(m, "Give only the host, like `--domain myapp.example.com`.");
    }
    let dockerfile = std::fs::read_to_string("Dockerfile").ok();
    let (source, seen_port) = match (&a.image, &dockerfile) {
        (Some(image), _) => (("image", image.as_str()), None),
        (None, Some(text)) => (("build", "."), exposed_port(text)),
        (None, None) => {
            return usage(
                "there is no Dockerfile here, so there is nothing to build".into(),
                "Add a Dockerfile, or name an image: `crabploy init --image ghcr.io/you/myapp`. For a ready-made app: `crabploy template ls`.",
            )
        }
    };
    let port = a
        .port
        .or(seen_port)
        .unwrap_or_else(crabploy_types::default_port);
    let text = file_text(&name, source, domain, port);
    // `create_new`: a file that appeared in the meantime is not replaced either
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes()));
    if let Err(e) = written {
        return out.fail("unexpected", format!("cannot write {FILE}: {e}"), None);
    }
    if out.json {
        out.json_value(&serde_json::json!({
            "ok": true,
            "file": FILE,
            "name": name,
            source.0: source.1,
            "domain": domain,
            "port": port,
        }));
        return exit::OK;
    }
    println!("Wrote {FILE}:\n\n{text}");
    if a.port.is_none() {
        println!(
            "{}",
            match seen_port {
                Some(p) => format!("Port {p} is from the Dockerfile's EXPOSE."),
                None =>
                    format!("Port {port} is a guess: change it if your app listens on another."),
            }
        );
    }
    println!("Next: crabploy deploy");
    exit::OK
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_name_becomes_a_valid_app_name() {
        for (folder, name) in [
            ("myapp", "myapp"),
            ("My App_2", "my-app-2"),
            ("--shop.example.com--", "shop-example-com"),
            ("…", ""),
        ] {
            assert_eq!(name_from(folder), name);
        }
        let long = name_from(&format!("{}-tail", "a".repeat(39)));
        assert!(validate_app_name(&long).is_ok(), "{long}");
    }

    #[test]
    fn the_port_is_the_one_the_last_stage_exposes() {
        for (dockerfile, port) in [
            ("FROM a\nEXPOSE 8080\n", Some(8080)),
            (
                "FROM a AS build\nEXPOSE 9000\nFROM b\nexpose 53/udp 80/tcp\n",
                Some(80),
            ),
            ("FROM a AS build\nEXPOSE 9000\nFROM b\n", None),
            ("FROM a\nEXPOSE $PORT\n", None),
        ] {
            assert_eq!(exposed_port(dockerfile), port, "{dockerfile}");
        }
    }
}
