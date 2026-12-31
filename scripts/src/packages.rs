//! Verify release candidates through isolated downstream consumers.
use super::*;
use crate::process::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use std::process::Command;

fn integrity(bytes: &[u8], pin: &str) -> bool {
    let Some((alg, encoded)) = pin.split_once('-') else {
        return false;
    };
    let actual = match alg {
        "sha512" => STANDARD.encode(sha2::Sha512::digest(bytes)),
        "sha384" => STANDARD.encode(sha2::Sha384::digest(bytes)),
        "sha256" => STANDARD.encode(Sha256::digest(bytes)),
        "sha1" => STANDARD.encode(sha1::Sha1::digest(bytes)),
        _ => return false,
    };
    actual == encoded
}

fn typescript(pkg: &V, tmp: &Path) -> Result<()> {
    let root = Path::new("sdk/typescript");
    let manifest = document("sdk/typescript/package.json")?;
    ensure!(
        manifest["name"] == pkg["name"] && manifest["version"] == pkg["version"],
        "manifest: typescript"
    );
    ensure!(
        manifest
            .get("scripts")
            .is_none_or(|v| v.as_object().is_some_and(|o| o.is_empty())),
        "lifecycle-hooks: typescript"
    );
    for key in ["dependencies", "peerDependencies"] {
        ensure!(
            manifest.get(key).is_none(),
            "runtime-dependencies: typescript {key}"
        );
    }
    for file in list(&manifest["files"])? {
        ensure!(
            root.join(local(string(file)?)?).exists(),
            "files-entry-missing: {file}"
        );
    }
    let npm = if cfg!(windows) { "npm.cmd" } else { "npm" };
    let pack = || -> Result<_> {
        let result = checked(
            Command::new(npm)
                .args(["pack", "--json", "--ignore-scripts", "--pack-destination"])
                .arg(tmp)
                .current_dir(root),
        )?;
        let info = &serde_json::from_str::<V>(&result)?[0];
        ensure!(
            info["name"] == pkg["name"] && info["version"] == pkg["version"],
            "pack-identity: {info}"
        );
        let tar = tmp.join(local(string(&info["filename"])?)?);
        let bytes = fs::read(&tar)?;
        ensure!(
            integrity(&bytes, string(&info["integrity"])?),
            "pack-integrity: {}",
            info["filename"]
        );
        Ok((tar, bytes))
    };
    let (tar, mut bytes) = pack()?;
    let retained = sha(&bytes);
    ensure!(sha(pack()?.1) == retained, "pack-determinism: typescript");
    let consumer = tmp.join("consumer");
    fs::create_dir_all(consumer.join("node_modules/@lekalo"))?;
    checked(
        Command::new(npm)
            .arg("install")
            .arg(&tar)
            .args(["--ignore-scripts", "--no-audit", "--no-fund", "--silent"])
            .current_dir(&consumer),
    )?;
    for file in ["src/index.mjs", "compatibility.json"] {
        ensure!(
            consumer
                .join("node_modules/@lekalo/adapter-sdk")
                .join(file)
                .is_file(),
            "consumer-entry: {file}"
        );
    }
    fs::copy(root.join("test/consumer.mjs"), consumer.join("probe.mjs"))?;
    for kind in ["request", "response"] {
        fs::copy(
            format!("{CORPUS}/valid/describe-{kind}.json"),
            consumer.join(format!("{kind}.json")),
        )?;
    }
    ensure!(
        checked(Command::new("node").arg("probe.mjs").current_dir(consumer))?
            .contains("consumer-ok"),
        "consumer-probe: typescript"
    );
    ensure!(
        sha(fs::read(tar)?) == retained,
        "pack-digest-stable: typescript"
    );
    let pin = format!("sha256-{}", STANDARD.encode(Sha256::digest(&bytes)));
    ensure!(
        integrity(&bytes, &pin),
        "tamper-verifier-positive: typescript"
    );
    let offset = bytes.len().checked_sub(3).context("empty archive")?;
    bytes[offset] = bytes[offset].wrapping_add(1);
    ensure!(
        sha(&bytes) != retained && !integrity(&bytes, &pin),
        "tamper-probe: typescript"
    );
    Ok(())
}

