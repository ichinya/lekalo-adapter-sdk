//! Deterministic SDK projections and standalone adapters. No target toolchain
//! is needed to regenerate or compare the checked-in bytes.
use super::*;
use regex::{Captures, Regex};
use std::collections::{BTreeMap, BTreeSet};

pub const SOURCE: &str = "scripts/src/generate.rs";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const CONFIG: &str = "sdk/schema-inputs.json";
type Files = BTreeMap<String, String>;

fn sorted(value: &V) -> Result<Vec<&str>> {
    let mut v = list(value)?
        .iter()
        .map(string)
        .collect::<Result<Vec<_>>>()?;
    v.sort();
    Ok(v)
}
fn verify_schema(v: &str, s: &V, ops: &V) -> Result<()> {
    ensure!(
        s["$schema"] == "https://json-schema.org/draft/2020-12/schema",
        "schema-draft: {v}"
    );
    ensure!(
        s["$id"] == format!("https://dev.lekalo/target-protocol.schema.v{v}.json"),
        "schema-id: {v}"
    );
    let defs = &s["$defs"];
    let envelopes = [
        (
            "request",
            "operation project_root protocol protocol_version request_id",
            "dry_run ir_path limits native_request plan_id profile profile_capabilities profile_digest target",
        ),
        ("response", "evidence operation protocol protocol_version request_id status", "capabilities error progress result writes"),
    ];
    for (name, required, optional) in envelopes {
        let def = &defs[format!("{name}Envelope")];
        ensure!(
            def["additionalProperties"] == false,
            "envelope-shape: {v}/{name}"
        );
        let required = required.split_whitespace().collect::<Vec<_>>();
        ensure!(
            sorted(&def["required"])? == required,
            "envelope-required: {v}/{name}"
        );
        let mut fields = required;
        fields.extend(optional.split_whitespace());
        if name == "request" && v == "0.6.4" {
            fields.push("lint_request");
        }
        fields.sort();
        let mut names = def["properties"]
            .as_object()
            .context("missing properties")?
            .keys()
            .collect::<Vec<_>>();
        names.sort();
        ensure!(fields == names, "envelope-members: {v}/{name}");
    }
    ensure!(
        sorted(&defs["operation"]["enum"])? == sorted(ops)?,
        "operation-vocabulary: {v}"
    );
    let pin = &defs["protocolVersion"];
    ensure!(
        if pin["enum"].is_array() {
            pin["enum"] == json!([v])
        } else {
            pin["const"] == v
        },
        "schema-version-pin: {v}"
    );
    if let Some(states) = defs["supportState"]["enum"].as_array() {
        for state in ["full", "partial", "unknown", "unsupported"] {
            ensure!(
                states.iter().any(|s| s == state),
                "enum-spelling: {v}/{state}"
            );
        }
    }
    Ok(())
}

fn vectors(config: &V) -> Result<Vec<V>> {
    let mut rows = Vec::new();
    for family in list(&config["testVectorFamilies"])? {
        let dirs = match string(family)? {
            "codec" => "valid invalid",
            d @ ("canonical" | "security" | "semantic" | "upgrade") => d,
            _ => bail!("corpus-family: {family}"),
        };
        for dir in dirs.split_whitespace() {
            for name in names(&format!("{CORPUS}/{dir}"))? {
                if name.ends_with(".json") && !name.ends_with(".expect.json") {
                    let path = format!("{dir}/{name}");
                    // Compatibility v0.8.0 fingerprints the decoded text, including U+FFFD
                    // for the malformed UTF-8 control. The oracle still receives raw bytes.
                    let bytes = fs::read(format!("{CORPUS}/{path}"))?;
                    rows.push(json!({"path":path,"family":family,"digest":sha(String::from_utf8_lossy(&bytes).as_bytes())}));
                }
            }
        }
    }
    ensure!(!rows.is_empty(), "corpus-empty: {CORPUS}");
    Ok(rows)
}

fn project(data: &V, keys: &[&str]) -> Result<V> {
    let mut rows = vec![];
    for entry in list(&data["entries"])? {
        let mut row = json!({});
        for key in keys {
            row[*key] = json!(string(&entry[*key])?);
        }
        rows.push(row);
    }
    rows.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    ensure!(!rows.is_empty(), "empty entries in {}", data["identity"]);
    Ok(V::Array(rows))
}

