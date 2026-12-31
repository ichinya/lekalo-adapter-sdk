//! Repository-local SDK maintenance commands. Run from the checkout root.
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value as V};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    path::{Component, Path},
};

mod conformance;
mod contracts;
mod fixtures;
mod generate;
mod packages;
mod process;
mod source_policy;
mod vectors;

const LANGS: [&str; 4] = ["rust", "typescript", "go", "php"];
const CORPUS: &str = "tests/fixtures/adapter-sdk";

fn sha(data: impl AsRef<[u8]>) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(data)))
}
fn digest(path: &str) -> Result<String> {
    Ok(sha(fs::read(path).with_context(|| path.to_string())?))
}
fn read(path: &str) -> Result<String> {
    fs::read_to_string(path).with_context(|| path.to_string())
}
fn document(path: &str) -> Result<V> {
    serde_json::from_str(&read(path)?).with_context(|| path.to_string())
}
fn string(v: &V) -> Result<&str> {
    v.as_str().context("expected string")
}
fn list(v: &V) -> Result<&[V]> {
    v.as_array().map(Vec::as_slice).context("expected array")
}
fn canonical(value: &V) -> String {
    let mut v = value.clone();
    v.sort_all_objects();
    v.to_string()
}
fn local(path: &str) -> Result<&str> {
    ensure!(
        !path.is_empty()
            && Path::new(path)
                .components()
                .all(|c| matches!(c, Component::Normal(_))),
        "invalid relative path {path}"
    );
    Ok(path)
}
// A generator must never follow an output link out of its checkout.
fn write_output(path: &Path, bytes: &[u8]) -> Result<()> {
    for entry in path.ancestors() {
        ensure!(!entry.is_symlink(), "linked output: {}", entry.display());
    }
    fs::create_dir_all(path.parent().context("missing output directory")?)?;
    fs::write(path, bytes).with_context(|| path.display().to_string())
}

fn names(folder: &str) -> Result<Vec<String>> {
    let mut files = fs::read_dir(folder)
        .with_context(|| folder.to_string())?
        .map(|e| {
            e?.file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("file name not UTF-8"))
        })
        .collect::<Result<Vec<_>>>()?;
    files.sort();
    Ok(files)
}
fn protocol() -> Result<V> {
    let lock = document("protocol-inputs.lock.json")?;
    let files = lock["files"]
        .as_object()
        .context("missing protocol files")?;
    ensure!(!files.is_empty(), "empty protocol lock");
    for (path, pin) in files {
        ensure!(
            digest(local(path)?)? == *pin,
            "protocol-input: Protocol input changed without a reviewed pin: {path}"
        );
    }
    Ok(json!({"files":files.len()}))
}
const USAGE: &str = "lekalo-sdk <command>
  source-policy
  protocol-inputs
  fixtures [--check | --write]
  generate --check | --write --language all|rust|typescript|go|php
  contracts
  packages --verify [--language all|rust|typescript|go|php]
  vectors [--language all|rust|typescript|go|php]
  conformance [--language all|typescript|rust] [--profile strict] [--repeats N] [--timeout-ms N]";

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let command = args.first().map_or("", String::as_str);
    let args = args.iter().skip(1).map(String::as_str).collect::<Vec<_>>();
    let (gate, result) = match command {
        "source-policy" if args.is_empty() => ("source-policy", source_policy::check()),
        "protocol-inputs" if args.is_empty() => ("protocol-inputs", protocol()),
        "generate" => ("adapter-sdk-generate", generate::run(&args)),
        "vectors" => ("adapter-sdk-vectors", vectors::run(&args)),
        "packages" => ("adapter-sdk-packages", packages::run(&args)),
        "conformance" => ("adapter-sdk-conformance", conformance::run(&args)),
        "fixtures" => ("adapter-sdk-fixtures", fixtures::run(&args)),
        "contracts" if args.is_empty() => ("adapter-sdk-contracts", contracts::run()),
        "--help" | "-h" => {
            println!("{USAGE}");
            return;
        }
        _ => ("sdk", Err(anyhow::anyhow!("usage: {USAGE}"))),
    };
    match result {
        Ok(mut fields) => {
            fields["ok"] = json!(true);
            fields["gate"] = json!(gate);
            println!("{fields}");
        }
        Err(e) => {
            let report = format!("{e:#}");
            let (reason, detail) = report.split_once(": ").unwrap_or(("error", &report));
            eprintln!(
                "{}",
                json!({"ok":false,"gate":gate,"reason":reason,"detail":detail})
            );
            std::process::exit(1);
        }
    }
}
