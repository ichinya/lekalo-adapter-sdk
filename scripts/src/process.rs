//! Bound child lifetimes without a shell. File-backed output avoids pipe
//! backpressure during the full-corpus oracle exchange.
use super::*;
use std::io::{Read, Seek, Write};
use std::process::{Command, Output, Stdio};
use std::time::Duration;
use wait_timeout::ChildExt;

pub fn execute(cmd: &mut Command, input: &[u8], seconds: u64) -> Result<Output> {
    let out = tempfile::tempfile()?;
    let err = tempfile::tempfile()?;
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(out.try_clone()?)
        .stderr(err.try_clone()?)
        .spawn()
        .with_context(|| format!("launch {:?}", cmd.get_program()))?;
    let mut pipe = child.stdin.take().unwrap();
    let status = std::thread::scope(|scope| -> Result<_> {
        let writer = scope.spawn(move || pipe.write_all(input));
        let Some(status) = child.wait_timeout(Duration::from_secs(seconds))? else {
            let _ = child.kill();
            let _ = child.wait();
            bail!("timeout: {:?} after {seconds}s", cmd.get_program());
        };
        if let Err(e) = writer.join().unwrap() {
            if e.kind() != std::io::ErrorKind::BrokenPipe {
                return Err(e.into());
            }
        }
        Ok(status)
    })?;
    fn collect(mut file: fs::File) -> Result<Vec<u8>> {
        file.rewind()?;
        let mut data = vec![];
        file.take(32 * 1024 * 1024 + 1).read_to_end(&mut data)?;
        ensure!(data.len() <= 32 * 1024 * 1024, "oversized child output");
        Ok(data)
    }
    Ok(Output {
        status,
        stdout: collect(out)?,
        stderr: collect(err)?,
    })
}

pub fn success(out: &Output) -> Result<&str> {
    ensure!(
        out.status.success(),
        "{}: {} {}",
        out.status,
        tail(&out.stderr),
        tail(&out.stdout)
    );
    Ok(std::str::from_utf8(&out.stdout)?)
}
pub fn tail(bytes: &[u8]) -> String {
    String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(1200)..]).into_owned()
}
pub fn checked(cmd: &mut Command) -> Result<String> {
    let output = execute(cmd, &[], 600)?;
    Ok(success(&output)
        .with_context(|| format!("{cmd:?}"))?
        .to_owned())
}
pub fn command(argv: &[String]) -> Command {
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]);
    cmd
}
pub fn args(values: &[&str]) -> Vec<String> {
    values.iter().map(|s| s.to_string()).collect()
}
pub fn select<'a>(lang: &str, all: &[&'a str]) -> Result<Vec<&'a str>> {
    if lang == "all" {
        return Ok(all.to_vec());
    }
    ensure!(
        all.contains(&lang),
        "usage: --language {}|all",
        all.join("|")
    );
    Ok(all.iter().copied().filter(|s| *s == lang).collect())
}
pub fn option<'a>(opts: &[&'a str], name: &str, default: &'a str) -> Result<&'a str> {
    match opts.iter().position(|v| *v == name) {
        None => Ok(default),
        Some(i) => opts
            .get(i + 1)
            .copied()
            .filter(|s| !s.starts_with("--"))
            .with_context(|| format!("usage: missing {name} value")),
    }
}
pub fn host() -> Result<String> {
    env::var("LEKALO_BIN")
        .ok()
        .filter(|p| Path::new(p).is_file())
        .context("cli-missing: set LEKALO_BIN to the independently built host CLI")
}
pub fn control() -> Vec<String> {
    args(&[
        "node",
        "tests/fixtures/target-protocol/fake-adapter.mjs",
        "--lekalo-adapter-variant",
        "fluent",
    ])
}
pub fn rust_template(target: &Path, name: &str) -> Result<Vec<String>> {
    checked(
        Command::new("cargo")
            .args(["build", "--locked", "--quiet"])
            .current_dir(format!("sdk/templates/rust/{name}"))
            .env("CARGO_TARGET_DIR", target),
    )?;
    let bin = if name == "reference" {
        "sdk-reference-adapter".to_string()
    } else {
        format!("sdk-{name}-example")
    };
    let path = target
        .join("debug")
        .join(format!("{bin}{}", env::consts::EXE_SUFFIX));
    ensure!(path.is_file(), "template-build: {}", path.display());
    Ok(vec![path.to_string_lossy().into_owned()])
}
pub fn battery(
    adapter: &[String],
    profile: &str,
    report: &str,
    repeats: u32,
    timeout: u32,
) -> Result<Output> {
    execute(
        Command::new(host()?)
            .args([
                "adapter",
                "test",
                "--profile",
                profile,
                "--report",
                report,
                "--repeats",
                &repeats.to_string(),
                "--timeout-ms",
                &timeout.to_string(),
            ])
            .args(adapter),
        &[],
        600,
    )
}
pub fn parse_report(out: &Output) -> Result<V> {
    let text = std::str::from_utf8(&out.stdout)?;
    let start = text
        .find('{')
        .with_context(|| format!("missing report: {}", tail(&out.stderr)))?;
    let end = text.rfind('}').context("truncated report")?;
    ensure!(end >= start, "malformed report");
    let mut value: V = serde_json::from_str(&text[start..=end])?;
    ensure!(
        value["report"]["checks"].is_array(),
        "missing report checks"
    );
    Ok(value["report"].take())
}
