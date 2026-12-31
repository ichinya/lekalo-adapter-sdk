//! Differential checks across language runners, live adapters and host.
use super::*;
use crate::process::*;
use std::process::Command;

mod exchange;
mod oracle;
const CTYPE: &str = "disable_functions=ctype_alpha,ctype_lower,ctype_digit";
const ALL: [&str; 4] = ["typescript", "rust", "go", "php"];
type Lane<'a> = (&'a str, Vec<String>);
fn trace(message: &str) {
    if env::var("LEKALO_SDK_VECTOR_TRACE").as_deref() == Ok("1") {
        eprintln!("[adapter-sdk-vectors] {message}");
    }
}
fn corpus(dir: &str) -> Result<Vec<String>> {
    let files = names(&format!("{CORPUS}/{dir}"))?
        .into_iter()
        .filter(|n| n.ends_with(".json") && !n.ends_with(".expect.json"))
        .collect::<Vec<_>>();
    ensure!(!files.is_empty(), "family-directory-empty: {dir}");
    Ok(files)
}
fn expectation(name: &str) -> Result<V> {
    document(&format!(
        "{CORPUS}/invalid/{}.expect.json",
        name.trim_end_matches(".json")
    ))
}
fn runner(lang: &str, tmp: &Path) -> Result<V> {
    trace(&format!("runner {lang}"));
    let mut cmd = match lang {
        "typescript" => {
            success(&execute(
                Command::new("node").args([
                    "--test",
                    "sdk/typescript/test/stream.mjs",
                    "sdk/typescript/test/conformance.mjs",
                ]),
                &[],
                30,
            )?)?;
            command(&args(&["node", "test/vectors.mjs"]))
        }
        "php" => command(&args(&["php", "-n", "-d", CTYPE, "test/vectors.php"])),
        "go" => command(&args(&["go", "run", "./internal/vectorsrunner"])),
        "rust" => {
            let mut cmd = command(&args(&[
                "cargo", "run", "--locked", "--quiet", "--bin", "vectors",
            ]));
            cmd.env("CARGO_TARGET_DIR", tmp.join("vectors"));
            cmd
        }
        _ => unreachable!(),
    };
    let output = checked(cmd.current_dir(format!("sdk/{lang}")))
        .with_context(|| format!("runner-failed: {lang}"))?;
    let verdict: V = serde_json::from_str(
        output
            .trim()
            .lines()
            .next_back()
            .context("missing verdict")?,
    )?;
    ensure!(verdict["ok"] == true, "runner-failed: {lang} {verdict}");
    let mut canonical_outputs = json!({});
    for name in corpus("canonical")? {
        let path = format!("canonical/{name}");
        canonical_outputs[&path] = document(&format!("{CORPUS}/{path}"))?["canonical"].clone();
    }
    ensure!(
        verdict["canonicalOutputs"] == canonical_outputs,
        "canonical-bytes-corpus: {lang}"
    );
    let config = document("sdk/schema-inputs.json")?;
    let mut total = 0;
    for family in list(&config["testVectorFamilies"])? {
        ensure!(
            list(&verdict["executedFamilies"])?.contains(family),
            "family-not-executed: {lang}/{family}"
        );
        let dirs = match string(family)? {
            "codec" => "valid invalid",
            s @ ("canonical" | "upgrade" | "security" | "semantic") => s,
            _ => bail!("family-mapping: {family}"),
        };
        for dir in dirs.split_whitespace() {
            let count = corpus(dir)?.len();
            ensure!(
                verdict["executedVectors"][dir] == count,
                "family-count: {lang}/{dir} expected {count}"
            );
            total += count;
        }
    }
    ensure!(
        verdict["total"] == total,
        "family-count: {lang} expected {total}"
    );
    Ok(json!(total))
}
fn adapter(lang: &str, tmp: &Path) -> Result<Vec<String>> {
    let root = env::current_dir()?;
    match lang {
        "typescript" => Ok(vec![
            "node".into(),
            root.join("sdk/templates/typescript/reference/adapter.mjs")
                .to_string_lossy()
                .into_owned(),
        ]),
        "php" => Ok(vec![
            "php".into(),
            root.join("sdk/templates/php/reference/adapter.php")
                .to_string_lossy()
                .into_owned(),
        ]),
        "rust" => rust_template(&tmp.join("rust"), "reference"),
        "go" => {
            let bin = tmp.join(format!("sdk-reference{}", env::consts::EXE_SUFFIX));
            checked(
                Command::new("go")
                    .args(["build", "-o"])
                    .arg(&bin)
                    .arg(".")
                    .current_dir("sdk/templates/go/reference"),
            )?;
            ensure!(bin.is_file(), "lifecycle-template-binary: go");
            Ok(vec![bin.to_string_lossy().into_owned()])
        }
        _ => bail!("unknown language"),
    }
}
fn fault(mode: &str) -> Result<Option<&'static str>> {
    Ok(Some(match mode {
        "cooperative" => return Ok(None),
        "callback-error" => "callback-error",
        "handler-crash" => "handler-crash",
        "stdout-noise" => "garbage",
        "stderr-verbose" => "log-verbose",
        "slow" => "callback-hang",
        "oversize" => "noise",
        "write-through" => "mutate-dry",
        "undeclared-write" => "extra-write",
        _ => bail!("unknown fault: {mode}"),
    }))
}

