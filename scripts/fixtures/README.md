# SDK fixture recipes

Run the following from the SDK repository root.

```sh
cargo run --locked --manifest-path scripts/Cargo.toml -- fixtures --check
cargo run --locked --manifest-path scripts/Cargo.toml -- fixtures --write
cargo run --locked --manifest-path scripts/Cargo.toml -- generate --write --language all
cargo run --locked --manifest-path scripts/Cargo.toml -- contracts
```

Review changes to the recipes and the resulting files together. The check
detects extra files, missing files and byte drift. Writing never removes files.
When retiring a case remove its reviewed output and any expectation sidecar.

## Wire cases

Each JSON Lines file contains one recipe per line. `bases.json` defines
ordinary valid envelopes. `controls.json` adds starting points for variants.
A row in `valid.jsonl` or `invalid.jsonl` may use a complete `value` or a
`base` with a `patch` keyed by JSON Pointer. For example, this row checks a
missing required field without duplicating an entire envelope.

```json
{"name":"example","base":"describe-request","patch":{"/operation":{"$remove":true}},"expect":{"reason":"shape","stage":"decode"}}
```

- `$remove` deletes a field. A JSON null remains a literal null.
- `$repeat` repeats an array item `count` times and substitutes `$i` with its
  zero-based index. `$string` repeats text. These keep large boundary cases small.
- `raw` preserves spelling, duplicate keys and whitespace. `bytes` supplies hex
  for non-UTF-8 input. `depth` constructs nested objects without parsing them.
  `from` and `replace` derive lexical cases such as negative zero from a positive control.
- `expect` becomes the exact compact expectation document for an invalid case.
- `structs.jsonl` specifies field order for map, sequence and numeric-object
  controls. `states.jsonl` generates typed known and non-payload states.
  These matrices exercise nested positions independently.

## Documents and live probes

Document families keep author order and include the trailing newline.
`compact` selects single-line JSON. Semantic rows can reference named
`semantic-inputs.json` fragments using `$ref`. Upgrade rows derive the request
ID from their name and optionally override lint pins or a raw lexeme.

The future-version controls use `99.0.0` to match the checked-in admission
matrix. The corpus includes the positional, underscore-path, multibyte and
lint-evidence controls previously maintained outside the generator.
`hostile.json` is separate from the generated corpus. It provides eight
direct stdout probes for missing fields and short positional forms.
