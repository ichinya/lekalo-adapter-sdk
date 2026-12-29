use super::*;
use crate::process::*;
use std::collections::BTreeMap;

fn junit(text: &str) -> Result<()> {
    ensure!(
        text.starts_with("<?xml") && text.contains("adapter-conformance"),
        "junit-identity: invalid report"
    );
    ensure!(
        !text.to_lowercase().contains("badge"),
        "junit-badge: unexpected badge"
    );
    let doc = roxmltree::Document::parse(text)?;
    let root = doc.root_element();
    let count = |tag: &str| doc.descendants().filter(|n| n.has_tag_name(tag)).count();
    ensure!(
        root.has_tag_name("testsuites") && count("testsuites") == 1 && count("testsuite") == 1,
        "junit-shape: expected one suite"
    );
    ensure!(
        count("testcase") == 29 && root.attribute("tests") == Some("29"),
        "junit-case-count: expected 29 cases"
    );
    let mut failed = 0;
    for case in doc.descendants().filter(|n| n.has_tag_name("testcase")) {
        for attr in ["name", "classname"] {
            ensure!(
                case.attribute(attr).is_some_and(|s| !s.is_empty()),
                "junit-case-shape: missing {attr}"
            );
        }
        if case
            .children()
            .any(|n| n.has_tag_name("failure") || n.has_tag_name("error"))
        {
            failed += 1;
        }
    }
    let failures = root
        .attribute("failures")
        .context("missing failures")?
        .parse::<u64>()?;
    let errors = root.attribute("errors").unwrap_or("0").parse::<u64>()?;
    ensure!(
        failures.checked_add(errors) == Some(failed),
        "junit-counts: {failed} failed cases"
    );
    Ok(())
}
fn states(report: &V) -> Result<BTreeMap<String, String>> {
    ensure!(report["verdict"] == "pass", "verdict: {}", report["checks"]);
    let mut pattern = BTreeMap::new();
    for row in list(&report["checks"])? {
        let id = string(&row["id"])?;
        ensure!(
            pattern
                .insert(id.to_string(), string(&row["state"])?.into())
                .is_none(),
            "duplicate check: {id}"
        );
    }
    Ok(pattern)
}
pub fn run(opts: &[&str]) -> Result<V> {
    host()?;
    let langs = select(option(opts, "--language", "all")?, &["typescript", "rust"])?;
    let profile = option(opts, "--profile", "strict")?;
    let repeats = option(opts, "--repeats", "2")?.parse::<u32>()?;
    let timeout = option(opts, "--timeout-ms", "60000")?.parse::<u32>()?;
    ensure!(
        profile == "strict" && timeout > 0 && repeats > 0,
        "usage: strict profile and positive repeats/timeout required"
    );
    let target = tempfile::tempdir()?;
    let template = |lang: &str, name: &str| {
        if lang == "rust" {
            rust_template(target.path(), name)
        } else {
            Ok(args(&[
                "node",
                &format!("sdk/templates/typescript/{name}/adapter.mjs"),
            ]))
        }
    };
    let run = |cmd: &[String], profile: &str| -> Result<V> {
        let output = battery(cmd, profile, "json", repeats, timeout)?;
        success(&output)?;
        parse_report(&output)
    };
    let mut strict = vec![];
    let mut examples = vec![];
    let mut refs = vec![];
    for lang in &langs {
        refs.push((format!("{lang}-reference"), template(lang, "reference")?));
    }
    refs.push(("control".into(), control()));
    let mut patterns = vec![];
    for (label, cmd) in &refs {
        let report = run(cmd, "strict").with_context(|| format!("strict-run-failed: {label}"))?;
        let pattern = states(&report)?;
        ensure!(pattern.len() == 29, "strict-check-count: {label}");
        if label != "control" {
            let badge = &report["badge"];
            ensure!(
                badge["issued"] == true && badge["protocol"] == "0.3.2" && badge["ir"] == "0.2.16",
                "strict-badge: {label} {badge}"
            );
        }
        strict.push(label);
        patterns.push(pattern);
    }
    ensure!(
        patterns.iter().all(|p| Some(p) == patterns.last()),
        "control-parity: check states diverged"
    );
    for lang in &langs {
        for (name, required) in [
            ("scan", "capability.declaration describe.negotiation"),
            ("generate", "generate.dry-run-plan generate.apply-plan"),
            ("verify", "scenario.normalization"),
        ] {
            let label = format!("{lang}-{name}");
            let report = run(&template(lang, name)?, "default")
                .with_context(|| format!("example-run-failed: {label}"))?;
            let pattern = states(&report)?;
            for id in required.split_whitespace() {
                ensure!(
                    pattern.get(id).is_some_and(|s| s == "pass"),
                    "feature-row-skipped: {label} {id}"
                );
            }
            examples.push(label);
        }
    }
    if langs.contains(&"typescript") {
        junit(success(&battery(
            &refs[0].1, "strict", "junit", repeats, timeout,
        )?)?)?;
        let mut crash = control();
        crash.extend(args(&["--lekalo-fault", "crash"]));
        let out = battery(&crash, "default", "json", 1, timeout)?;
        let failure = parse_report(&out)?;
        ensure!(
            failure["verdict"] == "process"
                && list(&failure["checks"])?
                    .iter()
                    .any(|c| c["id"] == "describe.handshake"
                        && c["state"] == "fail"
                        && c["detail"] == "crash"),
            "hostile-parity: crash did not fail as expected"
        );
    }
    Ok(
        json!({"languages":langs,"profile":profile,"repeats":repeats,"timeoutMs":timeout,"strict":strict,"examples":examples}),
    )
}
