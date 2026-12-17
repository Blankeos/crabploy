//! Tests for variable expansion in values and in shipped files, routes in the one-service form,
//! and empty-string arguments.

use super::appfile::{expand_shipped, interpolate, AppFile};
use std::path::Path;

fn run(input: &str, vars: &[(&str, &str)]) -> (Result<String, String>, Vec<String>) {
    let lk = |n: &str| {
        vars.iter()
            .find(|(k, _)| *k == n)
            .map(|(_, v)| (*v).to_string())
    };
    let mut missing = Vec::new();
    let r = interpolate(input, &lk, &mut missing);
    (r, missing)
}

#[test]
fn defaults_without_a_colon_nest_and_only_apply_when_unset() {
    // `-` applies only when unset; `:-` also when empty
    assert_eq!(run("${GID-1000}", &[]).0.unwrap(), "1000");
    assert_eq!(run("${GID-1000}", &[("GID", "")]).0.unwrap(), "");
    assert_eq!(run("${GID:-1000}", &[("GID", "")]).0.unwrap(), "1000");
    assert_eq!(run("${GID-1000}", &[("GID", "7")]).0.unwrap(), "7");
    // a default can hold another variable, with its own default
    let (r, m) = run("${A-${B:-x}}", &[]);
    assert_eq!((r.unwrap().as_str(), m.is_empty()), ("x", true));
    assert_eq!(run("${A-${B:-x}}", &[("B", "y")]).0.unwrap(), "y");
    // a variable inside an unused default is not reported as missing
    let (r, m) = run("${A:-${B}}", &[("A", "1")]);
    assert_eq!((r.unwrap().as_str(), m.is_empty()), ("1", true));
    // a missing variable inside a used default is
    let (_, m) = run("${A:-${B}}", &[]);
    assert_eq!(m, vec!["B".to_string()]);
    // text around it, and the literal escape, still work
    assert_eq!(
        run("x-${A:-1}-$${A}-y", &[]).0.unwrap(),
        "x-1-${A}-y".to_string()
    );
}

#[test]
fn other_shell_forms_are_still_refused_with_the_name_in_the_message() {
    let e = run("mysql://${username:8}", &[]).0.unwrap_err();
    assert!(
        e.contains("invalid variable name") && e.contains("username:8"),
        "{e}"
    );
    assert!(run("${1A}", &[]).0.is_err());
    assert!(run("${A", &[]).0.is_err());
}

#[test]
fn shipped_files_expand_only_declared_names() {
    let lk = |n: &str| match n {
        "DOMAIN" => Some("ntfy.example.com".to_string()),
        "HOME" => Some("/home/me".to_string()),
        _ => None,
    };
    let declared = vec!["DOMAIN".to_string(), "SECRET".to_string()];
    let mut missing = Vec::new();
    let out = expand_shipped(
        b"base-url: https://${DOMAIN}\nhome: ${HOME}\nsh: ${X:-y} $${DOMAIN}\n".to_vec(),
        &declared,
        &lk,
        &mut missing,
    );
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "base-url: https://ntfy.example.com\nhome: ${HOME}\nsh: ${X:-y} ${DOMAIN}\n"
    );
    assert!(missing.is_empty());
    // a declared name without a value is reported
    let out = expand_shipped(b"k: ${SECRET}".to_vec(), &declared, &lk, &mut missing);
    assert_eq!(out, b"k: ".to_vec());
    assert_eq!(missing, vec!["SECRET".to_string()]);
    // binary content is left alone
    let bin = vec![0xff, 0xfe, b'$', b'{', b'D', b'}'];
    assert_eq!(
        expand_shipped(bin.clone(), &declared, &lk, &mut missing),
        bin
    );
}

#[test]
fn a_shipped_file_gets_the_declared_variables_from_vars_toml() {
    let d = std::env::temp_dir().join(format!(
        "crabploy-expand-{}-{}",
        std::process::id(),
        crabploy_types::b64::encode(
            &std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
                .to_le_bytes()
        )
        .replace(['/', '+', '='], "x")
    ));
    std::fs::create_dir_all(d.join("files")).unwrap();
    std::fs::write(d.join("files/server.yml"), "base-url: https://${DOMAIN}\n").unwrap();
    std::fs::write(d.join("vars.toml"), "[inputs.DOMAIN]\nrequired = true\n").unwrap();
    let file: AppFile = toml::from_str(
        "name = \"ntfy\"\nimage = \"binwiederhier/ntfy\"\ndomain = \"${DOMAIN}\"\n\
         volumes = [\"./files/server.yml:/etc/ntfy/server.yml\"]\n\
         [[routes]]\nhost = \"alt.example.com\"\npath = \"/x\"\n",
    )
    .unwrap();
    let lk = |n: &str| (n == "DOMAIN").then(|| "n.example.com".to_string());
    let plan = file.plan(&d, &lk).unwrap();
    let svc = &plan.services[0];
    assert_eq!(
        crabploy_types::b64::decode(&svc.spec.files[0].content).unwrap(),
        b"base-url: https://n.example.com\n"
    );
    // the one-service form takes routes too
    assert_eq!(svc.spec.claims().len(), 2);
}

#[test]
fn empty_string_arguments_are_allowed_in_command() {
    let file: AppFile = toml::from_str(
        "name = \"r\"\nimage = \"redis\"\ncommand = [\"redis-server\", \"--save\", \"\", \"--appendonly\", \"no\"]\n",
    )
    .unwrap();
    let plan = file.plan(Path::new("."), &|_| None).unwrap();
    assert_eq!(plan.services[0].spec.command.as_ref().unwrap()[2], "");
}

#[test]
fn variables_in_volume_strings_are_expanded_before_they_are_read() {
    let file: AppFile = toml::from_str(
        "name = \"t\"\nimage = \"twenty\"\n\
         volumes = [\"server-data:/app/${STORAGE_PATH:-.local-storage}\", \"${VOL:-pgdata}:/var/lib/postgresql/data\"]\n",
    )
    .unwrap();
    let plan = file.plan(Path::new("."), &|_| None).unwrap();
    assert_eq!(
        plan.services[0].spec.volumes,
        vec![
            "server-data:/app/.local-storage".to_string(),
            "pgdata:/var/lib/postgresql/data".to_string()
        ]
    );
}
