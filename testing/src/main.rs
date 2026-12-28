//! Package CI helpers. The caller selects the host and the working directory.
mod contract;
mod stage;

use anyhow::{bail, ensure, Context, Result};
use serde::de::DeserializeOwned;
use std::{env, fs, path::Path};

fn read<T: DeserializeOwned>(path: impl AsRef<Path>) -> Result<T> {
    let path = path.as_ref();
    serde_json::from_slice(&fs::read(path).with_context(|| path.display().to_string())?)
        .with_context(|| format!("invalid JSON in {}", path.display()))
}

fn relative(value: &str) -> Result<()> {
    ensure!(
        !value.contains(['\\', ':', '\n', '\r', '\0'])
            && value.split('/').all(|c| !matches!(c, "" | "." | "..")),
        "invalid relative path {value:?}"
    );
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["contract"] => contract::run(),
        ["stage"] => stage::run(),
        ["expressions"] => stage::expressions(),
        _ => bail!("expected contract, stage or expressions"),
    }
}