fn rust(name: &str, version: &str, tmp: &Path) -> Result<()> {
    let manifest = read("sdk/rust/Cargo.toml")?;
    for required in [
        &format!("name = {name:?}"),
        &format!("version = {version:?}"),
        "rust-version = \"1.89.0\"",
        "[workspace]",
    ] {
        ensure!(
            manifest.contains(required),
            "manifest: rust missing {required}"
        );
    }
    ensure!(
        !regex::Regex::new(r"(?m)^\s*lekalo-core\s*=")?.is_match(&manifest),
        "core-coupling: rust"
    );
    let target = tmp.join("candidate");
    for action in ["build", "test", "package"] {
        let mut cmd = Command::new("cargo");
        cmd.current_dir("sdk/rust")
            .env("CARGO_TARGET_DIR", &target)
            .args([action, "--quiet", "--offline", "--locked"]);
        if action == "package" {
            cmd.arg("--allow-dirty");
        }
        checked(&mut cmd)?;
    }
    let packages = target.join("package");
    let file = format!("{name}-{version}.crate");
    ensure!(
        names(packages.to_str().context("package path")?)?
            .into_iter()
            .filter(|n| n.ends_with(".crate"))
            .eq([file.clone()]),
        "crate-emitted: {file}"
    );
    let archive = packages.join(file);
    let retained = sha(fs::read(&archive)?);
    let unpack = tmp.join("unpack");
    fs::create_dir(&unpack)?;
    fs::copy(&archive, unpack.join("candidate.crate"))?;
    checked(
        Command::new("tar")
            .args(["-xzf", "candidate.crate"])
            .current_dir(&unpack),
    )?;
    let root = unpack.join(format!("{name}-{version}"));
    for path in [
        "src/generated/protocol.rs",
        "src/generated/compatibility_tests.rs",
    ] {
        ensure!(root.join(path).is_file(), "crate-generated-module: {path}");
    }
    ensure!(
        fs::read_to_string(root.join("Cargo.toml"))?.contains(&format!("name = {name:?}")),
        "crate-manifest-name: {name}"
    );
    let consumer = tmp.join("crate-consumer");
    fs::create_dir_all(consumer.join("src"))?;
    fs::write(
        consumer.join("Cargo.toml"),
        format!(
            r#"[package]
name = "lekalo-sdk-crate-consumer"
version = "0.1.0"
edition = "2021"
[dependencies]
{name} = {{ path = "../unpack/{name}-{version}" }}
[workspace]
"#
        ),
    )?;
    fs::write(
        consumer.join("src/lib.rs"),
        r#"#[test]
fn public_parser() {
    assert!(lekalo_adapter_sdk::strict_parse("{}").is_ok());
}
"#,
    )?;
    checked(
        Command::new("cargo")
            .args(["test", "--quiet", "--offline"])
            .env("CARGO_TARGET_DIR", tmp.join("consumer-target"))
            .current_dir(consumer),
    )?;
    ensure!(
        sha(fs::read(archive)?) == retained,
        "crate-digest-stable: {name}"
    );
    Ok(())
}

