//! End-to-end checks of the isolated helper with the real binary: values are
//! resolved only in the child, reach the command or server, and are masked on the way
//! back.
#![cfg(unix)]

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const RTUI: &str = env!("CARGO_BIN_EXE_rtui");

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rtui-it-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// `op` stand-in: exports the `--env-file` references with a recognizable value.
fn fake_op(dir: &Path) {
    let op = dir.join("op");
    fs::write(
        &op,
        r#"#!/bin/sh
while [ "$1" != "--" ]; do
  [ "$1" = "--env-file" ] && file="$2"
  shift
done
shift
while IFS='=' read -r name value; do
  export "$name=resolved:$(echo "$value" | tr -d '"')"
done < "$file"
exec "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(&op, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn rtui_env_exports_mapped_values_to_the_command() {
    let dir = temp_dir("env");
    let config_home = dir.join("config");
    fs::create_dir_all(config_home.join("rtui")).unwrap();
    fake_op(&dir);
    let collection = dir.join("MyApi");
    fs::create_dir_all(&collection).unwrap();
    fs::write(dir.join("local.env"), "CLIENT_ID=client-123\nOTHER=x\n").unwrap();
    fs::write(
        config_home.join("rtui/config.yaml"),
        format!(
            "sources:\n  local: {{env_file: {}}}\ncollections:\n  {}:\n    environments:\n      Production:\n        include: [local]\n        vars:\n          secret: op://Prod/item/field\n          clientId: env://local/CLIENT_ID\n          realm: {{value: example}}\n",
            dir.join("local.env").display(),
            collection.display()
        ),
    )
    .unwrap();

    let output = Command::new(RTUI)
        .args(["env"])
        .arg(&collection)
        .args(["Production", "--", "sh", "-c"])
        .arg(r#"printf '%s|%s|%s|%s' "$RTUI_secret" "$RTUI_clientId" "$RTUI_realm" "$RTUI_OTHER""#)
        .env("XDG_CONFIG_HOME", &config_home)
        .env("PATH", format!("{}:/usr/bin:/bin", dir.display()))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "resolved:op://Prod/item/field|client-123|example|x"
    );
}

#[test]
fn the_helper_sends_with_values_and_masks_them_in_the_response() {
    let dir = temp_dir("run");
    fs::write(dir.join("secrets.env"), "TOKEN=s3cr3t-token\n").unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = Vec::new();
        let mut buffer = [0; 4096];
        while !request.windows(4).any(|window| window == b"\r\n\r\n") {
            let read = stream.read(&mut buffer).unwrap();
            request.extend_from_slice(&buffer[..read]);
        }
        let request = String::from_utf8_lossy(&request).to_string();
        let body = r#"{"echo":"s3cr3t-token"}"#;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        request
    });

    let plan = serde_json::json!({
        "vars": [{"name": "token", "from": {"File": {"path": dir.join("secrets.env"), "key": "TOKEN"}}}],
        "action": {"Native": {
            "method": "Get",
            "url": format!("http://127.0.0.1:{port}/x"),
            "query": [],
            "headers": [["Authorization", "Bearer {{token}}"]],
            "body": null
        }}
    });
    let plan_path = dir.join("plan.json");
    fs::write(&plan_path, plan.to_string()).unwrap();

    let output = Command::new(RTUI)
        .arg("__run")
        .arg(&plan_path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let received = server.join().unwrap();
    assert!(received.contains("Bearer s3cr3t-token"), "{received}");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let response: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(response["status"], 200);
    assert!(!stdout.contains("s3cr3t-token"), "{stdout}");
    assert!(response["body"].as_str().unwrap().contains("********"));
}
