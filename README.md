# lekalo-adapter-sdk

Optional SDKs for independently authored Lekalo adapters. The host does not link this repository or register its implementation languages.

The Go, PHP, Rust and TypeScript packages, generator, reference templates and 1,149-vector corpus live here. Their existing `lekalo.target/v1` API and versions are preserved. The newer `lekalo/runtime/v1` contract is pinned in `contracts/external-runtime.schema.v1.json`; legacy `lekalo.target/v1` SDK helpers must not be presented as an implementation of that different protocol. For authoring new `lekalo/runtime/v1` runtimes and services, use the dedicated helpers under [`sdk/runtime-v1/`](sdk/runtime-v1/README.md) or the shared Tree-sitter engines for [native Rust executables](sdk/syntax-runtime/README.md) and [WebAssembly packages](runtime/tree-sitter/README.md).

## Develop and verify

Run the repository tools from the SDK checkout root with Rust 1.91 or later.
After `cargo fetch --locked --manifest-path scripts/Cargo.toml`, the pin,
fixture, generation and schema checks can run with `CARGO_NET_OFFLINE=true`.
The language runners, host controls and packed consumers use their own toolchains.

- `cargo run --quiet --locked --manifest-path scripts/Cargo.toml -- source-policy` checks Git-tracked JavaScript, TypeScript, Node scripts and package manifests. They belong in `sdk/typescript/`, `sdk/templates/typescript/`, `sdk/runtime-v1/node/` or `runtime/tree-sitter/`. The standalone Tree-sitter test lives at `tests/tree-sitter-runtime.test.cjs`. Keep `node_modules` out of Git everywhere.
- `cargo run --quiet --locked --manifest-path scripts/Cargo.toml -- protocol-inputs` verifies six host schemas and three Rust control sources.
- `cargo run --quiet --locked --manifest-path scripts/Cargo.toml -- fixtures --check` checks the [synthetic corpus](scripts/fixtures/README.md) without writing.
- `cargo run --quiet --locked --manifest-path scripts/Cargo.toml -- generate --check` checks reproducible generation for all four legacy `lekalo.target/v1` packages.
- `node --test sdk/typescript/test/stream.mjs sdk/typescript/test/conformance.mjs tests/tree-sitter-runtime.test.cjs sdk/runtime-v1/node/test.mjs`
- `node sdk/typescript/test/vectors.mjs` runs the TypeScript codec corpus without a host checkout.
- `python3 -B -m unittest discover -s sdk/runtime-v1/python -p 'test_*.py' -v`
- `php sdk/runtime-v1/php/test.php`
- `cargo test --locked --manifest-path sdk/rust/Cargo.toml`
- `cargo test --locked --manifest-path sdk/syntax-runtime/Cargo.toml`
- `cargo test --manifest-path sdk/runtime-v1/rust/Cargo.toml`
- `cd sdk/go && go test ./...`
- `cargo run --quiet --locked --manifest-path scripts/Cargo.toml -- contracts` validates the schemas offline with Boon, checks all recorded hashes and reruns the generator in check mode.
- `cargo run --quiet --locked --manifest-path scripts/Cargo.toml -- packages --verify --language typescript` verifies a detached packed consumer. `--language all` additionally requires Rust, Go and PHP >=8.3.

Host integration takes independently built executables, never imports host sources or builds a presumed sibling checkout:

```sh
LEKALO_BIN=/absolute/path/lekalo LEKALO_SDK_ORACLE=/absolute/path/adapter-sdk-oracle cargo run --quiet --locked --manifest-path scripts/Cargo.toml -- vectors --language all
LEKALO_BIN=/absolute/path/lekalo cargo run --quiet --locked --manifest-path scripts/Cargo.toml -- conformance --language all
```

`protocol-inputs.lock.json` records the exact host commit and hashes of the public schemas and handwritten test controls. Update those pins deliberately when adopting a host contract change.

`vectors` and `conformance` build the [Rust controls](tests/fixtures/target-protocol/fake-adapter/) in temporary directories using the fixture's own Cargo lockfile. The controls link neither the SDKs nor the host. For offline runs, also fetch the fixture dependencies with `cargo fetch --locked --manifest-path tests/fixtures/target-protocol/fake-adapter/Cargo.toml` and provision the selected language tools. Only the TypeScript lane of these commands requires Node.js.

See [SDK guide](sdk/README.md), [specification](sdk/spec.md) and [generation inputs](sdk/schema-inputs.json).

## Package integration tests

In a package checkout set `LEKALO_BIN` to an absolute CLI path. Install the
package executable on PATH if its manifest selects a native command. Run

```sh
cargo run --locked --manifest-path ../lekalo-adapter-sdk/testing/Cargo.toml -- contract
```

The runner reads `test/portable-contract.json`. Component fixtures exercise
a successful check, a failed rule and offline lock replay. Optional `cases`
assert specific diagnostics or exported facts. The `incompatible` list names
earlier runtime revisions which must fail to lock without changing the last
accepted lock. Discovery fixtures map manifest names to the expected
project detection basis.

The package-contract and stage-host-tests actions use this Rust tool.
The staging step installs the candidate's declared fixtures and selects tracked
Rust tests and examples from the pinned host's `tests/host/<package-id>/crates/`.
It registers those tests in the disposable checkout only. A matching file from
an older candidate must have identical bytes.
The host checkout supplies the contract gates. The candidate package supplies
its own test helpers in `host-tests/` and declares them in `host-test-paths.json`.
The TypeScript documentation replay includes its Git and Markdown helpers.
The Laravel Worklog suite checks the current host contracts and staged PHP tests.
Both packages run AI lint through the pinned host's Rust protocol-schema-tool.
Set the action input `node` to `'true'` for packages that execute JavaScript.
The expression-conformance action runs all three languages by default.
Its native profile (`node: 'false'`) executes the Go and PHP programs.
