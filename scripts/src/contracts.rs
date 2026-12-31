//! Independent checks over the bytes consumers actually receive.
use super::*;
use boon::{Compiler, Draft, SchemaIndex, Schemas, UrlLoader};

struct Offline;
impl UrlLoader for Offline {
    fn load(&self, url: &str) -> std::result::Result<V, Box<dyn std::error::Error>> {
        Err(format!("unregistered schema {url}").into())
    }
}
struct Schema(Schemas, SchemaIndex);
impl Schema {
    fn load(name: &str, fragment: &str) -> Result<Self> {
        let file = format!("{name}.json");
        let schema = document(&format!("contracts/{file}"))?;
        let uri = string(&schema["$id"])?.to_owned();
        ensure!(
            schema["$schema"] == "https://json-schema.org/draft/2020-12/schema",
            "schema-draft: {name}"
        );
        if fragment.is_empty() {
            ensure!(
                schema["additionalProperties"] == false,
                "schema-open: {name}"
            );
            ensure!(
                uri == format!("https://dev.lekalo/{file}"),
                "schema-id: {name}"
            );
        }
        let mut compiler = Compiler::new();
        compiler.set_default_draft(Draft::V2020_12);
        compiler.use_loader(Box::new(Offline));
        let mut schemas = Schemas::new();
        compiler
            .add_resource(&uri, schema)
            .map_err(|e| anyhow::anyhow!("{e:#}"))?;
        let index = compiler
            .compile(&(uri + fragment), &mut schemas)
            .map_err(|e| anyhow::anyhow!("schema-compile: {name} {e:#}"))?;
        Ok(Self(schemas, index))
    }
    fn check(&self, value: &V) -> Result<()> {
        self.0
            .validate(value, self.1)
            .map_err(|e| anyhow::anyhow!("{e:#}"))
    }
}
fn manifest() -> Result<()> {
    let schema = Schema::load("external-runtime.schema.v1", "#/$defs/manifest")?;
    let mut runtime = json!({
        "schema": "lekalo/package/v1", "id": "sample", "version": "1.0.0",
        "kind": "runtime", "command": ["$asset"], "files": ["README.md"],
        "assets": {"linux-x64": {
            "url": "https://example.org/reader", "path": "reader",
            "sha256": format!("sha256:{}", "1".repeat(64))
        }}
    });
    schema.check(&runtime)?;
    runtime["assets"]["linux-x64"]["sha256"] = json!("abc");
    ensure!(
        schema.check(&runtime).is_err(),
        "runtime-manifest: malformed digest"
    );
    let mut rules = json!({
        "schema": "lekalo/package/v1", "id": "sample", "version": "1.0.0",
        "kind": "rules", "files": ["rules.json"], "rules": "rules.json",
        "dependencies": [{"id": "base", "source": format!("gh/owner/base#{}", "e".repeat(40))}]
    });
    schema.check(&rules)?;
    rules["dependencies"][0]
        .as_object_mut()
        .unwrap()
        .remove("source");
    ensure!(
        schema.check(&rules).is_err(),
        "runtime-manifest: missing source"
    );
    Ok(())
}

// Re-encoding from the parsed tree also rejects duplicate decoded keys,
// non-canonical escapes, reordered members and trailing whitespace.
fn checked(text: &str) -> Result<V> {
    let parsed = serde_json::from_str(text)?;
    ensure!(canonical(&parsed) == text, "noncanonical JSON");
    Ok(parsed)
}

fn matrix() -> Result<()> {
    let dir = format!("{CORPUS}/upgrade");
    let mut corpus = vec![];
    for name in names(&dir)? {
        // Budget and pin mutations test runtime admission separately.
        if !name.ends_with(".json")
            || matches!(
                name.trim_end_matches(".json"),
                "lint-pin-model-unknown"
                    | "lint-pin-model-bad-digest"
                    | "lint-pin-ir-unknown"
                    | "lint-pin-ir-bad-digest"
                    | "lint-pin-observed-bad-digest"
                    | "output-budget-int-1"
                    | "output-budget-float-1"
            )
        {
            continue;
        }
        corpus.push(document(&format!("{dir}/{name}"))?);
    }
    let ts = read("sdk/typescript/src/generated/compatibility_tests.mjs")?;
    let matrix: V = serde_json::from_str(
        ts.split_once("export const COMPATIBILITY_MATRIX = ")
            .context("upgrade-matrix-missing")?
            .1
            .trim()
            .strip_suffix(';')
            .context("matrix terminator")?,
    )?;
    let rows = list(&matrix)?;
    ensure!(rows.len() == corpus.len(), "upgrade-row-count: typescript");
    for item in &corpus {
        let operation = if item["operation"] == "describe" {
            &V::Null
        } else {
            &item["operation"]
        };
        ensure!(
            rows.iter().any(|r| r["admitted"] == item["accept"]
                && r["protocolVersion"] == item["protocolVersion"]
                && (item["accept"] == true
                    || (r["reason"] == item["reason"] && &r["operation"] == operation))),
            "upgrade-row-uncovered: {}",
            item["name"]
        );
    }
    for (path, mark) in [
        ("go/generated/compatibility_tests.go", "Admitted:"),
        ("php/src/Generated/CompatibilityTests.php", "'admitted' => "),
        (
            "rust/src/generated/compatibility_tests.rs",
            "    CompatibilityCase {",
        ),
    ] {
        let text = read(&format!("sdk/{path}"))?;
        ensure!(
            text.matches(mark).count() == corpus.len(),
            "upgrade-row-count: {path}"
        );
        for item in &corpus {
            ensure!(
                text.contains(string(&item["protocolVersion"])?),
                "upgrade-row-version: {path}"
            );
            if let Some(reason) = item["reason"].as_str() {
                ensure!(
                    text.contains(&format!("\"{reason}\""))
                        || text.contains(&format!("'{reason}'")),
                    "upgrade-row-reason: {path} {reason}"
                );
            }
        }
    }
    Ok(())
}

