//! Keep shared SDK tooling independent of the JavaScript toolchain.
use super::*;
use std::io::Read;
use std::process::Command;

fn javascript_home(path: &str) -> bool {
    path == "tests/tree-sitter-runtime.test.cjs"
        || [
            "sdk/typescript/",
            "sdk/templates/typescript/",
            "sdk/runtime-v1/node/",
            "runtime/tree-sitter/",
        ]
        .iter()
        .any(|dir| path.starts_with(dir))
}

fn javascript_name(name: &str) -> bool {
    matches!(
        name,
        "package.json"
            | "package-lock.json"
            | "npm-shrinkwrap.json"
            | "yarn.lock"
            | "pnpm-lock.yaml"
            | "pnpm-workspace.yaml"
            | "bun.lock"
            | "bun.lockb"
            | "deno.json"
            | "deno.jsonc"
            | "deno.lock"
            | "jsconfig.json"
            | "tsconfig.json"
    ) || matches!(
        name.rsplit_once('.').map(|(_, ext)| ext),
        Some("js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts")
    )
}

fn node_script(header: &[u8]) -> bool {
    let line = header.split(|b| *b == b'\n').next().unwrap_or_default();
    let line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
    line.strip_prefix(b"#!").is_some_and(|command| {
        command.split(u8::is_ascii_whitespace).any(|word| {
            matches!(
                word.rsplit(|b| *b == b'/').next(),
                Some(b"node" | b"nodejs" | b"bun" | b"deno")
            )
        })
    })
}

pub fn check() -> Result<V> {
    let tracked = process::checked(Command::new("git").args(["ls-files", "-z"]))?;
    ensure!(!tracked.is_empty(), "source-policy: empty Git index");
    let mut violations = Vec::new();
    for path in tracked.split_terminator('\0') {
        let lower = path.to_ascii_lowercase();
        if lower.split('/').any(|part| part == "node_modules") {
            violations.push(path);
            continue;
        }
        if javascript_home(path) {
            continue;
        }
        let name = lower.rsplit('/').next().unwrap();
        if javascript_name(name) {
            violations.push(path);
            continue;
        }
        // Check extensionless launchers too, without reading entire fixtures.
        let mut header = [0; 256];
        ensure!(
            fs::symlink_metadata(path)?.is_file(),
            "source-policy: expected a regular file at {path}"
        );
        let len = fs::File::open(path)?.read(&mut header)?;
        if node_script(&header[..len]) {
            violations.push(path);
        }
    }
    ensure!(
        violations.is_empty(),
        "source-policy: misplaced JavaScript or TypeScript files: {}",
        violations.join(", ")
    );
    Ok(json!({"files":tracked.split_terminator('\0').count()}))
}
