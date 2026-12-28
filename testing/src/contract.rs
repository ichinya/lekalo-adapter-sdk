use crate::{read, relative};
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use wait_timeout::ChildExt;

#[derive(Deserialize)]
#[serde(untagged)]
enum Fixture {
    Discovery {
        discovery: BTreeMap<String, String>,
    },
    Component {
        runtime: Option<String>,
        rules: Option<Value>,
        path: String,
        valid: String,
        invalid: String,
        #[serde(default)]
        cases: Vec<Case>,
        #[serde(default)]
        incompatible: Vec<String>,
    },
}

#[derive(Deserialize)]
struct Case {
    source: String,
    #[serde(flatten)]
    outcome: Outcome,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Reject(String),
    Export {
        rule: String,
        expect: BTreeMap<String, Value>,
    },
}

struct Host {
    binary: PathBuf,
    cache: PathBuf,
}

impl Host {
    fn invoke(&self, dir: &Path, args: &[&str], code: i32) -> Result<Value> {
        // File-backed output avoids blocking a child on a full pipe while waiting.
        let out = tempfile::NamedTempFile::new()?;
        let err = tempfile::NamedTempFile::new()?;
        let mut child = Command::new(&self.binary)
            .current_dir(dir)
            .arg("--json")
            .args(args)
            .env("LEKALO_PACKAGE_HOME", &self.cache)
            .env_remove("LEKALO_PROJECT")
            .env_remove("LEKALO_SERVICES")
            .env_remove("LEKALO_RUNTIME_LOCK")
            .stdout(out.reopen()?)
            .stderr(err.reopen()?)
            .spawn()?;
        let Some(status) = child.wait_timeout(Duration::from_secs(180))? else {
            let _ = child.kill();
            child.wait()?;
            anyhow::bail!("timed out: {args:?}");
        };
        ensure!(
            status.code() == Some(code),
            "{args:?} returned {status}, expected {code}\n{}{}",
            fs::read_to_string(out.path())?,
            fs::read_to_string(err.path())?
        );
        read(if code == 0 { out.path() } else { err.path() })
    }

    fn lock(&self, dir: &Path) -> Result<Value> {
        self.invoke(dir, &["runtime", "lock"], 0)?;
        let file = dir.join("lekalo.runtime.lock");
        let pins = fs::read(&file)?;
        self.invoke(dir, &["runtime", "lock", "--offline"], 0)?;
        ensure!(fs::read(file)? == pins, "offline lock changed pins");
        Ok(serde_json::from_slice(&pins)?)
    }

    fn rejects(&self, dir: &Path, id: &str) -> Result<()> {
        let result = self.invoke(dir, &["runtime", "check"], 1)?;
        let diags = result["diagnostics"]
            .as_array()
            .context("missing diagnostics")?;
        ensure!(
            !diags.is_empty()
                && diags
                    .iter()
                    .all(|d| d["id"] == id && d["data"]["component"] == "app"),
            "expected {id} for app: {result}"
        );
        Ok(())
    }
}

fn write(dir: &Path, file: &str, data: Value) -> Result<()> {
    fs::write(dir.join(file), serde_json::to_vec(&data)?)?;
    Ok(())
}

