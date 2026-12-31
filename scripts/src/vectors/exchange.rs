//! Direct process probes supplement host reports with byte-level assertions.
use super::*;
use oracle::Inventory;
use std::process::Output;

fn variants(lang: &str, cmd: &[String]) -> Vec<Vec<String>> {
    let mut commands = vec![cmd.to_vec()];
    if lang == "php" {
        for flags in [
            "-d display_errors=1".to_string(),
            "-d display_errors=0".into(),
            format!("-n -d display_errors=1 -d {CTYPE}"),
        ] {
            let mut argv = vec![cmd[0].clone()];
            argv.extend(flags.split_whitespace().map(str::to_string));
            argv.extend_from_slice(&cmd[1..]);
            commands.push(argv);
        }
    }
    commands
}
fn hostile_requests() -> Result<Vec<Vec<u8>>> {
    let mut rows = list(&document("scripts/fixtures/hostile.json")?)?
        .iter()
        .map(serde_json::to_vec)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    ensure!(
        rows.len() == 8,
        "lifecycle-stdout-hygiene-inventory: missing controls"
    );
    for name in corpus("invalid")?.iter().filter(|n| n.starts_with("r10-")) {
        let bytes = fs::read(format!("{CORPUS}/invalid/{name}"))?;
        let req: V = serde_json::from_slice(&bytes)?;
        if req.get("status").is_some() || req.get("operation").is_none() {
            continue;
        }
        ensure!(
            expectation(name)?["stage"] == "decode",
            "lifecycle-stdout-hygiene-inventory: {name}"
        );
        rows.push(bytes);
    }
    ensure!(
        rows.len() > 8,
        "lifecycle-stdout-hygiene-inventory: missing r10 rows"
    );
    Ok(rows)
}

fn capabilities(out: &Output) -> Result<V> {
    let reply: V = serde_json::from_str(success(out)?)?;
    ensure!(
        reply["status"] == "ok" && reply["capabilities"].is_object(),
        "invalid capabilities: {reply}"
    );
    Ok(reply["capabilities"].clone())
}

fn exchange(
    cmd: &[String],
    dir: &Path,
    bytes: &[u8],
    transport: &str,
    fault: &str,
    decoy: bool,
) -> Result<Output> {
    let mut child = command(cmd);
    child.current_dir(dir).env("RUST_BACKTRACE", "0");
    if !fault.is_empty() {
        child.args(["--lekalo-fault", fault]);
    }
    let mut input = bytes;
    if transport == "file" {
        let path = dir.join("request.json");
        fs::write(&path, bytes)?;
        child.arg("--lekalo-request-file").arg(path);
        input = if decoy {
            b"not-json: file must win"
        } else {
            b""
        };
    }
    execute(&mut child, input, 60)
}

fn limits(
    cmd: &[String],
    dir: &Path,
    label: &str,
    counts: &mut V,
    oracle: &mut Inventory,
) -> Result<()> {
    let mut twins: [Option<Vec<u8>>; 2] = [None, None];
    for transport in ["stdin", "file"] {
        for budget in ["tiny", "roomy"] {
            let tiny = budget == "tiny";
            let max = if tiny { 1 } else { 8388608 };
            for spelling in ["map", "seq"] {
                let name = format!("r11-serve-limits-{budget}-{spelling}.json");
                let bytes = fs::read(format!("{CORPUS}/valid/{name}"))?;
                let req: V = serde_json::from_slice(&bytes)?;
                let expected = if spelling == "map" {
                    json!({"max_output_bytes":max,"timeout_ms":1000})
                } else {
                    json!([1000, max])
                };
                ensure!(req["limits"] == expected, "serve-limits-corpus: {name}");
                for probe in [false, true] {
                    if tiny && probe {
                        continue;
                    }
                    let key = format!("{label}/{transport}/{name}");
                    let result = exchange(
                        cmd,
                        dir,
                        &bytes,
                        transport,
                        if probe { "limits-probe" } else { "" },
                        true,
                    )?;
                    let stderr = String::from_utf8_lossy(&result.stderr);
                    ensure!(
                        result.status.code().is_some()
                            && stderr.len() <= 65536
                            && !["Warning:", "Fatal error:", "Notice:"]
                                .iter()
                                .any(|s| stderr.contains(s)),
                        "serve-limits-process: {key}"
                    );
                    if tiny {
                        ensure!(
                            !result.status.success() && result.stdout.is_empty(),
                            "lifecycle-output-limit: {key}"
                        );
                        inc(counts, "outputLimitLegs");
                        continue;
                    }
                    let caps = capabilities(&result)?;
                    ensure!(result.stdout.len() <= max, "serve-limits-control: {key}");
                    let kind = if probe {
                        let constraints = &caps["constraints"];
                        ensure!(
                            constraints["max_entries"] == 1000 && constraints["max_writes"] == max,
                            "serve-deadline-token: {key}"
                        );
                        inc(counts, "deadlineTokenLegs");
                        "token"
                    } else {
                        inc(counts, "outputLimitControlLegs");
                        "control"
                    };
                    let twin = &mut twins[usize::from(probe)];
                    ensure!(
                        twin.get_or_insert_with(|| result.stdout.clone()) == &result.stdout,
                        "serve-limits-twin-bytes: {key}"
                    );
                    oracle.emission(
                        format!("emission/limits/{key}/{kind}"),
                        result.stdout,
                        None,
                    )?;
                }
            }
        }
    }
    Ok(())
}