fn go(version: &str, tmp: &Path) -> Result<()> {
    let module = "github.com/ichinya/lekalo-adapter-sdk-go";
    let manifest = read("sdk/go/go.mod")?;
    ensure!(
        manifest.lines().any(|l| l == format!("module {module}")),
        "manifest-name: go"
    );
    ensure!(
        !manifest
            .lines()
            .any(|l| l.trim_start().starts_with("require ")),
        "runtime-dependencies: go"
    );
    ensure!(
        !Path::new("sdk/go/go.sum").exists() || read("sdk/go/go.sum")?.trim().is_empty(),
        "dependency-locks: go"
    );
    for action in ["build", "vet"] {
        checked(
            Command::new("go")
                .args([action, "./..."])
                .current_dir("sdk/go"),
        )?;
    }
    let root = env::current_dir()?.join("sdk/go");
    let consumer = tmp.join("go-consumer");
    fs::create_dir(&consumer)?;
    fs::write(
        consumer.join("go.mod"),
        format!(
            "module lekalo/packages-probe/go-consumer\n\ngo 1.23\n\nrequire {module} v{version}\n\nreplace {module} => {}\n",
            json!(root.to_string_lossy().replace('\\', "/"))
        ),
    )?;
    fs::copy("sdk/go/testdata/consumer.go", consumer.join("main.go"))?;
    ensure!(
        checked(Command::new("go").args(["run", "."]).current_dir(consumer))?
            .contains("go-consumer-ok"),
        "go-consumer-probe: no success marker"
    );
    Ok(())
}

fn php(pkg: &V) -> Result<()> {
    let version = checked(Command::new("php").args(["-r", "echo PHP_VERSION_ID;"]))
        .context("provisioning: PHP >=8.3 required")?;
    ensure!(
        version.trim().parse::<u32>()? >= 80300,
        "provisioning: PHP >=8.3 required"
    );
    let manifest = document("sdk/php/composer.json")?;
    ensure!(
        manifest["name"] == pkg["name"] && manifest["version"] == pkg["version"],
        "manifest: php"
    );
    ensure!(
        manifest["require"]
            .as_object()
            .is_some_and(|o| o.keys().all(|k| k == "php")),
        "runtime-dependencies: php"
    );
    ensure!(manifest.get("scripts").is_none(), "lifecycle-hooks: php");
    ensure!(
        manifest["autoload"]["psr-4"]["Lekalo\\AdapterSdk\\"] == "src/",
        "autoload-mapping: php"
    );
    for class in [
        "Runtime/Serve",
        "Runtime/Build",
        "Runtime/Decode",
        "Runtime/Canonical",
        "Generated/Protocol",
    ] {
        checked(
            Command::new("php")
                .arg("-l")
                .arg(format!("sdk/php/src/{class}.php")),
        )?;
    }
    let req = json!({"operation":"describe","project_root":".","protocol":"lekalo.target/v1","protocol_version":"0.3.2","request_id":format!("req-{}","0".repeat(64))});
    for template in ["generate", "reference", "scan", "verify"] {
        let path = format!("sdk/templates/php/{template}/adapter.php");
        checked(Command::new("php").arg("-l").arg(&path))?;
        let out = execute(
            Command::new("php").arg(path),
            req.to_string().as_bytes(),
            60,
        )?;
        let reply: V = serde_json::from_str(success(&out)?)?;
        ensure!(
            reply["status"] == "ok"
                && reply["operation"] == "describe"
                && reply["request_id"] == req["request_id"],
            "php-bundle-smoke: {template}"
        );
    }
    Ok(())
}

pub fn run(opts: &[&str]) -> Result<V> {
    ensure!(
        opts.contains(&"--verify"),
        "usage: packages --verify [--language name]"
    );
    let langs = select(
        option(opts, "--language", "all")?,
        &["go", "php", "rust", "typescript"],
    )?;
    let config = document("sdk/schema-inputs.json")?;
    let tmp = tempfile::tempdir()?;
    for &lang in &langs {
        let pkg = &config["packages"][lang];
        let descriptor = document(&format!("sdk/{lang}/compatibility.json"))?;
        ensure!(
            descriptor["sdkPackage"] == pkg["name"]
                && descriptor["sdkVersion"] == pkg["version"]
                && descriptor.get("toolchain").is_none(),
            "package-metadata: {lang}"
        );
        let name = string(&pkg["name"])?;
        let version = string(&pkg["version"])?;
        match lang {
            "go" => go(version, tmp.path())?,
            "rust" => rust(name, version, tmp.path())?,
            "typescript" => typescript(pkg, tmp.path())?,
            "php" => php(pkg)?,
            _ => unreachable!(),
        }
    }
    Ok(json!({"verified":true,"languages":langs}))
}
