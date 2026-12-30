# `lekalo/runtime/v1` Authoring Guide & Helpers

Lightweight, dependency-minimal helpers for authoring external Lekalo runtimes, portable rules packages, and named services on the `lekalo/runtime/v1` process protocol (pinned in [`contracts/external-runtime.schema.v1.json`](../../contracts/external-runtime.schema.v1.json)).

| Helper | Language | Dependencies | Path |
| --- | --- | --- | --- |
| Node ESM | Node.js ≥ 24 | None (zero-dep) | [`node/index.mjs`](node/index.mjs) |
| Python stdlib | Python ≥ 3.10 | None (stdlib only) | [`python/lekalo_runtime_v1.py`](python/lekalo_runtime_v1.py) |
| PHP | PHP ≥ 8.3 | None (zero-dep) | [`php/runtime_v1.php`](php/runtime_v1.php) |
| Rust crate | Rust ≥ 1.89 | `serde`, `serde_json` | [`rust/`](rust/) |

For Tree-sitter syntax runtimes, `lekalo-typescript` uses the [WebAssembly engine](../../runtime/tree-sitter/README.md), `lekalo-rust` uses the [native Rust engine](../syntax-runtime/README.md) and `lekalo-go` uses Go bindings for Tree-sitter.

## Wire contract & framing

Every invocation is a single confined request/response exchange over stdin and stdout:

1. **Stdin**: read a single UTF-8 JSON object capped at **8 MiB** (`8 * 1024 * 1024` bytes). Reject oversized payloads before decoding JSON.
2. **Closed request envelope**:
   ```json
   {
     "protocol": "lekalo/runtime/v1",
     "request_id": "sha256:<64 lowercase hex digits>",
     "operation": "describe",
     "input": {}
   }
   ```
   - `protocol` must equal `"lekalo/runtime/v1"`.
   - `request_id` must match `^sha256:[a-f0-9]{64}$`.
   - `operation` must match `^[A-Za-z0-9._/@-]{1,128}$`.
   - `input` must be a JSON object. Unknown top-level keys are rejected.
3. **Stdout**: write **exactly one** JSON object (≤ 8 MiB) and exit `0`:
   ```json
   {
     "protocol": "lekalo/runtime/v1",
     "request_id": "<echoed verbatim>",
     "result": {}
   }
   ```
4. **Fail closed**: on any invalid envelope, unsupported operation, or internal service error, write nothing to stdout, optionally log a short diagnostic to stderr (stderr is never evidence), and exit non-zero.

## Standard operations

### `describe`

Always supported by every runtime and service. Never list `"describe"` inside `operations`.

```json
{
  "id": "example-runtime",
  "version": "1.0.0",
  "rules_api": ["lekalo/contract-rules/v1"],
  "capabilities": ["http.routes/v1"],
  "operations": ["check", "target.version"]
}
```

- `id` and every token in `rules_api`, `capabilities`, and `operations` must match `^[A-Za-z0-9._/@-]{1,128}$` (unique, at most 128 items per array).
- `version` must be valid SemVer 2.0.0 and match `lekalo.package.json`.
- Component runtimes advertise `"lekalo/contract-rules/v1"` in `rules_api` and `"check"` in `operations`.
- Service-only providers may advertise `"rules_api": []`.
- `binding_apis` is strictly opt-in and omitted unless explicitly configured as a non-empty list, preserving compatibility with hosts that enforce `additionalProperties: false` on `describe`.

### `target.version`

Advertise `"target.version"` in `describe.operations` when a runtime supports component `target_version` negotiation.

- Request input: `{"version": "5.8"}`
- Response result: `{"version": "5.8", "supported": true}` (or `false`)
- Helpers support exact token lists (`["2021", "2024"]`), semver minor/patch ranges (`{"min": "5.0", "max": "5.8"}`), hybrid specs (`{"versions": ["2021", "2024"], "min": "1.75", "max": "1.91"}`), or custom callbacks (e.g. comparing against `sys.version_info` or `PHP_VERSION`).

### `check`

Component contract evaluation.

- Request input:
  ```json
  {
    "component": "api",
    "target_version": "5.8",
    "files": [{"path": "src/app.ts", "digest": "sha256:...", "content": "..."}],
    "rules": [{
      "id": "http-contracts",
      "version": "1.0.0",
      "digest": "sha256:...",
      "rules": {
        "schema": "lekalo/contract-rules/v1",
        "requires": ["http.routes/v1"],
        "bindings": {},
        "checks": [{"id": "health-route", "schema": {"type": "object"}}]
      }
    }]
  }
  ```
- Successful response result:
  ```json
  {
    "state": "complete",
    "facts": {
      "http-contracts": {
        "health-route": {"routes": [{"method": "GET", "path": "/health"}]}
      }
    }
  }
  ```
  Every selected rules package and check ID must appear exactly once.
- **Error boundary (`state: "partial"`)**: syntax errors, unsupported language constructs, or unexpected check handler exceptions return `{"state": "partial", "facts": {}}` inside a valid envelope (exiting `0`), allowing the host to report `runtime-incomplete` cleanly instead of treating the process as crashed.