struct Model {
    config: V,
    descriptor: V,
    inputs: Vec<V>,
    diagnostics: V,
    matrix: V,
}
impl Model {
    fn load() -> Result<Self> {
        let config = document(CONFIG)?;
        ensure!(
            config["schemaVersion"] == "lekalo/adapter-sdk-inputs/v0.8.0",
            "inputs-identity: {CONFIG}"
        );
        let versions = sorted(&config["protocolVersions"])?;
        ensure!(!versions.is_empty(), "operations-missing: {CONFIG}");
        let mut inputs = list(&config["inputs"])?.to_vec();
        let mut registry = V::Null;
        let mut registry_hash = String::new();
        let mut caps = V::Null;
        let mut schemas = BTreeMap::new();
        for input in &mut inputs {
            let path = local(string(&input["path"])?)?;
            let data = document(path)?;
            let hash = digest(path)?;
            match string(&input["role"])? {
                "protocol-schema" => {
                    let version = versions
                        .iter()
                        .find(|v| path.ends_with(&format!(".v{v}.json")))
                        .context("unconfigured schema")?;
                    verify_schema(version, &data, &config["operations"][*version])?;
                    schemas.insert(
                        *version,
                        json!({"identity":format!("dev.lekalo.target-protocol@{version}"),"wire":format!("lekalo/target-protocol/v{version}"),"digest":hash}),
                    );
                }
                "diagnostic-registry" => {
                    registry = data;
                    registry_hash = hash.clone();
                }
                "capability-definitions" => caps = data,
                other => bail!("input-role: {other}"),
            }
            input["digest"] = json!(hash);
        }
        ensure!(
            versions.len() == schemas.len(),
            "schema-missing: {versions:?}"
        );
        ensure!(
            registry["closed"] == true
                && registry["identity"] == "dev.lekalo.diagnostic-registry@0.6.4",
            "registry-pin: {}",
            registry["identity"]
        );
        let diagnostics = project(&registry, &["code", "id"])?;
        ensure!(
            caps["identity"] == "dev.lekalo.target-capabilities@0.6.4",
            "capabilities-pin: {}",
            caps["identity"]
        );
        let entries = project(&caps, &["definitionVersion", "domain", "id"])?;
        ensure!(
            caps["entriesDigest"] == sha(canonical(&entries)),
            "capabilities-digest: entriesDigest"
        );
        ensure!(
            !list(&config["irVersions"])?.is_empty(),
            "missing IR versions"
        );
        let mut matrix = vec![];
        let mut operations = vec![];
        let token = &config["wireToken"];
        for v in &versions {
            let ops = &config["operations"][*v];
            operations.push(json!({"operations":ops,"protocolVersion":v}));
            matrix.push(json!({"admitted":true,"irVersions":config["irVersions"],"operations":ops,"protocolVersion":v,"wireToken":token}));
        }
        for v in ["0.3.1", "99.0.0", "1.0.0"] {
            matrix.push(
                json!({"admitted":false,"protocolVersion":v,"reason":"version","wireToken":token}),
            );
        }
        matrix.push(json!({
            "admitted": false, "protocolVersion": "0.6.4", "reason": "token",
            "wireToken": "lekalo.target/v0"
        }));
        for (operation, version, reason) in [
            ("lint", "0.6.4", None),
            ("lint", "0.3.2", Some("lint-request")),
            ("plan-native", "0.3.2", Some("native-request")),
            ("transpile", "0.6.4", Some("operation")),
        ] {
            let mut row = json!({
                "admitted": reason.is_none(), "operation": operation,
                "protocolVersion": version, "wireToken": token
            });
            if let Some(reason) = reason {
                row["reason"] = json!(reason);
            }
            matrix.push(row);
        }
        let descriptor = json!({
            "capabilityDefinitions": {
                "entries": entries, "entriesDigest": caps["entriesDigest"], "identity": caps["identity"]
            },
            "diagnosticRegistry": {
                "digest": registry_hash, "identity": registry["identity"], "version": registry["registry_version"]
            },
            "hostPolicy": {
                "confinementRequired": true, "networkDisabled": true,
                "readOnlyDefault": true, "shellAllowed": false
            },
            "identity": "dev.lekalo.adapter-sdk-compatibility@0.8.0",
            "irVersions": config["irVersions"], "operations": operations,
            "protocolVersions": versions, "schemas": schemas.into_values().collect::<Vec<_>>(),
            "schemaVersion": "lekalo/adapter-sdk-compatibility/v0.8.0",
            "testVectors": vectors(&config)?, "wireToken": token
        });
        inputs.push(json!({"digest":digest(CONFIG)?,"path":CONFIG,"role":"generator-config"}));
        for path in [
            "scripts/src/main.rs",
            "scripts/Cargo.toml",
            "scripts/Cargo.lock",
        ] {
            inputs.push(json!({"digest": digest(path)?, "path": path, "role": "generator-source"}));
        }
        Ok(Self {
            config,
            descriptor,
            inputs,
            diagnostics,
            matrix: V::Array(matrix),
        })
    }
}