pub fn run() -> Result<()> {
    let package: Value = read("lekalo.package.json")?;
    let id = package["id"].as_str().context("missing id")?;
    let local = format!("path:{}", env::current_dir()?.display());
    let scratch = tempfile::tempdir()?;
    let host = Host {
        binary: std::path::absolute(env::var_os("LEKALO_BIN").context("set LEKALO_BIN")?)?,
        cache: scratch.path().join("cache"),
    };
    let dir = &scratch.path().join("project");
    fs::create_dir(dir)?;
    let fixture: Fixture = read("test/portable-contract.json")?;
    match fixture {
        Fixture::Discovery { discovery } => {
            ensure!(!discovery.is_empty(), "no discovery markers");
            let language = id
                .strip_prefix("lekalo-")
                .context("missing package prefix")?;
            for (marker, basis) in discovery {
                relative(&marker)?;
                let root = dir.join(&marker);
                let nested = root.join("subdirectory");
                fs::create_dir_all(&nested)?;
                fs::write(root.join(&marker), "")?;
                let detect = || host.invoke(&nested, &["init", "--adopt", "--dry-run"], 0);
                ensure!(
                    detect()?["detection"]["basis"] == "invocation-directory",
                    "unexpected implicit discovery"
                );
                write(
                    &root,
                    "lekalo.yaml",
                    json!({"schema":"lekalo/runtime-config/v1","components":{},
                    "services":{format!("discovery/{language}"):local}}),
                )?;
                host.lock(&root)?;
                let found = &detect()?["detection"];
                ensure!(
                    found["basis"] == basis
                        && found["candidates"] == json!([".."])
                        && found["manifests"]
                            .as_array()
                            .context("no manifests")?
                            .iter()
                            .any(|m| m["path"] == marker && m["detail"] == language),
                    "unexpected detection for {marker}: {found}"
                );
            }
        }
        Fixture::Component {
            runtime,
            rules,
            path,
            valid,
            invalid,
            cases,
            incompatible,
        } => {
            relative(&path)?;
            let (runtime, policy) = match package["kind"].as_str() {
                Some("rules") => (runtime.context("missing runtime")?, local),
                Some("runtime") => {
                    let policy = match rules.context("missing rules")? {
                        Value::String(s) => s,
                        rules @ Value::Object(_) => {
                            fs::create_dir(dir.join("policy"))?;
                            write(
                                dir,
                                "policy/lekalo.package.json",
                                json!({"schema":"lekalo/package/v1",
                                "id":"fixture-rules","version":"1.0.0","kind":"rules","rules":"rules.json","files":["rules.json"]}),
                            )?;
                            write(dir, "policy/rules.json", rules)?;
                            "path:policy".into()
                        }
                        _ => anyhow::bail!("invalid rules"),
                    };
                    (local, policy)
                }
                _ => anyhow::bail!("unexpected package kind"),
            };
            let select = |runtime: &str| {
                write(
                    dir,
                    "lekalo.yaml",
                    json!({"schema":"lekalo/runtime-config/v1",
                "components":{"app":{"path":"app","runtime":runtime,"rules":[policy]}}}),
                )
            };
            let source = dir.join("app").join(path);
            fs::create_dir_all(source.parent().unwrap())?;
            fs::write(&source, &valid)?;
            select(&runtime)?;
            let pins = host.lock(dir)?;
            host.invoke(dir, &["runtime", "check"], 0)?;
            if let Some(libraries) = package["libraries"].as_object() {
                for name in libraries.keys() {
                    ensure!(
                        pins["components"]["app"]["runtime"]["package"]["dependencies"][name]
                            ["manifest"]["kind"]
                            == "library",
                        "missing {name}"
                    );
                }
            }
            fs::write(&source, invalid)?;
            host.rejects(dir, "runtime.rule-failed")?;
            for case in cases {
                fs::write(&source, case.source)?;
                match case.outcome {
                    Outcome::Reject(id) => host.rejects(dir, &id)?,
                    Outcome::Export { rule, expect } => {
                        host.invoke(dir, &["runtime", "check"], 0)?;
                        let result = host.invoke(
                            dir,
                            &[
                                "runtime",
                                "export",
                                "--component",
                                "app",
                                "--package",
                                id,
                                "--rule",
                                &rule,
                            ],
                            0,
                        )?;
                        let fact = &result["contract"]["fact"];
                        ensure!(!expect.is_empty(), "no assertions");
                        for (ptr, value) in expect {
                            ensure!(
                                fact.pointer(&ptr) == Some(&value),
                                "expected {ptr} = {value} in {fact}"
                            );
                        }
                    }
                }
            }
            fs::write(source, valid)?;
            for old in incompatible {
                select(&old)?;
                let error = host.invoke(dir, &["runtime", "lock"], 5)?;
                let diag = &error["diagnostics"][0];
                ensure!(
                    diag["id"] == "runtime.incompatible"
                        && diag["data"]["detail"] == "rules-runtime-incompatible",
                    "{old}: {error}"
                );
                ensure!(
                    read::<Value>(dir.join("lekalo.runtime.lock"))? == pins,
                    "failed lock changed pins"
                );
            }
        }
    }
    println!("{id}: contract passed");
    Ok(())
}