fn native(
    cmd: &[String],
    dir: &Path,
    label: &str,
    counts: &mut V,
    oracle: &mut Inventory,
) -> Result<()> {
    let request = fs::read(format!("{CORPUS}/valid/plan-native-request.json"))?;
    for transport in ["stdin", "file"] {
        for fault in [
            "native-plan-control",
            "invalid-native-entries",
            "invalid-native-units",
        ] {
            let out = exchange(cmd, dir, &request, transport, fault, false)?;
            let positive = fault == "native-plan-control";
            ensure!(
                out.stderr.len() <= 8192,
                "native-emission-process: {label}/{fault}"
            );
            if out.stdout.is_empty() {
                ensure!(
                    !positive && !out.status.success(),
                    "native-emission-empty: {label}/{fault}"
                );
            } else {
                let reply: V = serde_json::from_slice(&out.stdout)?;
                if positive {
                    ensure!(
                        out.status.success()
                            && reply["status"] == "ok"
                            && reply["result"]["native_plan"]["kind"] == "native-plan",
                        "native-emission-control: {label}"
                    );
                } else {
                    ensure!(
                        reply["status"] == "error" && reply["error"]["code"] == "sdk-build-refused",
                        "native-emission-mutant: {label}/{fault}"
                    );
                }
                ensure!(
                    !out.stdout.ends_with(b"\n"),
                    "native-emission-newline: {label}/{fault}"
                );
                oracle.emission(
                    format!("emission-native/{label}/{transport}/{fault}"),
                    out.stdout,
                    None,
                )?;
            }
            inc(counts, "nativePlanBuilderLegs");
        }
    }
    Ok(())
}

pub(super) fn verify(
    lanes: &[Lane],
    dir: &Path,
    counts: &mut V,
    oracle: &mut Inventory,
) -> Result<()> {
    let mut req = json!({"limits":{"max_output_bytes":8388608,"timeout_ms":60000},"operation":"describe","project_root":".","protocol":"lekalo.target/v1","protocol_version":"0.3.2"});
    req["request_id"] = json!(format!("req-{}", &sha(req.to_string())[7..]));
    let describe = serde_json::to_vec(&req)?;
    let hostile = hostile_requests()?;
    ensure!(
        corpus("valid")?
            .iter()
            .filter(|n| n.starts_with("r11-serve-limits-"))
            .count()
            == 4,
        "serve-limits-inventory: expected 4 cases"
    );
    for (lang, argv) in lanes {
        capabilities(&exchange(argv, dir, &describe, "file", "", false)?)?;
        inc(counts, "fileValidLegs");
        for (index, cmd) in variants(lang, argv).iter().enumerate() {
            let label = format!("{lang}/{index}");
            limits(cmd, dir, &label, counts, oracle)?;
            for (i, bytes) in hostile.iter().enumerate() {
                let out = exchange(cmd, dir, bytes, "stdin", "", false)?;
                ensure!(
                    out.stderr.len() <= 8192 && !out.status.success() && out.stdout.is_empty(),
                    "lifecycle-stdout-hygiene: {label}/row-{i}"
                );
                inc(counts, "stdoutHygieneLegs");
            }
            native(cmd, dir, &label, counts, oracle)?;
        }
        for mutant in [
            "operations",
            "protocol_versions",
            "transports",
            "max_entries",
            "max_writes",
            "capability",
            "identity",
            "negotiation",
            "describe",
            "handler-crash",
        ] {
            trace(&format!("emission {lang}/{mutant}"));
            let crash = mutant == "handler-crash";
            let fault = if crash {
                mutant.into()
            } else {
                format!("invalid-{mutant}")
            };
            let out = exchange(argv, dir, &describe, "stdin", &fault, false)?;
            ensure!(
                out.stderr.len() <= 8192,
                "emission-negative-process: {lang}/{mutant}"
            );
            if out.stdout.is_empty() {
                ensure!(
                    !out.status.success() && (!crash || *lang != "typescript"),
                    "emission-negative-empty: {lang}/{mutant}"
                );
            } else {
                ensure!(
                    !crash || *lang == "typescript",
                    "real-crash-refusal: {lang}"
                );
                let reply: V = serde_json::from_slice(&out.stdout)?;
                ensure!(
                    reply["status"] == "error",
                    "emission-negative-success: {lang}/{mutant}"
                );
                oracle.emission(
                    format!("emission/{lang}/{mutant}"),
                    out.stdout,
                    Some(&describe),
                )?;
            }
            inc(
                counts,
                if crash {
                    "realCrashLegs"
                } else {
                    "invalidBuilderLegs"
                },
            );
        }
    }
    let n = lanes.len();
    let runs = n + if lanes.iter().any(|(l, _)| *l == "php") {
        3
    } else {
        0
    };
    for (key, expected) in [
        ("fileValidLegs", n),
        ("outputLimitLegs", runs * 4),
        ("deadlineTokenLegs", runs * 4),
        ("outputLimitControlLegs", runs * 4),
        ("stdoutHygieneLegs", runs * hostile.len()),
        ("nativePlanBuilderLegs", runs * 6),
        ("invalidBuilderLegs", n * 9),
        ("realCrashLegs", n),
    ] {
        ensure!(
            counts[key] == expected,
            "lifecycle-accounting: {key} expected {expected}"
        );
    }
    Ok(())
}

