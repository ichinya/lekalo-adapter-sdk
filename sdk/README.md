# Lekalo adapter SDKs (issue #106 & `lekalo/runtime/v1`)

## `lekalo/runtime/v1` helpers

Lightweight helpers for authoring external runtimes and services on the
`lekalo/runtime/v1` process protocol live under [`sdk/runtime-v1/`](runtime-v1/README.md):

| Helper | Language | Root |
| --- | --- | --- |
| Node ESM (`serveRuntime`) | Node ≥ 24 (zero-dep) | [`sdk/runtime-v1/node`](runtime-v1/node/) |
| Python (`lekalo_runtime_v1`) | Python ≥ 3.10 (stdlib only) | [`sdk/runtime-v1/python`](runtime-v1/python/) |
| PHP (`Lekalo\RuntimeV1`) | PHP ≥ 8.3 (zero-dep) | [`sdk/runtime-v1/php`](runtime-v1/php/) |
| Rust (`lekalo-runtime-v1`) | Rust ≥ 1.89 (`serde`, `serde_json`) | [`sdk/runtime-v1/rust`](runtime-v1/rust/) |

## Legacy `lekalo.target/v1` adapter SDKs (issue #106)

Four optional, independently packaged SDKs over the canonical
`lekalo.target/v1` JSON wire contracts, plus one shared vector corpus:

| Package | Language | Root |
| --- | --- | --- |
| `lekalo-adapter-sdk-rust` | Rust 1.89+ (MSRV) | [`sdk/rust`](rust/) |
| `@lekalo/adapter-sdk` | TypeScript (Node ≥ 24) | [`sdk/typescript`](typescript/) |
| `lekalo-adapter-sdk-go` | Go 1.23+ | [`sdk/go`](go/) |
| `lekalo/adapter-sdk-php` | PHP 8.3+ | [`sdk/php`](php/) |

SDK adoption never affects executable eligibility, host policy, protocol
semantics, or conformance verdicts. The standalone
[Rust control](../tests/fixtures/target-protocol/fake-adapter/main.rs)
implements the wire protocol independently and passes the same strict host
battery as the SDK references. The
[file transport control](../tests/fixtures/target-protocol/fake-adapter/file-only.rs)
checks that the host sends the handshake over stdin and later requests
through `--lekalo-request-file`.

## Layout

- `schema-inputs.json` — the reviewed generator configuration: ordered
  local inputs, per-version operation vocabulary, package identities,
  toolchain pins, and the semantic-coverage obligations.
- `capability-definitions.json` — the generated export of the reviewed
  embedded capability table (never a second registry).
- `<language>/generated/` — generator-owned protocol/capability/
  diagnostic vocabulary and the exact-version compatibility matrix.
- `<language>/compatibility.json` — the emitted descriptor validated by
  `contracts/adapter-sdk-compatibility.schema.v0.8.0.json`.
- `<language>/generation.json` — the reproducibility record validated by
  `contracts/adapter-sdk-generation.schema.v0.8.1.json`.
- `templates/<language>/{reference,scan,generate,verify}/` — minimal
  public-author projects; the reference implements the complete strict
  base surface, the examples are capability-limited.
- `spec.md` — the language-neutral decode/build/write contract and its
  shared vector semantics.

## Commands

Run from the checkout root. The generation record uses the SDK-owned 0.8.1
schema to identify the Rust generator, its entry point and locked dependencies.
The original host schema 0.8.0 stays pinned for historical records. The
compatibility descriptor and target protocol versions are unchanged.

```sh
cargo run --quiet --locked --manifest-path scripts/Cargo.toml -- protocol-inputs
cargo run --quiet --locked --manifest-path scripts/Cargo.toml -- fixtures --check
cargo run --quiet --locked --manifest-path scripts/Cargo.toml -- generate --check
cargo run --quiet --locked --manifest-path scripts/Cargo.toml -- generate --write --language all
cargo run --quiet --locked --manifest-path scripts/Cargo.toml -- contracts
cargo run --quiet --locked --manifest-path scripts/Cargo.toml -- vectors --language all
cargo run --quiet --locked --manifest-path scripts/Cargo.toml -- conformance --language rust --profile strict --repeats 3 --timeout-ms 60000
cargo run --quiet --locked --manifest-path scripts/Cargo.toml -- packages --verify
```

The generator writes only with `generate --write --language …`.
Run `fixtures --write` separately when reviewing changes to the
[corpus recipes](../scripts/fixtures/README.md). CI checks both sets of files
without rewriting them. For the host paths see the [root guide](../README.md).

## Boundaries

- The SDK validates before it writes: a builder output that violates
  the closed contract is refused before a single stdout byte, and an
  undecodable request never becomes a fabricated success.
- SDK path/scope helpers are defense in depth; only the host's private
  view, confinement, and policy enforcement are real.
- Package versions are independent of the product version and can never
  widen the exact accepted wire set; the generated matrix and host
  conformance re-run for every declared version.
