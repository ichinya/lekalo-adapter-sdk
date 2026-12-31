# Native syntax runtime

A package supplies one compiled Tree-sitter language and its own embedded
`runtime/grammar.json`. The grammar specifies the package ID, version,
target versions, one query binding API and one grammar with its file
extensions and declaration query. The engine serves a single
`lekalo/runtime/v1` request over stdin and stdout.

The package owns its grammar dependency, query policy and process tests.
The shared engine implements `describe`, `target.version` and `check`, including
the source and capture limits. It uses no JavaScript engine or WebAssembly
loader. The implementation was extracted from `lekalo-rust` at
`7c4e99c04c125b80c14e686e4c2035d0eecb193a`.
