The TypeScript runtime mounts this library by immutable Git revision. The JavaScript and WebAssembly parser engine and its MIT license are from the npm distribution of web-tree-sitter 0.25.10. Individual language packages own their grammars and declaration queries. The module reads only the content supplied by the host and returns partial if parsing or collection fails.

The Rust runtime uses the [native syntax engine](../../sdk/syntax-runtime/README.md). The Go runtime uses Go bindings for Tree-sitter. Neither requires Node.js.

A package can also expose service operations from its existing entry point. Pass a fourth argument to `run(config, directory, extra, service)` with an `operations` array of unique names and a `handle(operation, input)` function. The runtime advertises those names after `check` in its `describe` response and awaits the handler's result for each declared operation. The library owns `describe` and `check`. Packages using the original three arguments continue to advertise only `check`.

Optional `config` fields:
- `target_versions`: either a non-empty array of exact version tokens (for example `["2021", "2024"]`) or an object `{ min?, max?, versions? }` supporting dotted numeric semver minor/patch bounds (for example `{"min": "5.0", "max": "5.8"}`). When configured, the runtime advertises `target.version` in `describe.operations` and answers `{"version": "<requested>", "supported": true|false}`. When omitted, `describe` and operations remain unchanged.
- `binding_apis`: optional array of unique non-empty binding API identifiers. Emitted on `describe` only when non-empty, preserving strict compatibility with hosts whose `describe` schema does not accept `binding_apis`.