fn straddle() -> Result<String> {
    let hash = |c: &str| format!("sha256:{}", c.repeat(64));
    let mut req = json!({
        "operation": "plan-native", "project_root": ".", "protocol": "lekalo.target/v1",
        "protocol_version": "0.3.2", "request_id": format!("req-{}", "b".repeat(64)),
        "native_request": {
            "capability_snapshot_digest": hash("c"), "changes": {"files": [], "symbols": []},
            "execution_policy_ref": {"digest": hash("d")}, "input_manifest_digest": hash("e"),
            "scan_ref": {"digest": hash("f")}, "tool_catalog_digest": hash("0")
        }
    });
    let mut offset = req.to_string().rfind(']').context("symbols")? + 2;
    let symbols = req["native_request"]["changes"]["symbols"]
        .as_array_mut()
        .unwrap();
    while 65535 - offset > 127 {
        let len = 128.min(65535 - offset - 4);
        offset += len + if symbols.is_empty() { 2 } else { 3 };
        symbols.push(json!("s".repeat(len)));
    }
    symbols.push(json!(format!("{}é", "x".repeat(65535 - offset))));
    let text = req.to_string();
    ensure!(
        text.find('é') == Some(65535),
        "transport-straddle-setup: invalid offset"
    );
    Ok(text)
}
pub(super) fn transport(lanes: &[Lane], dir: &Path) -> Result<V> {
    let mut pins = json!({});
    for pin in [
        "capabilities",
        "ir",
        "model",
        "observed",
        "profile",
        "revision",
    ] {
        pins[pin] = json!({"state":"unknown"});
    }
    let mut bytes = serde_json::to_vec(&json!({
        "operation": "lint", "project_root": ".", "protocol": "lekalo.target/v1",
        "protocol_version": "0.6.4", "request_id": format!("req-{}", "a".repeat(64)),
        "target": "sdk-reference",
        "lint_request": {"bindings": [], "files": ["src/main.ts"], "pins": pins, "scope": ["src"]}
    }))?;
    let marker = r#""revision":{"state":"unknown"}"#;
    let offset = std::str::from_utf8(&bytes)?
        .find(marker)
        .context("revision pin")?
        + marker.len() / 2;
    bytes.insert(offset, 0xff);
    let valid = straddle()?;
    let mut accounting = json!({});
    for (lang, cmd) in lanes {
        for via in ["stdin", "file"] {
            ensure!(
                !exchange(cmd, dir, &bytes, via, "", false)?.status.success(),
                "transport-invalid-utf8: {lang}/{via}"
            );
            inc(&mut accounting, "invalidBytes");
        }
        success(&exchange(cmd, dir, valid.as_bytes(), "stdin", "", false)?)
            .with_context(|| format!("transport-straddle: {lang}"))?;
        inc(&mut accounting, "straddle");
    }
    Ok(accounting)
}

#[test]
fn utf8_crosses_64k_boundary() {
    let text = straddle().unwrap();
    assert!(std::str::from_utf8(&text.as_bytes()[..65536]).is_err());
}