pub fn run() -> Result<V> {
    manifest()?;
    let descriptor = Schema::load("adapter-sdk-compatibility.schema.v0.8.0", "")?;
    let generation = Schema::load("adapter-sdk-generation.schema.v0.8.1", "")?;
    let config = document("sdk/schema-inputs.json")?;
    let mut coverage = list(&config["semanticCoverage"])?.to_vec();
    coverage.sort_by(|a, b| a["definition"].as_str().cmp(&b["definition"].as_str()));
    let mut languages = LANGS;
    languages.sort();
    for lang in languages {
        let pkg = &config["packages"][lang];
        let raw = read(&format!("sdk/{lang}/compatibility.json"))?;
        let d = checked(&raw).with_context(|| format!("descriptor-not-canonical: {lang}"))?;
        let record = checked(&read(&format!("sdk/{lang}/generation.json"))?)
            .with_context(|| format!("record-not-canonical: {lang}"))?;
        descriptor.check(&d).context("descriptor-schema")?;
        generation.check(&record).context("record-schema")?;
        for (field, expected) in [
            ("language", json!(lang)),
            ("sdkPackage", pkg["name"].clone()),
            ("sdkVersion", pkg["version"].clone()),
            ("wireToken", config["wireToken"].clone()),
            ("protocolVersions", config["protocolVersions"].clone()),
        ] {
            ensure!(d[field] == expected, "descriptor-{field}: {lang}");
        }
        for row in list(&d["operations"])? {
            ensure!(
                row["operations"] == config["operations"][string(&row["protocolVersion"])?],
                "descriptor-operations: {lang}"
            );
        }
        for row in list(&d["schemas"])? {
            let ver = string(&row["identity"])?
                .split_once('@')
                .context("schema identity")?
                .1;
            ensure!(
                digest(&format!("contracts/target-protocol.schema.v{ver}.json"))? == row["digest"],
                "schema-digest: {lang}/{ver}"
            );
        }
        ensure!(
            digest("contracts/diagnostic-registry.v0.6.4.json")?
                == d["diagnosticRegistry"]["digest"],
            "registry-digest: {lang}"
        );
        let caps = &d["capabilityDefinitions"];
        ensure!(
            sha(canonical(&caps["entries"])) == caps["entriesDigest"],
            "capability-entries-digest: {lang}"
        );
        for row in list(&d["testVectors"])? {
            let path = local(string(&row["path"])?)?;
            let bytes = fs::read(format!("{CORPUS}/{path}"))?;
            ensure!(
                row["digest"] == sha(String::from_utf8_lossy(&bytes).as_bytes()),
                "vector-digest: {lang}/{path}"
            );
        }
        ensure!(
            record["generator"]["name"] == generate::SOURCE
                && record["generator"]["digest"] == digest(generate::SOURCE)?,
            "generator-digest: {lang}"
        );
        ensure!(
            record["compatibility"]["digest"] == sha(raw),
            "record-compatibility-digest: {lang}"
        );
        ensure!(
            list(&record["semanticCoverage"])? == coverage,
            "semantic-coverage: {lang}"
        );
        for row in list(&record["inputs"])? {
            let path = local(string(&row["path"])?)?;
            ensure!(
                digest(path)? == row["digest"],
                "input-digest: {lang}/{path}"
            );
        }
        for row in list(&record["outputs"])? {
            let path = string(&row["path"])?;
            if let Some(bundle) = path.strip_prefix(&format!("../templates/{lang}/")) {
                local(bundle)?;
            } else {
                local(path)?;
            }
            ensure!(
                digest(&format!("sdk/{lang}/{path}"))? == row["digest"],
                "output-digest: {lang}/{path}"
            );
        }
    }
    matrix()?;
    generate::run(&["--check"]).context("generator-check")?;
    Ok(json!({"languages":languages,"validator":"boon"}))
}

#[test]
fn rejects_duplicate_decoded_keys() {
    for raw in [r#"{"a":1,"a":2}"#, r#"{"nested":{"a":1,"\u0061":2}}"#] {
        assert!(checked(raw).is_err());
    }
    assert!(checked(r#"{"a":{"b":1},"c":{"b":2}}"#).is_ok());
}
