//! Exercise the public commands in a disposable checkout. Only source-policy
//! needs Git on PATH. The byte checks also run without existing outputs.
use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn run(root: &Path, args: &[&str], accepted: bool) -> Value {
    // Some compiler wrappers drop environment keys containing a hyphen.
    let binary = option_env!("CARGO_BIN_EXE_lekalo-sdk")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::env::current_exe()
                .unwrap()
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join(format!("lekalo-sdk{}", std::env::consts::EXE_SUFFIX))
        });
    let mut cmd = Command::new(binary);
    if args != ["source-policy"] {
        cmd.env("PATH", root);
    }
    let out = cmd.current_dir(root).args(args).output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(if accepted { 0 } else { 1 }),
        "{args:?}: {out:?}"
    );
    let payload: Value =
        serde_json::from_slice(if accepted { &out.stdout } else { &out.stderr }).unwrap();
    assert_eq!(payload["ok"], accepted);
    payload
}

#[test]
fn source_policy_checks_tracked_paths_and_node_launchers() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let git = |args: &[&str]| {
        assert!(Command::new("git")
            .current_dir(root)
            .args(args)
            .status()
            .unwrap()
            .success());
    };
    let add = |name: &str, content: &[u8]| {
        let file = root.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, content).unwrap();
        git(&["add", "--force", "--", name]);
    };
    git(&["init", "--quiet"]);
    run(root, &["source-policy"], false);
    for path in [
        "sdk/typescript/src/index.d.ts",
        "sdk/typescript/package.json",
        "sdk/templates/typescript/scan/adapter.mjs",
        "sdk/runtime-v1/node/test.mjs",
        "runtime/tree-sitter/index.cjs",
        "tests/tree-sitter-runtime.test.cjs",
    ] {
        add(path, b"#!/usr/bin/env node");
    }
    add("scripts/src/main.rs", b"#![allow(dead_code)]");
    add("tests/fixtures/raw.json", &[0xff]);
    fs::write(root.join("local.js"), "").unwrap();
    assert_eq!(run(root, &["source-policy"], true)["files"], 8);

    let forbidden = [
        "scripts/release.MJS",
        "sdk/typescript-extra/helper.js",
        "sdk/rust/package.json",
        "sdk/typescript/node_modules/module/data.json",
        "tests/fixtures/a file.cts",
        "tests/tree-sitter-runtime.test.cjs.bak.cjs",
    ];
    for path in forbidden {
        add(path, b"");
    }
    add(
        "tools/runner",
        b"\xef\xbb\xbf#!/usr/bin/env -S node --test\n",
    );
    let error = run(root, &["source-policy"], false);
    assert_eq!(error["reason"], "source-policy");
    for path in forbidden.into_iter().chain(["tools/runner"]) {
        assert!(error["detail"].as_str().unwrap().contains(path), "{error}");
    }
}

fn copy(root: &Path, path: &str) {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join(path);
    let target = root.join(path);
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::copy(source, target).unwrap();
}

#[test]
fn protocol_hashes_raw_bytes_and_rejects_missing_inputs() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    copy(dir, "protocol-inputs.lock.json");
    let lock: Value =
        serde_json::from_slice(&fs::read(dir.join("protocol-inputs.lock.json")).unwrap()).unwrap();
    let files = lock["files"].as_object().unwrap();
    for path in files.keys() {
        copy(dir, path);
    }
    assert_eq!(run(dir, &["protocol-inputs"], true)["files"], files.len());
    let path = dir.join(files.keys().next().unwrap());
    fs::write(&path, [0xff, 0x0a]).unwrap();
    assert_eq!(
        run(dir, &["protocol-inputs"], false)["reason"],
        "protocol-input"
    );
    fs::remove_file(path).unwrap();
    run(dir, &["protocol-inputs"], false);
}

#[test]
fn generation_requires_an_explicit_action_and_write_target() {
    let tmp = tempfile::tempdir().unwrap();
    for args in [
        vec!["generate"],
        vec!["generate", "--check", "--write"],
        vec!["generate", "--write"],
        vec!["generate", "--check", "--language", "go"],
        vec!["generate", "--write", "--language", "../other"],
        vec!["packages"],
        vec!["vectors", "--language", "missing"],
    ] {
        assert_eq!(run(tmp.path(), &args, false)["reason"], "usage");
    }
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
}

#[test]
fn bootstrap_all_outputs_and_detect_drift_without_repairing_it() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let scripts = Path::new(env!("CARGO_MANIFEST_DIR"));
    for entry in fs::read_dir(scripts.join("fixtures")).unwrap() {
        copy(
            dir,
            &format!(
                "scripts/fixtures/{}",
                entry.unwrap().file_name().to_str().unwrap()
            ),
        );
    }
    for path in [
        "scripts/src/generate.rs",
        "contracts/adapter-sdk-compatibility.schema.v0.8.0.json",
        "contracts/adapter-sdk-generation.schema.v0.8.1.json",
        "contracts/external-runtime.schema.v1.json",
    ] {
        copy(dir, path);
    }
    // A cold build may read reviewed inputs, never the existing generated modules.
    let mut records = vec![];
    for lang in ["go", "php", "rust", "typescript"] {
        let record: Value = serde_json::from_slice(
            &fs::read(
                scripts
                    .parent()
                    .unwrap()
                    .join(format!("sdk/{lang}/generation.json")),
            )
            .unwrap(),
        )
        .unwrap();
        for row in record["inputs"].as_array().unwrap() {
            let path = row["path"].as_str().unwrap();
            if !path.contains("/generated/") {
                copy(dir, path);
            }
        }
        records.push((lang, record));
    }
    run(dir, &["fixtures", "--write"], true);
    run(dir, &["generate", "--write", "--language", "all"], true);
    run(dir, &["contracts"], true);
    for (lang, record) in records {
        let bytes = fs::read(dir.join(format!("sdk/{lang}/generation.json"))).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), record);
    }
    let file = dir.join("sdk/go/generated/protocol.go");
    fs::write(&file, b"drift").unwrap();
    assert_eq!(run(dir, &["generate", "--check"], false)["reason"], "drift");
    assert_eq!(fs::read(&file).unwrap(), b"drift");
    assert_eq!(
        run(dir, &["generate", "--write", "--language", "go"], true)["written"],
        serde_json::json!(["sdk/go/generated/protocol.go"])
    );
    fs::write(dir.join("sdk/go/generated/stale.go"), b"extra").unwrap();
    assert_eq!(run(dir, &["generate", "--check"], false)["reason"], "drift");
    let malformed = dir.join("tests/fixtures/adapter-sdk/invalid/request-invalid-utf8.json");
    assert!(fs::read(&malformed).unwrap().contains(&0xff));
    fs::write(&malformed, b"").unwrap();
    assert_eq!(run(dir, &["fixtures", "--check"], false)["reason"], "drift");
    assert!(fs::read(malformed).unwrap().is_empty());
}
