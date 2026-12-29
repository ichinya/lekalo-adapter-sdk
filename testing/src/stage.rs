//! Materialize integration test inputs only in the disposable integration host.
use crate::{read, relative};
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Deserialize)]
struct Identity {
    id: String,
}
#[derive(Deserialize)]
struct Lock {
    packages: BTreeMap<String, Pin>,
}
#[derive(Deserialize)]
struct Pin {
    repository: String,
    commit: String,
}

fn scope(value: &str) -> Result<()> {
    relative(value)?;
    let allowed = [
        "scripts/",
        "tests/",
        "examples/",
        "adapters/",
        "crates/lekalo-core/tests/",
        "crates/lekalo-cli/tests/",
        "crates/lekalo-core/examples/",
        "crates/lekalo-cli/examples/",
    ];
    ensure!(
        allowed.iter().any(|prefix| value.starts_with(prefix))
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_./-".contains(&b)),
        "unsupported scope: {value}"
    );
    Ok(())
}

fn checked(root: &Path, rel: &str) -> Result<PathBuf> {
    relative(rel)?;
    let mut path = root.to_owned();
    for part in rel.split('/') {
        path.push(part);
        match path.symlink_metadata() {
            Ok(m) => ensure!(!m.is_symlink(), "unexpected link: {}", path.display()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(path)
}

fn register(host: &Path, targets: &[String]) -> Result<()> {
    for name in ["lekalo-core", "lekalo-cli"] {
        let path = checked(host, &format!("crates/{name}/Cargo.toml"))?;
        let body = fs::read_to_string(&path)?;
        if !body.lines().any(|l| {
            l.split('#')
                .next()
                .unwrap()
                .split_whitespace()
                .collect::<String>()
                == "autotests=false"
        }) {
            continue;
        }
        let mut tests = BTreeMap::new();
        for target in targets {
            let Some(t) = target.strip_prefix(&format!("crates/{name}/tests/")) else {
                continue;
            };
            let Some(id) = t.strip_suffix("/main.rs").or_else(|| t.strip_suffix(".rs")) else {
                continue;
            };
            if id.is_empty()
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            {
                continue;
            }
            ensure!(
                tests.insert(id, t).is_none(),
                "duplicate integration test {id}"
            );
        }
        let mut file = fs::OpenOptions::new().append(true).open(path)?;
        for (id, test) in tests {
            let rel = format!("tests/{test}");
            if !body.contains(&format!("path = \"{rel}\"")) {
                writeln!(file, "\n[[test]]\nname = \"{id}\"\npath = \"{rel}\"")?;
            }
        }
    }
    Ok(())
}

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git").current_dir(dir).args(args).output()?;
    ensure!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8(out.stdout)?)
}

fn install(host: &Path, candidate: &Path, scopes: &[String]) -> Result<()> {
    let owned = candidate.join("host-tests");
    let mut paths = Vec::new();
    for entry in scopes {
        scope(entry)?;
        checked(host, entry)?;
    }
    let tracked = git(candidate, &["ls-files", "-z", "--", "host-tests/"])?;
    for item in tracked.split_terminator('\0') {
        let rel = item
            .strip_prefix("host-tests/")
            .context("unexpected path")?;
        ensure!(
            scopes.iter().any(|s| Path::new(rel).starts_with(s)),
            "unowned test: {rel}"
        );
        ensure!(checked(candidate, item)?.is_file(), "missing file: {item}");
        checked(host, rel)?;
        paths.push(rel.to_owned());
    }
    // Validate the entire candidate before removing any stale fixture.
    for entry in scopes {
        let target = host.join(entry);
        if target.is_dir() {
            fs::remove_dir_all(target)?;
        } else if target.exists() {
            fs::remove_file(target)?;
        }
    }
    for rel in &paths {
        let target = host.join(rel);
        fs::create_dir_all(target.parent().unwrap())?;
        fs::copy(owned.join(rel), target)?;
    }
    register(host, &paths)
}

// Rust integration targets are versioned with the host API they exercise.
// Several packages have a package_adoption test, so select one tree per run.
fn host_targets(host: &Path, package: &str) -> Result<()> {
    ensure!(
        !package.is_empty()
            && package
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
        "invalid package id: {package}"
    );
    let prefix = format!("tests/host/{package}/");
    let tracked = git(host, &["ls-files", "-z", "--", &prefix])?;
    let mut paths = Vec::new();
    for item in tracked.split_terminator('\0') {
        let rel = item
            .strip_prefix(&prefix)
            .context("unexpected host test path")?;
        scope(rel)?;
        ensure!(
            rel.starts_with("crates/") && rel.ends_with(".rs"),
            "unsupported host target: {rel}"
        );
        let source = checked(host, item)?;
        ensure!(source.is_file(), "missing host target: {item}");
        let target = checked(host, rel)?;
        if target.exists() {
            // Older pinned candidates may still supply the same test.
            ensure!(
                fs::read(&source)? == fs::read(&target)?,
                "conflicting host target: {rel}"
            );
        } else {
            fs::create_dir_all(target.parent().unwrap())?;
            fs::copy(source, target)?;
        }
        paths.push(rel.to_owned());
    }
    if !paths.is_empty() {
        register(host, &paths)?;
    }
    Ok(())
}

pub fn run() -> Result<()> {
    let host = env::current_dir()?;
    let candidate = checked(&host, ".ci/candidate")?;
    let output = env::var_os("GITHUB_ENV").context("missing GITHUB_ENV")?;
    let package: Identity = read(candidate.join("lekalo.package.json"))?;
    let lock: Lock = read("external-tools.lock.json")?;
    ensure!(
        lock.packages.contains_key(&package.id),
        "unknown candidate {}",
        package.id
    );
    let list = candidate.join("host-test-paths.json");
    if list.exists() {
        install(&host, &candidate, &read::<Vec<String>>(list)?)?;
    }
    host_targets(&host, &package.id)?;
    let mut overrides = BTreeMap::from([(package.id, candidate.clone())]);
    let extra = candidate.join("host-test-companions.json");
    if extra.exists() {
        for name in read::<Vec<String>>(extra)? {
            let pin = lock.packages.get(&name).context("unknown companion")?;
            ensure!(
                pin.commit.len() == 40 && pin.commit.bytes().all(|b| b.is_ascii_hexdigit()),
                "unpinned companion"
            );
            let dir = checked(&host, &format!(".ci/{name}"))?;
            git(
                &host,
                &[
                    "clone",
                    "--no-checkout",
                    "--config",
                    "core.autocrlf=false",
                    "--",
                    &pin.repository,
                    dir.to_str().context("checkout path")?,
                ],
            )?;
            git(&dir, &["checkout", "--detach", &pin.commit])?;
            overrides.insert(name, dir);
        }
    }
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(output)?;
    writeln!(
        file,
        "LEKALO_EXTERNAL_TOOLS={}",
        serde_json::to_string(&overrides)?
    )?;
    Ok(())
}

pub fn expressions() -> Result<()> {
    let suite = Path::new(env!("CARGO_MANIFEST_DIR")).join("expression-conformance");
    let mut targets = vec![];
    for (name, file) in [("core", "projection"), ("core", "programs"), ("cli", "cli")] {
        let target = format!("crates/lekalo-{name}/tests/renderer_{file}.rs");
        fs::copy(suite.join(format!("{file}.rs")), &target)?;
        targets.push(target);
    }
    register(&env::current_dir()?, &targets)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_owned_trees_can_be_replaced() {
        for s in [
            "tests/fixtures/demo",
            "crates/lekalo-cli/tests/test.rs",
            "scripts/run-test.sh",
        ] {
            scope(s).unwrap();
        }
        for s in [
            "tests",
            "tests/..",
            "tests/./x",
            "scripts//x",
            "scripts/\\..",
            "/tmp/x",
            "crates/lekalo-core/src/main.rs",
            "Cargo.toml",
        ] {
            assert!(scope(s).is_err());
        }
    }
    #[test]
    fn host_selects_only_tracked_targets_for_one_package() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        git(root, &["init", "-q"])?;
        for name in ["lekalo-core", "lekalo-cli"] {
            let path = root.join("crates").join(name);
            fs::create_dir_all(&path)?;
            fs::write(path.join("Cargo.toml"), "autotests = false\n")?;
        }
        let rel = "crates/lekalo-cli/tests/package_adoption.rs";
        for package in ["first", "second"] {
            let source = root.join("tests/host").join(package).join(rel);
            fs::create_dir_all(source.parent().unwrap())?;
            fs::write(source, package)?;
        }
        git(root, &["add", "-f", "tests/host"])?;
        fs::write(
            root.join("tests/host/first/crates/lekalo-cli/tests/local.rs"),
            "",
        )?;
        host_targets(root, "first")?;
        host_targets(root, "first")?;
        assert!(!root.join("crates/lekalo-cli/tests/local.rs").exists());
        let manifest = fs::read_to_string(root.join("crates/lekalo-cli/Cargo.toml"))?;
        assert_eq!(manifest.matches("[[test]]").count(), 1);
        assert!(host_targets(root, "second").is_err());
        assert!(host_targets(root, "../other").is_err());
        assert_eq!(fs::read_to_string(root.join(rel))?, "first");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn refuse_parent_links() {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(".", dir.path().join("tests")).unwrap();
        assert!(checked(dir.path(), "tests/fixtures/demo").is_err());
    }
}