const TERMINALS: [&str; 7] = [
    "process-failure",
    "response-invalid",
    "operation-error",
    "output-limit",
    "timeout",
    "dry-run-mutation",
    "extra-write",
];
fn terminal(report: &V, expected: &str) -> bool {
    let failed = |id: &str, detail: &str| {
        report["checks"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|c| c["state"] == "fail" && c["id"] == id && c["detail"] == detail)
        })
    };
    let handshake = |verdict: &str, detail: &str| {
        report["verdict"] == verdict && failed("describe.handshake", detail)
    };
    match expected {
        "ok" => report["verdict"] == "pass",
        "process-failure" => handshake("process", "crash"),
        "response-invalid" => handshake("protocol", "not-json"),
        "operation-error" => handshake("feature", "operation-failed"),
        "output-limit" => handshake("process", "output-limit"),
        "timeout" => handshake("process", "deadline"),
        "dry-run-mutation" => {
            failed("generate.dry-run-plan", "operation-failed")
                || failed("generate.dry-run-plan", "crash")
        }
        "extra-write" => {
            report["verdict"] == "feature" && failed("generate.apply-plan", "undeclared")
        }
        _ => false,
    }
}
fn lifecycle(lanes: &[Lane], tmp: &Path) -> Result<V> {
    let recipes = corpus("lifecycle")?
        .into_iter()
        .map(|name| document(&format!("{CORPUS}/lifecycle/{name}")))
        .collect::<Result<Vec<_>>>()?;
    let (mut pairs, mut hostile, mut file) = (0, 0, 0);
    let controls = tmp.join("controls");
    let control = ("control", control(&controls)?);
    let file_only = file_control(&controls)?;
    for (lang, argv) in lanes.iter().chain([&control]) {
        for recipe in &recipes {
            let case = string(&recipe["case"])?;
            let mode = string(&recipe["adapterMode"])?;
            let mut cmd = argv.clone();
            let profile = if recipe["adapter"] == "file-only" {
                if *lang != "control" {
                    continue;
                }
                cmd.clone_from(&file_only);
                file += 1;
                "default"
            } else {
                if let Some(inject) = fault(mode)? {
                    cmd.extend(args(&["--lekalo-fault", inject]));
                    hostile += 1;
                }
                "strict"
            };
            trace(&format!("lifecycle {lang}/{case}"));
            let out = battery(
                &cmd,
                profile,
                "json",
                1,
                if mode == "slow" { 3000 } else { 10000 },
            )?;
            let report = parse_report(&out)?;
            let expected = recipe["expectedByLane"][*lang]
                .as_str()
                .unwrap_or(string(&recipe["expectedTerminal"])?);
            ensure!(
                terminal(&report, expected),
                "lifecycle-terminal: {lang}/{case} expected {expected}, received {} {}",
                report["verdict"],
                tail(&out.stderr)
            );
            pairs += 1;
        }
    }
    let count = lanes.len() + 1;
    let expected = (recipes.len() - 1) * count + 1;
    let injected = recipes
        .iter()
        .filter(|r| r["adapter"] != "file-only" && r["adapterMode"] != "cooperative")
        .count();
    ensure!(
        file == 1 && pairs == expected && hostile == injected * count,
        "lifecycle-accounting: {pairs}/{expected}"
    );
    let missing = [tmp
        .join(format!("missing{}", env::consts::EXE_SUFFIX))
        .to_string_lossy()
        .into_owned()];
    // Discovery can reject an absent source before a report exists.
    // Only this deliberate negative control may use the host diagnostic.
    let absent = battery(&missing, "strict", "json", 1, 5000)?;
    let broken = match parse_report(&absent) {
        Ok(report) => {
            ensure!(report["verdict"] != "pass", "missing adapter passed");
            report
        }
        Err(_)
            if !absent.status.success()
                && [&absent.stdout, &absent.stderr].iter().any(|bytes| {
                    String::from_utf8_lossy(bytes).contains("adapter.source-unavailable")
                }) =>
        {
            V::Null
        }
        Err(error) => return Err(error.context("absent adapter control")),
    };
    let setup = json!({"verdict":"feature","checks":[{"id":"describe.negotiation","class":"feature","state":"fail","detail":"setup"}]});
    for term in TERMINALS {
        ensure!(
            (term == "process-failure" || !terminal(&broken, term)) && !terminal(&setup, term),
            "lifecycle-negative-control: {term}"
        );
    }
    Ok(
        json!({"pairs":pairs,"expectedPairs":expected,"hostile":hostile,"cooperative":pairs-hostile-file,"fileLegs":file,"recipes":recipes.len(),"lanes":count,"negativeControls":2}),
    )
}
pub fn run(opts: &[&str]) -> Result<V> {
    let mut langs = select(option(opts, "--language", "all")?, &ALL)?;
    host()?;
    let tmp = tempfile::tempdir()?;
    let mut totals = json!({});
    for lang in &langs {
        totals[*lang] = runner(lang, tmp.path())?;
    }
    let lanes = langs
        .iter()
        .map(|lang| Ok((*lang, adapter(lang, tmp.path())?)))
        .collect::<Result<Vec<_>>>()?;
    let mut lifecycle = lifecycle(&lanes, tmp.path())?;
    let mut oracle = oracle::Inventory::load()?;
    let dir = tempfile::tempdir()?;
    exchange::verify(&lanes, dir.path(), &mut lifecycle, &mut oracle)?;
    let transport = exchange::transport(&lanes, dir.path())?;
    let result = oracle.verify()?;
    langs.sort();
    Ok(
        json!({"languages":langs,"totals":totals,"lifecycle":lifecycle,"transport":transport,"oracle":result}),
    )
}
fn inc(counts: &mut V, key: &str) {
    counts[key] = json!(counts[key].as_u64().unwrap_or(0) + 1);
}