### `sql.dispatch` and custom service operations

Named services advertise their operations in `describe.operations` and register handlers via the helper's `operations` map:

- **SQL providers** advertise `"sql.dispatch"` and dialect/operation capabilities shaped as `sql/v1/<dialect>/<operation>` (for example `sql/v1/sqlite/storage.compare-types`).
  - Input: `{"dialect": "sqlite", "operation": "storage.compare-types", "input": {...}}`
  - Result: either `{"value": {...}}` or `{"error": {"kind": "...", "detail": "..."}}`.
- **Other service roles**:
  - Discovery: `discovery.describe`, `discovery.inspect`
  - Requirements: `requirements.snapshot`
  - Trace: `trace.mappings`
  - Expressions: `expressions.render`
  - Attachments: `attachments.check`

## Packaging (`lekalo.package.json`)

Every Git or local package root declares `lekalo.package.json`:

### Runtime / service package

```json
{
  "schema": "lekalo/package/v1",
  "id": "example-runtime",
  "version": "1.0.0",
  "kind": "runtime",
  "files": ["main.mjs", "lekalo_runtime_v1.mjs"],
  "command": ["node", "main.mjs"]
}
```

### Portable rules package

```json
{
  "schema": "lekalo/package/v1",
  "id": "http-contracts",
  "version": "1.0.0",
  "kind": "rules",
  "rules": "rules.json",
  "files": ["rules.json"]
}
```

With `rules.json`:

```json
{
  "schema": "lekalo/contract-rules/v1",
  "requires": ["http.routes/v1"],
  "checks": [
    {
      "id": "health-route",
      "schema": {
        "type": "object",
        "required": ["routes"],
        "properties": {
          "routes": {
            "type": "array",
            "contains": {
              "type": "object",
              "required": ["method", "path"],
              "properties": {
                "method": {"const": "GET"},
                "path": {"const": "/health"}
              }
            }
          }
        }
      }
    }
  ]
}
```

## Minimal examples

### Node.js (`node/index.mjs`)

```js
import { serveRuntime, completeResult } from './index.mjs';

serveRuntime({
  id: 'example-runtime',
  version: '1.0.0',
  capabilities: ['http.routes/v1'],
  targetVersions: { min: '20.0', max: '24.0' },
  check: (input) => {
    const facts = {};
    for (const pack of input.rules) {
      facts[pack.id] = Object.fromEntries(
        pack.rules.checks.map((c) => [c.id, { routes: [] }]),
      );
    }
    return completeResult(facts);
  },
}).catch((err) => {
  process.stderr.write(`${err.code || err.message}\n`);
  process.exitCode = 1;
});
```

### Python (`python/lekalo_runtime_v1.py`)

```python
import sys
from lekalo_runtime_v1 import (
    RuntimeProtocolError,
    complete_result,
    matches_python_interpreter,
    serve_runtime,
)

def check(inp):
    facts = {
        pack["id"]: {c["id"]: {"declarations": []} for c in pack["rules"]["checks"]}
        for pack in inp["rules"]
    }
    return complete_result(facts)

try:
    serve_runtime(
        id="example-py",
        version="1.0.0",
        capabilities=["source.declarations/v1"],
        target_version=matches_python_interpreter,
        check=check,
    )
except RuntimeProtocolError as exc:
    sys.stderr.write(f"{exc.code}\n")
    sys.exit(1)
```

### PHP (`php/runtime_v1.php`)

```php
<?php
declare(strict_types=1);

require_once __DIR__ . '/runtime_v1.php';

use Lekalo\RuntimeV1\RuntimeProtocolError;
use function Lekalo\RuntimeV1\complete_result;
use function Lekalo\RuntimeV1\matches_php_runtime;
use function Lekalo\RuntimeV1\serve_runtime;

try {
    serve_runtime([
        'id' => 'example-php',
        'version' => '1.0.0',
        'capabilities' => ['http.routes/v1'],
        'target_version' => static fn(string $v): bool => matches_php_runtime($v),
        'check' => static fn(stdClass $in): array => complete_result([]),
    ]);
} catch (RuntimeProtocolError $exc) {
    fwrite(STDERR, $exc->errorCode . "\n");
    exit(1);
}
```

### Rust (`rust/`)

```rust
use lekalo_runtime_v1::{CheckResult, Runtime, TargetVersions};
use std::collections::BTreeMap;

fn main() {
    let runtime = Runtime::new("example-rs", "1.0.0")
        .capabilities(["source.declarations/v1"])
        .target_versions(TargetVersions::exact(["2021", "2024"]))
        .check(|_input| Ok(CheckResult::complete(BTreeMap::new())));

    if let Err(err) = runtime.serve() {
        eprintln!("{err}");
        std::process::exit(1);
    }
}
```

## Running the tests

- Node: `node --test sdk/runtime-v1/node/test.mjs`
- Python: `python3 -B -m unittest discover -s sdk/runtime-v1/python -p 'test_*.py' -v`
- PHP: `php sdk/runtime-v1/php/test.php`
- Rust: `cargo test --manifest-path sdk/runtime-v1/rust/Cargo.toml`