fn php(value: &V) -> String {
    match value {
        V::String(s) => format!("'{}'", s.replace('\'', "\\'")),
        V::Array(a) => format!("[{}]", a.iter().map(php).collect::<Vec<_>>().join(",")),
        V::Object(o) => {
            let mut keys = o.keys().collect::<Vec<_>>();
            keys.sort();
            format!(
                "[{}]",
                keys.iter()
                    .map(|k| format!("{} => {}", php(&json!(k)), php(&o[*k])))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
        _ => value.to_string(),
    }
}
fn array(v: &V) -> String {
    v.as_array()
        .unwrap()
        .iter()
        .map(V::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}
fn opt(v: &V, rust: bool) -> String {
    match (v.is_null(), rust) {
        (true, true) => "None".into(),
        (true, false) => "nil".into(),
        (false, true) => format!("Some({v})"),
        (false, false) => format!("&[]string{{{v}}}[0]"),
    }
}
fn bounds() -> V {
    json!({
        "MAX_REQUEST_BYTES": 1_048_576,
        "DEFAULT_TIMEOUT_MS": 600_000,
        "DEFAULT_MAX_OUTPUT_BYTES": 8_388_608,
        "MAX_STDERR_BYTES": 65_536,
        "MAX_PLAN_ENTRIES": 10_000,
        "MAX_IR_VERSIONS": 8,
        "MAX_DECLARED_CAPABILITIES": 64,
        "MAX_SCOPES": 64,
        "MAX_CONSTRAINT_VALUE": 1_073_741_824,
        "LIMITS_TIMEOUT_MIN": 1,
        "LIMITS_TIMEOUT_MAX": 3_600_000,
        "LIMITS_OUTPUT_MIN": 1,
        "LIMITS_OUTPUT_MAX": 1_073_741_824,
        "ERROR_CODE_MAX": 128,
        "ERROR_MESSAGE_MAX": 256,
        "ERROR_DETAILS_MAX": 16,
        "ERROR_DETAIL_MAX": 128,
        "PROGRESS_STEPS_MAX": 256,
        "PROGRESS_TEXT_MAX": 128,
        "SCAN_ENTRIES_MAX": 10_000,
        "FINDINGS_MAX": 10_000,
        "BINDINGS_MAX": 4_096,
        "REFERENCES_MAX": 8,
        "PROTOCOL_VERSIONS_MAX": 8,
        "OPERATIONS_MAX_BASE": 9,
        "OPERATIONS_MAX_LINT": 10,
        "TRANSPORTS_MAX": 2,
        "TARGETS_MAX": 64,
        "PROFILES_MAX": 64,
        "TOKEN_MAX": 64,
        "DETAIL_TOKEN_MAX": 128,
        "CAPABILITY_ID_MAX": 128,
        "PATH_MAX": 512,
        "SEGMENT_MAX": 64,
    })
}
fn enums() -> V {
    json!({
        "responseStatus": ["ok", "error"],
        "transport": ["stdin", "file"],
        "supportState": ["full", "partial", "unsupported", "unknown"],
        "writeAction": ["create", "replace", "delete"],
        "progressState": ["started", "done", "failed"],
        "errorClass": ["conflict", "infrastructure", "invalid", "unsupported"],
        "scanEntryReferenceRole": ["call", "create", "delete", "emit", "read", "reference", "update"],
        "scanEntryConfidence": ["exact", "high", "low", "medium", "unknown"],
        "nativeChangeKind": ["added", "deleted", "modified", "renamed"],
        "nativePlanKind": ["native-plan"],
        "nativeCompleteness": ["complete", "incomplete", "unknown"],
        "nativeRunEligibility": ["blocked", "plan-only", "runnable"],
    })
}

fn render_table(lang: &str, table: &V, enumeration: bool) -> String {
    if lang == "php" {
        return php(table);
    }
    table
        .as_object()
        .unwrap()
        .iter()
        .map(|(key, v)| match (lang, enumeration) {
            ("go", false) => format!("\t{key} = {v}"),
            ("rust", false) => format!("    pub const {key}: u64 = {v};"),
            (_, false) => format!("  {key}: {v},"),
            ("go", true) => format!("\t\"{key}\": {{{}}},", array(v)),
            ("rust", true) => format!(
                "    pub const {}: &[&str] = &[{}];",
                key.to_uppercase(),
                array(v)
            ),
            (_, true) => format!("  {key}: Object.freeze({v}),"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn rows(lang: &str, kind: &str, data: &V) -> String {
    match lang {
        "php" => return php(data),
        "typescript" => return canonical(data),
        _ => (),
    }
    let rust = lang == "rust";
    data.as_array()
        .unwrap()
        .iter()
        .map(|row| {
            let id = &row["id"];
            let code = &row["code"];
            let version = &row["definitionVersion"];
            let domain = &row["domain"];
            match (kind, rust) {
                ("capabilities", true) => format!("    CapabilityDefinition {{ definition_version: {version}, domain: {domain}, id: {id} }},"),
                ("capabilities", false) => format!("\t{{DefinitionVersion: {version}, Domain: {domain}, ID: {id}}},"),
                ("diagnostics", true) => format!("    ({id}, {code}),"),
                ("diagnostics", false) => format!("\t{{Code: {code}, ID: {id}}},"),
                _ => {
                    let a = &row["admitted"];
                    let o = opt(&row["operation"], rust);
                    let p = &row["protocolVersion"];
                    let r = opt(&row["reason"], rust);
                    let w = opt(&row["wireToken"], rust);
                    if rust {
                        format!("    CompatibilityCase {{ admitted: {a}, operation: {o}, protocol_version: {p}, reason: {r}, wire_token: {w} }},")
                    } else {
                        format!("\t{{Admitted: {a}, Operation: {o}, ProtocolVersion: {p}, Reason: {r}, WireToken: {w}}},")
                    }
                }
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

impl Model {
    fn module(&self, lang: &str, kind: &str) -> Result<String> {
        let d = &self.descriptor;
        let token = &d["wireToken"];
        let cap = &d["capabilityDefinitions"];
        let cap_id = &cap["identity"];
        let cap_hash = &cap["entriesDigest"];
        let reg_id = &d["diagnosticRegistry"]["identity"];
        let reg_hash = &d["diagnosticRegistry"]["digest"];
        let bounds = render_table(lang, &bounds(), false);
        let enums = render_table(lang, &enums(), true);
        let ops = &d["operations"];
        let format_list = |v: &V| {
            if matches!(lang, "go" | "rust") {
                array(v)
            } else {
                canonical(v)
            }
        };
        let versions = format_list(&d["protocolVersions"]);
        let base = format_list(&ops[0]["operations"]);
        let latest = format_list(&list(ops)?.last().unwrap()["operations"]);
        let ir = format_list(&d["irVersions"]);
        let mut constants = vec![];
        let mut mapping = vec![];
        for row in list(ops)? {
            let v = string(&row["protocolVersion"])?;
            let key = v.replace('.', "_");
            let values = array(&row["operations"]);
            constants.push(format!(
                "#[rustfmt::skip]\npub const OPERATIONS_V{key}: &[&str] = &[{values}];"
            ));
            mapping.push(if lang == "rust" {
                format!("    VersionOperations {{ operations: OPERATIONS_V{key}, protocol_version: \"{v}\" }},")
            } else {
                format!("\t\t\"{v}\": {{{values}}},")
            });
        }
        let constants = constants.join("\n");
        let mapping = match lang {
            "php" => php(ops),
            "typescript" => canonical(ops),
            _ => mapping.join("\n"),
        };
        let rows = match kind {
            "capabilities" => rows(lang, kind, &cap["entries"]),
            "diagnostics" => rows(lang, kind, &self.diagnostics),
            "compatibility_tests" => rows(lang, kind, &self.matrix),
            _ => String::new(),
        };
        let prolog = if lang == "php" {
            "<?php\ndeclare(strict_types=1);\n\n"
        } else {
            ""
        };
        let header = format!(
            "{prolog}// GENERATED by {SOURCE} v{VERSION} — do not edit by hand.
// Generated from the pinned canonical contracts (issue #106); the
// generation record and compatibility descriptor pin exact input bytes.
// Semantic admission beyond these types stays a hand-maintained runtime
// obligation validated against the shared vector corpus.\n"
        );
        Ok(match (lang, kind) {
            ("rust", "protocol") => format!(
                r#"{header}
//! The generated wire vocabulary of the target protocol (issue #106).
//! Constants and closed shape data only: strict admission stays in the
//! hand-maintained runtime codec, validated against the shared vectors.

pub const WIRE_TOKEN: &str = {token};
#[rustfmt::skip]
pub const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &[{versions}];
#[rustfmt::skip]
pub const BASE_OPERATIONS: &[&str] = &[{base}];
#[rustfmt::skip]
pub const LATEST_OPERATIONS: &[&str] = &[{latest}];
#[rustfmt::skip]
pub const IR_VERSIONS: &[&str] = &[{ir}];
pub const REQUEST_ID_PREFIX: &str = "req-";
pub const PLAN_ID_PREFIX: &str = "plan-";

/// The semantic bounds the runtime codec enforces (mirrors of the closed
/// schema constraints; the paired host tests pin them together).
#[rustfmt::skip]
pub mod bounds {{
{bounds}
}}

/// The closed enum vocabularies (stable wire spellings).
#[rustfmt::skip]
pub mod enums {{
{enums}
}}

/// One per-version operation row of the generated compatibility matrix.
#[derive(Clone, Debug)]
#[rustfmt::skip]
pub struct VersionOperations {{
    pub operations: &'static [&'static str],
    pub protocol_version: &'static str,
}}

{constants}

#[rustfmt::skip]
pub const OPERATIONS_BY_VERSION: &[VersionOperations] = &[
{mapping}
];
"#
            ),
            ("rust", "capabilities") => format!(
                r#"{header}
/// The exported capability-definition pin (issue #106): the reviewed
/// canonical embedded table, exported for describe helpers. Never a
/// second registry: new ids arrive through a reviewed owner successor.
pub const CAPABILITY_IDENTITY: &str = {cap_id};
#[rustfmt::skip]
pub const CAPABILITY_ENTRIES_DIGEST: &str = {cap_hash};

/// One exported capability definition (id-sorted).
#[derive(Clone, Copy, Debug)]
#[rustfmt::skip]
pub struct CapabilityDefinition {{
    pub definition_version: &'static str,
    pub domain: &'static str,
    pub id: &'static str,
}}

#[rustfmt::skip]
pub const CAPABILITY_DEFINITIONS: &[CapabilityDefinition] = &[
{rows}
];
"#
            ),
            ("rust", "diagnostics") => format!(
                r#"{header}
/// The diagnostic registry pin of the generated projection (issue #106):
/// the SDK validates builders against the selected canonical registry
/// instead of becoming a second source of codes.
pub const DIAGNOSTIC_REGISTRY_IDENTITY: &str = {reg_id};
#[rustfmt::skip]
pub const DIAGNOSTIC_REGISTRY_DIGEST: &str = {reg_hash};

/// The id-sorted registry codes available to adapter builders.
#[rustfmt::skip]
pub const DIAGNOSTIC_CODES: &[(&str, &str)] = &[
{rows}
];
"#
            ),
            ("rust", "compatibility_tests") => format!(
                r#"{header}// The generated exact-version compatibility matrix (issue #106): on a
// protocol upgrade the generator re-emits this matrix and its
// accept/refuse cases together with the descriptor, so an SDK package
// version can never widen the exact accepted wire set silently.

/// One generated compatibility row: an exact-version admission or a
/// bounded refusal reason.
#[derive(Clone, Copy, Debug)]
pub struct CompatibilityCase {{
    pub admitted: bool,
    pub operation: Option<&'static str>,
    pub protocol_version: &'static str,
    pub reason: Option<&'static str>,
    pub wire_token: Option<&'static str>,
}}

#[rustfmt::skip]
pub const COMPATIBILITY_MATRIX: &[CompatibilityCase] = &[
{rows}
];
"#
            ),
            ("go", "protocol") => format!(
                r#"{header}
// Package generated carries the generated wire vocabulary of the target
// protocol (issue #106). Strict admission stays in the hand-maintained
// runtime codec, validated against the shared vector corpus.
package generated

const (
	WireToken                 = {token}
	RequestIDPrefix           = "req-"
	PlanIDPrefix              = "plan-"
{bounds}
)

var (
	SupportedProtocolVersions = []string{{{versions}}}
	BaseOperations            = []string{{{base}}}
	LatestOperations          = []string{{{latest}}}
	IRVersions                = []string{{{ir}}}
	OperationsByVersion       = map[string][]string{{
{mapping}
	}}
)

// The closed enum vocabularies (stable wire spellings).
var Enums = map[string][]string{{
{enums}
}}
"#
            ),
            ("go", "capabilities") => format!(
                r#"{header}
package generated

// CapabilityDefinition is one exported capability definition (id-sorted).
type CapabilityDefinition struct {{
	DefinitionVersion string `json:"definitionVersion"`
	Domain            string `json:"domain"`
	ID                string `json:"id"`
}}

const (
	CapabilityIdentity       = {cap_id}
	CapabilityEntriesDigest  = {cap_hash}
)

var CapabilityDefinitions = []CapabilityDefinition{{
{rows}
}}
"#
            ),
            ("go", "diagnostics") => format!(
                r#"{header}
package generated

const (
	DiagnosticRegistryIdentity = {reg_id}
	DiagnosticRegistryDigest   = {reg_hash}
)

// DiagnosticCode is one id-sorted registry code available to builders.
type DiagnosticCode struct {{
	Code string
	ID   string
}}

var DiagnosticCodes = []DiagnosticCode{{
{rows}
}}
"#
            ),
            ("go", "compatibility_tests") => format!(
                r#"{header}// The generated exact-version compatibility matrix (issue #106): on a
// protocol upgrade the generator re-emits this matrix and its
// accept/refuse cases together with the descriptor, so an SDK package
// version can never widen the exact accepted wire set silently.

package generated

// CompatibilityCase is one generated compatibility row.
type CompatibilityCase struct {{
	Admitted        bool
	Operation       *string
	ProtocolVersion string
	Reason          *string
	WireToken       *string
}}

var CompatibilityMatrix = []CompatibilityCase{{
{rows}
}}

"#
            ),
            ("typescript", "protocol") => format!(
                r#"{header}
export const WIRE_TOKEN = {token};
export const SUPPORTED_PROTOCOL_VERSIONS = {versions};
export const BASE_OPERATIONS = {base};
export const LATEST_OPERATIONS = {latest};
export const IR_VERSIONS = {ir};
export const REQUEST_ID_PREFIX = "req-";
export const PLAN_ID_PREFIX = "plan-";
/** The semantic bounds the runtime codec enforces. */
export const BOUNDS = Object.freeze({{
{bounds}
}});
/** The closed enum vocabularies (stable wire spellings). */
export const ENUMS = Object.freeze({{
{enums}
}});
export const OPERATIONS_BY_VERSION = {mapping};
"#
            ),
            ("typescript", "capabilities") => format!(
                r#"{header}
export const CAPABILITY_IDENTITY = {cap_id};
export const CAPABILITY_ENTRIES_DIGEST = {cap_hash};
/** The exported capability definitions, id-sorted (issue #106). */
export const CAPABILITY_DEFINITIONS = {rows};
"#
            ),
            ("typescript", "diagnostics") => format!(
                r#"{header}
export const DIAGNOSTIC_REGISTRY_IDENTITY = {reg_id};
export const DIAGNOSTIC_REGISTRY_DIGEST = {reg_hash};
/** The id-sorted registry codes available to adapter builders. */
export const DIAGNOSTIC_CODES = {rows};
"#
            ),
            ("typescript", "compatibility_tests") => format!(
                r#"{header}// The generated exact-version compatibility matrix (issue #106): on a
// protocol upgrade the generator re-emits this matrix and its
// accept/refuse cases together with the descriptor, so an SDK package
// version can never widen the exact accepted wire set silently.

export const COMPATIBILITY_MATRIX = {rows};

"#
            ),
            ("php", "protocol") => format!(
                r#"{header}
namespace Lekalo\AdapterSdk\Generated;

/** The generated wire vocabulary of the target protocol (issue #106). */
final class Protocol {{
    public const WIRE_TOKEN = {token};
    public const SUPPORTED_PROTOCOL_VERSIONS = {versions};
    public const BASE_OPERATIONS = {base};
    public const LATEST_OPERATIONS = {latest};
    public const IR_VERSIONS = {ir};
    public const REQUEST_ID_PREFIX = 'req-';
    public const PLAN_ID_PREFIX = 'plan-';
    /** The semantic bounds the runtime codec enforces. */
    public const BOUNDS = {bounds};
    /** The closed enum vocabularies (stable wire spellings). */
    public const ENUMS = {enums};
    public const OPERATIONS_BY_VERSION = {mapping};
}}
"#
            ),
            ("php", "capabilities") => format!(
                r#"{header}
namespace Lekalo\AdapterSdk\Generated;

/** The exported capability-definition pin (issue #106). */
final class Capabilities {{
    public const IDENTITY = {cap_id};
    public const ENTRIES_DIGEST = {cap_hash};
    public const DEFINITIONS = {rows};
}}
"#
            ),
            ("php", "diagnostics") => format!(
                r#"{header}
namespace Lekalo\AdapterSdk\Generated;

/** The diagnostic registry pin of the generated projection (issue #106). */
final class Diagnostics {{
    public const REGISTRY_IDENTITY = {reg_id};
    public const REGISTRY_DIGEST = {reg_hash};
    public const CODES = {rows};
}}
"#
            ),
            ("php", "compatibility_tests") => format!(
                r#"{header}// The generated exact-version compatibility matrix (issue #106): on a
// protocol upgrade the generator re-emits this matrix and its
// accept/refuse cases together with the descriptor, so an SDK package
// version can never widen the exact accepted wire set silently.

namespace Lekalo\AdapterSdk\Generated;

final class CompatibilityTests {{
    /** The generated exact-version matrix as canonical rows. */
    public const MATRIX = {rows};
}}

"#
            ),
            _ => bail!("unknown module {lang}/{kind}"),
        })
    }
}

const TS: &[&str] = &[
    "src/generated/protocol.mjs",
    "src/generated/capabilities.mjs",
    "src/generated/diagnostics.mjs",
    "src/runtime/json.mjs",
    "src/runtime/ids.mjs",
    "src/runtime/paths.mjs",
    "src/runtime/canonical.mjs",
    "src/runtime/logger.mjs",
    "src/runtime/decode.mjs",
    "src/runtime/validate.mjs",
    "src/runtime/build.mjs",
    "src/runtime/serve.mjs",
];
const PHP: &[&str] = &[
    "src/Generated/Protocol.php",
    "src/Generated/Capabilities.php",
    "src/Generated/Diagnostics.php",
    "src/Runtime/Json.php",
    "src/Runtime/Ids.php",
    "src/Runtime/Paths.php",
    "src/Runtime/Canonical.php",
    "src/Runtime/Logger.php",
    "src/Runtime/Decode.php",
    "src/Runtime/Build.php",
    "src/Runtime/Serve.php",
];

fn bundle_ts(modules: &[(&str, String)], name: &str, glue: &str) -> Result<String> {
    let export = Regex::new(r"(?m)^export ((?:async )?(?:const|function|class) )([a-zA-Z0-9_]+)")?;
    let import = Regex::new(r#"(?ms)^import .*?from "[^"]+";$"#)?;
    let local_import =
        Regex::new(r#"(?m)^import \{([^}]*)\} from "(\.[^"]+|@lekalo/adapter-sdk)";$"#)?;
    let mut imports = BTreeSet::new();
    let mut blocks = vec![];
    for (file, source) in modules
        .iter()
        .map(|(k, v)| (*k, v.as_str()))
        .chain(std::iter::once(("", glue)))
    {
        let mut exports = vec![];
        let text = export.replace_all(source, |c: &Captures| {
            exports.push(c[2].to_owned());
            format!("{}{}", &c[1], &c[2])
        });
        let text = import.replace_all(&text, |c: &Captures| {
            if file.is_empty() || c[0].contains("from \".") {
                return c[0].to_owned();
            }
            imports.insert(c[0].to_owned());
            format!("// hoisted: {}", c[0].split(" from").next().unwrap())
        });
        let text = local_import.replace_all(&text, |c: &Captures| {
            let spec = &c[2];
            let target = if file.is_empty() {
                match spec {
                    "@lekalo/adapter-sdk" => "src/index.mjs".to_string(),
                    _ => match spec.strip_prefix("../../../typescript/") {
                        Some(s) => s.to_string(),
                        None => return c[0].to_string(),
                    },
                }
            } else {
                let mut path = file.split('/').collect::<Vec<_>>();
                path.pop();
                for part in spec.split('/') {
                    match part {
                        "." => (),
                        ".." => {
                            path.pop();
                        }
                        _ => path.push(part),
                    }
                }
                path.join("/")
            };
            format!("const {{{}}} = __module({});", c[1].trim(), json!(target))
        });
        ensure!(
            !text
                .lines()
                .any(|l| l.starts_with("import ") && l.contains("from \".")),
            "bundle-import: {file}"
        );
        if file.is_empty() {
            blocks.push(format!(
                "// ---- sdk/templates/typescript/{name}/main.mjs ----\n{text}"
            ));
            continue;
        }
        ensure!(!exports.is_empty(), "bundle-exports: {file}");
        blocks.push(format!(
            "// ---- sdk/typescript/{file} ----\n__register(\"{file}\", (() => {{\n{text}\nreturn {{ {} }};\n}})());",
            exports.join(", ")
        ));
    }
    Ok(format!(
        r#"#!/usr/bin/env node
// GENERATED standalone bundle by {SOURCE} v{VERSION} — do not edit.
// Template: {name} (issue #106). Confined hosts copy exactly this
// file; it imports nothing outside the Node standard library.

let __registry = undefined;
function __register(name, moduleExports) {{
  __registry.set(name, moduleExports);
}}
function __module(name) {{
  const found = __registry.get(name);
  if (!found) throw new Error("bundle module missing: " + name);
  return found;
}}
const __exports = new Map();
__registry = __exports;
{}
{}
"#,
        imports.into_iter().collect::<Vec<_>>().join("\n"),
        blocks.join("\n")
    ))
}

fn bundle_php(modules: &[(&str, String)], name: &str, glue: &str) -> Result<String> {
    let mut out = format!(
        "<?php
// GENERATED standalone bundle by {SOURCE} v{VERSION} — do not edit.
// Template: {name} (issue #106). The confined host copies exactly
// this file; it requires nothing outside plain PHP.
declare(strict_types=1);
ini_set('display_errors', 'stderr');
ini_set('display_startup_errors', '0');

"
    );
    let use_line = Regex::new(r"(?m)^use [^;]+;$")?;
    let declaration = Regex::new(r"(?m)^declare\(strict_types=1\);\s*$")?;
    let namespace = Regex::new(r"(?m)^namespace Lekalo\\AdapterSdk(\\Generated|\\Runtime);\s*$")?;
    let blank = Regex::new(r"\n{3,}")?;
    let strip = |s: &str| {
        declaration
            .replace(s.trim_start_matches("<?php").trim_start(), "")
            .into_owned()
    };
    for (file, source) in modules {
        let s = strip(&use_line.replace_all(source, ""));
        let s = namespace.replace(&s, "");
        let s = blank.replace_all(&s, "\n\n");
        out.push_str(&format!(
            "// ---- sdk/php/{file} ----\n{}\n\n",
            s.trim_end()
        ));
    }
    let glue = strip(glue);
    let glue = blank.replace_all(&glue, "\n\n");
    let glue = use_line.replace_all(&glue, "");
    out.push_str(&format!(
        "// ---- sdk/templates/php/{name}/main.php ----\n{}\n",
        glue.trim_end()
    ));
    Ok(out)
}

fn folder(lang: &str) -> &'static str {
    match lang {
        "go" => "generated",
        "php" => "src/Generated",
        _ => "src/generated",
    }
}
impl Model {
    fn files(&self, lang: &str) -> Result<Files> {
        let mut files = Files::new();
        let mut inputs = self.inputs.clone();
        let ext = match lang {
            "go" => "go",
            "rust" => "rs",
            "php" => "php",
            _ => "mjs",
        };
        for kind in [
            "protocol",
            "capabilities",
            "diagnostics",
            "compatibility_tests",
        ] {
            let name = if lang == "php" {
                kind.split('_')
                    .map(|s| s[..1].to_uppercase() + &s[1..])
                    .collect::<String>()
            } else {
                kind.into()
            };
            files.insert(
                format!("{}/{name}.{ext}", folder(lang)),
                self.module(lang, kind)?,
            );
        }
        if matches!(lang, "typescript" | "php") {
            let mut modules = vec![];
            for &key in if lang == "php" { PHP } else { TS } {
                let path = format!("sdk/{lang}/{key}");
                let text = match files.get(key) {
                    Some(value) => value.clone(),
                    None => read(&path)?,
                };
                if lang == "typescript" || !files.contains_key(key) {
                    inputs.push(json!({"path":path,"role":"bundle-source","digest":sha(&text)}));
                }
                modules.push((key, text));
            }
            for template in ["generate", "reference", "scan", "verify"] {
                let path = format!("sdk/templates/{lang}/{template}/main.{ext}");
                let glue = read(&path)?;
                inputs.push(json!({"path":path,"role":"template-glue","digest":sha(&glue)}));
                let text = if lang == "php" {
                    bundle_php(&modules, template, &glue)?
                } else {
                    bundle_ts(&modules, template, &glue)?
                };
                files.insert(
                    format!("../templates/{lang}/{template}/adapter.{ext}"),
                    text,
                );
            }
        }
        let package = &self.config["packages"][lang];
        let mut descriptor = self.descriptor.clone();
        descriptor["language"] = json!(lang);
        descriptor["sdkPackage"] = package["name"].clone();
        descriptor["sdkVersion"] = package["version"].clone();
        files.insert("compatibility.json".into(), canonical(&descriptor));
        let outputs = files
            .iter()
            .map(|(path, data)| json!({"digest":sha(data),"path":path}))
            .collect::<Vec<_>>();
        inputs.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
        let mut coverage = list(&self.config["semanticCoverage"])?.to_vec();
        coverage.sort_by(|a, b| a["definition"].as_str().cmp(&b["definition"].as_str()));
        let record = json!({
            "compatibility": {"digest": sha(&files["compatibility.json"]), "path": "compatibility.json"},
            "generator": {"name": SOURCE, "digest": digest(SOURCE)?, "version": VERSION},
            "identity": "dev.lekalo.adapter-sdk-generation@0.8.1",
            "inputs": inputs, "language": lang, "options": self.config["options"],
            "outputs": outputs, "schemaVersion": "lekalo/adapter-sdk-generation/v0.8.1",
            "semanticCoverage": coverage, "toolchain": package["toolchain"]
        });
        files.insert("generation.json".into(), canonical(&record));
        Ok(files)
    }
}
fn unexpected(folder: &str, files: &Files, root: &str, drift: &mut Vec<String>) -> Result<()> {
    if !Path::new(folder).exists() {
        return Ok(());
    }
    for name in names(folder)? {
        let path = format!("{folder}/{name}");
        if fs::symlink_metadata(&path)?.is_dir() {
            unexpected(&path, files, root, drift)?;
        } else if path != "sdk/rust/src/generated/mod.rs"
            && !files.contains_key(&path[root.len()..])
        {
            drift.push(path);
        }
    }
    Ok(())
}

pub fn run(args: &[&str]) -> Result<V> {
    let (write, language) = match args {
        ["--check"] => (false, "all"),
        ["--write", "--language", lang] | ["--language", lang, "--write"]
            if *lang == "all" || LANGS.contains(lang) =>
        {
            (true, *lang)
        }
        _ => bail!("usage: --check or --write --language rust|typescript|go|php|all"),
    };
    let model = Model::load()?;
    let mut drift = vec![];
    let mut written = vec![];
    for lang in LANGS {
        if language != "all" && lang != language {
            continue;
        }
        let files = model.files(lang)?;
        let root = format!("sdk/{lang}/");
        unexpected(
            &format!("{root}{}", folder(lang)),
            &files,
            &root,
            &mut drift,
        )?;
        if matches!(lang, "php" | "typescript") {
            unexpected(&format!("{root}templates"), &files, &root, &mut drift)?;
        }
        for (file, text) in files {
            let path = format!("{root}{file}");
            if fs::read(&path).ok().as_deref() == Some(text.as_bytes()) {
                continue;
            }
            if write {
                write_output(Path::new(&path), text.as_bytes())?;
                written.push(path);
            } else {
                drift.push(path);
            }
        }
    }
    drift.sort();
    written.sort();
    ensure!(
        drift.is_empty(),
        "drift: regenerated bytes differ for {}",
        drift.join(", ")
    );
    Ok(if write {
        json!({"written":written})
    } else {
        json!({"check":true,"languages":LANGS})
    })
}
