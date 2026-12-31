//! Minimal typed helper crate for authoring `lekalo/runtime/v1` runtimes and services.
//!
//! Enforces the closed `lekalo/runtime/v1` stdio envelope, the 8 MiB request/response
//! cap, `sha256:` `request_id` validation and verbatim echoing, optional `target.version`
//! negotiation, and the `state: "partial"` error boundary for `check`.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::{self, Read, Write};

pub const PROTOCOL: &str = "lekalo/runtime/v1";
pub const RULES_API: &str = "lekalo/contract-rules/v1";
pub const MAX_REQUEST_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_LIST_ITEMS: usize = 128;

/// Typed protocol or configuration error. Callers should exit non-zero without writing stdout.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Error {
    pub code: &'static str,
    pub message: String,
}

impl Error {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for Error {}

/// Incoming `lekalo/runtime/v1` request envelope.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub protocol: String,
    pub request_id: String,
    pub operation: String,
    pub input: Value,
}

/// Outgoing `lekalo/runtime/v1` response envelope.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Response {
    pub protocol: String,
    pub request_id: String,
    pub result: Value,
}

/// Result returned by `operation: "describe"`.
///
/// `binding_apis` is opt-in and omitted from JSON when empty so descriptions stay
/// compatible with hosts enforcing `#[serde(deny_unknown_fields)]` on core `Description`.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Description {
    pub id: String,
    pub version: String,
    pub rules_api: Vec<String>,
    pub capabilities: Vec<String>,
    pub operations: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub binding_apis: Vec<String>,
}

/// Decoded input for `operation: "check"`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct CheckInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component: Option<String>,
    pub files: Vec<SourceFile>,
    pub rules: Vec<RulesPackage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_version: Option<String>,
}

/// One bounded UTF-8 source file sent by the host.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
pub struct SourceFile {
    pub path: String,
    pub digest: String,
    pub content: String,
}

/// One pinned portable rules package sent by the host.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct RulesPackage {
    pub id: String,
    pub version: String,
    pub digest: String,
    pub rules: RulesDocument,
}

/// Decoded `lekalo/contract-rules/v1` document.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct RulesDocument {
    pub schema: String,
    pub requires: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub bindings: BTreeMap<String, Value>,
    pub checks: Vec<RuleCheck>,
}

/// One named contract check and its Draft 2020-12 JSON Schema.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct RuleCheck {
    pub id: String,
    pub schema: Value,
}

/// Completion state for a `check` result.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum CheckState {
    Complete,
    Partial,
}

/// Result returned by `operation: "check"`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CheckResult {
    pub state: CheckState,
    pub facts: BTreeMap<String, BTreeMap<String, Value>>,
}

impl CheckResult {
    pub fn complete(facts: BTreeMap<String, BTreeMap<String, Value>>) -> Self {
        Self {
            state: CheckState::Complete,
            facts,
        }
    }

    pub fn partial() -> Self {
        Self {
            state: CheckState::Partial,
            facts: BTreeMap::new(),
        }
    }
}

/// Input for `operation: "target.version"`.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TargetVersionInput {
    pub version: String,
}

/// Result for `operation: "target.version"`.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TargetVersionResult {
    pub version: String,
    pub supported: bool,
}

/// Validates a `lekalo/runtime/v1` identifier token (`^[A-Za-z0-9._/@-]{1,128}$`).
pub fn is_valid_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._/@".contains(&b))
}

/// Validates a host-generated `request_id` (`^sha256:[a-f0-9]{64}$`).
pub fn is_valid_request_id(value: &str) -> bool {
    let Some(hex) = value.strip_prefix("sha256:") else {
        return false;
    };
    hex.len() == 64
        && hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Validates a SemVer 2.0.0 version string (`MAJOR.MINOR.PATCH[-pre][+build]`).
pub fn is_valid_semver(value: &str) -> bool {
    let (without_build, build) = match value.split_once('+') {
        Some((head, tail)) => (head, Some(tail)),
        None => (value, None),
    };
    if let Some(meta) = build {
        if meta.is_empty()
            || meta.split('.').any(|id| {
                id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        {
            return false;
        }
    }
    let (core, pre) = match without_build.split_once('-') {
        Some((head, tail)) => (head, Some(tail)),
        None => (without_build, None),
    };
    if let Some(pre) = pre {
        if pre.is_empty()
            || pre.split('.').any(|id| {
                id.is_empty()
                    || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    || (id.bytes().all(|b| b.is_ascii_digit()) && !is_numeric_segment(id))
            })
        {
            return false;
        }
    }
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3 && parts.into_iter().all(is_numeric_segment)
}

fn is_numeric_segment(segment: &str) -> bool {
    if segment.is_empty() || !segment.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    segment == "0" || !segment.starts_with('0')
}

fn parse_numeric_version(value: &str) -> Option<Vec<u64>> {
    let parts: Vec<&str> = value.split('.').collect();
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    let mut parsed = Vec::with_capacity(parts.len());
    for part in parts {
        if !is_numeric_segment(part) {
            return None;
        }
        parsed.push(part.parse::<u64>().ok()?);
    }
    Some(parsed)
}

fn pad_lower(parts: &[u64]) -> (u64, u64, u64) {
    (
        parts[0],
        parts.get(1).copied().unwrap_or(0),
        parts.get(2).copied().unwrap_or(0),
    )
}

fn pad_upper(parts: &[u64]) -> (u64, u64, u64) {
    (
        parts[0],
        parts.get(1).copied().unwrap_or(u64::MAX),
        parts.get(2).copied().unwrap_or(u64::MAX),
    )
}

/// Declarative `target.version` matcher supporting exact token lists and/or semver bounds.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TargetVersions {
    pub versions: Vec<String>,
    pub min: Option<String>,
    pub max: Option<String>,
}

impl TargetVersions {
    pub fn exact<I, S>(versions: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            versions: versions.into_iter().map(Into::into).collect(),
            min: None,
            max: None,
        }
    }

    pub fn range(min: Option<&str>, max: Option<&str>) -> Self {
        Self {
            versions: Vec::new(),
            min: min.map(ToOwned::to_owned),
            max: max.map(ToOwned::to_owned),
        }
    }

    fn compile(&self) -> Result<CompiledTargetVersions, Error> {
        if self.versions.is_empty() && self.min.is_none() && self.max.is_none() {
            return Err(Error::new(
                "config-target-versions",
                "target_versions must specify versions, min, or max",
            ));
        }
        let mut exact = BTreeSet::new();
        for token in &self.versions {
            if !is_valid_token(token) {
                return Err(Error::new(
                    "config-target-versions",
                    format!("invalid token in target_versions: {token}"),
                ));
            }
            exact.insert(token.clone());
        }
        let min = match &self.min {
            Some(v) => Some(parse_numeric_version(v).ok_or_else(|| {
                Error::new(
                    "config-target-versions",
                    format!("invalid target_versions.min: {v}"),
                )
            })?),
            None => None,
        };
        let max = match &self.max {
            Some(v) => Some(parse_numeric_version(v).ok_or_else(|| {
                Error::new(
                    "config-target-versions",
                    format!("invalid target_versions.max: {v}"),
                )
            })?),
            None => None,
        };
        if let (Some(lo), Some(hi)) = (&min, &max) {
            if pad_lower(lo) > pad_upper(hi) {
                return Err(Error::new(
                    "config-target-versions",
                    "target_versions.min exceeds target_versions.max",
                ));
            }
        }
        let require_minor = min.as_ref().is_some_and(|v| v.len() >= 2)
            || max.as_ref().is_some_and(|v| v.len() >= 2);
        Ok(CompiledTargetVersions {
            exact,
            min,
            max,
            require_minor,
        })
    }

    pub fn supports(&self, version: &str) -> Result<bool, Error> {
        Ok(self.compile()?.matches(version))
    }
}

struct CompiledTargetVersions {
    exact: BTreeSet<String>,
    min: Option<Vec<u64>>,
    max: Option<Vec<u64>>,
    require_minor: bool,
}

impl CompiledTargetVersions {
    fn matches(&self, version: &str) -> bool {
        if !is_valid_token(version) {
            return false;
        }
        if self.exact.contains(version) {
            return true;
        }
        if self.min.is_some() || self.max.is_some() {
            let Some(parsed) = parse_numeric_version(version) else {
                return false;
            };
            if self.require_minor && parsed.len() < 2 {
                return false;
            }
            let value = pad_lower(&parsed);
            if let Some(lo) = &self.min {
                if value < pad_lower(lo) {
                    return false;
                }
            }
            if let Some(hi) = &self.max {
                if value > pad_upper(hi) {
                    return false;
                }
            }
            return true;
        }
        false
    }
}

type CheckHandler = Box<dyn Fn(&CheckInput) -> Result<CheckResult, Box<dyn std::error::Error>>>;
type TargetVersionHandler = Box<dyn Fn(&str) -> bool>;
type OperationHandler = Box<dyn Fn(Value) -> Result<Value, Error>>;

enum TargetVersionPolicy {
    Spec(TargetVersions),
    Callback(TargetVersionHandler),
}

/// Configurable `lekalo/runtime/v1` runtime or service dispatcher.
pub struct Runtime {
    id: String,
    version: String,
    capabilities: Vec<String>,
    rules_api: Option<Vec<String>>,
    binding_apis: Vec<String>,
    target_version: Option<TargetVersionPolicy>,
    target_version_conflict: bool,
    check_handler: Option<CheckHandler>,
    operations: Vec<(String, OperationHandler)>,
}

impl Runtime {
    pub fn new(id: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            version: version.into(),
            capabilities: Vec::new(),
            rules_api: None,
            binding_apis: Vec::new(),
            target_version: None,
            target_version_conflict: false,
            check_handler: None,
            operations: Vec::new(),
        }
    }

    pub fn capabilities<I, S>(mut self, capabilities: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.capabilities = capabilities.into_iter().map(Into::into).collect();
        self
    }

    pub fn rules_api<I, S>(mut self, rules_api: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.rules_api = Some(rules_api.into_iter().map(Into::into).collect());
        self
    }

    /// Opt-in `binding_apis` list; omitted from `describe` when empty.
    pub fn binding_apis<I, S>(mut self, binding_apis: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.binding_apis = binding_apis.into_iter().map(Into::into).collect();
        self
    }

    pub fn target_versions(mut self, spec: TargetVersions) -> Self {
        if self.target_version.is_some() {
            self.target_version_conflict = true;
        }
        self.target_version = Some(TargetVersionPolicy::Spec(spec));
        self
    }

    pub fn target_version_fn<F>(mut self, handler: F) -> Self
    where
        F: Fn(&str) -> bool + 'static,
    {
        if self.target_version.is_some() {
            self.target_version_conflict = true;
        }
        self.target_version = Some(TargetVersionPolicy::Callback(Box::new(handler)));
        self
    }

    pub fn check<F>(mut self, handler: F) -> Self
    where
        F: Fn(&CheckInput) -> Result<CheckResult, Box<dyn std::error::Error>> + 'static,
    {
        self.check_handler = Some(Box::new(handler));
        self
    }

    pub fn operation<F>(mut self, name: impl Into<String>, handler: F) -> Self
    where
        F: Fn(Value) -> Result<Value, Error> + 'static,
    {
        self.operations.push((name.into(), Box::new(handler)));
        self
    }

    /// Validates configuration and constructs the `describe` payload.
    pub fn describe(&self) -> Result<Description, Error> {
        if !is_valid_token(&self.id) {
            return Err(Error::new("config-id", "id must be a valid runtime token"));
        }
        if !is_valid_semver(&self.version) {
            return Err(Error::new(
                "config-version",
                "version must be a valid semver string",
            ));
        }
        if self.target_version_conflict {
            return Err(Error::new(
                "config-target-version",
                "specify either target_versions or target_version_fn, not both",
            ));
        }
        if let Some(TargetVersionPolicy::Spec(spec)) = &self.target_version {
            spec.compile()?;
        }

        let capabilities = validate_token_list(&self.capabilities, "config-capabilities")?;
        let default_rules_api = if self.check_handler.is_some() {
            vec![RULES_API.to_owned()]
        } else {
            Vec::new()
        };
        let rules_api = validate_token_list(
            self.rules_api.as_deref().unwrap_or(&default_rules_api),
            "config-rules-api",
        )?;
        let binding_apis = validate_token_list(&self.binding_apis, "config-binding-apis")?;

        let mut advertised = Vec::new();
        if self.check_handler.is_some() {
            advertised.push("check".to_owned());
        }
        if self.target_version.is_some() {
            advertised.push("target.version".to_owned());
        }
        for (op_name, _) in &self.operations {
            if !is_valid_token(op_name) || op_name == "describe" {
                return Err(Error::new(
                    "config-operations",
                    format!("invalid or reserved operation name: {op_name}"),
                ));
            }
            if advertised.iter().any(|existing| existing == op_name) {
                return Err(Error::new(
                    "config-operations",
                    format!("duplicate operation registration: {op_name}"),
                ));
            }
            advertised.push(op_name.clone());
        }
        if advertised.len() > MAX_LIST_ITEMS {
            return Err(Error::new(
                "config-operations",
                format!("operations exceed {MAX_LIST_ITEMS} items"),
            ));
        }

        Ok(Description {
            id: self.id.clone(),
            version: self.version.clone(),
            rules_api,
            capabilities,
            operations: advertised,
            binding_apis,
        })
    }

    /// Validates and dispatches one decoded `lekalo/runtime/v1` request.
    pub fn handle_request(&self, request: Request) -> Result<Response, Error> {
        let description = self.describe()?;
        if request.protocol != PROTOCOL {
            return Err(Error::new(
                "protocol-unsupported",
                format!("unsupported protocol: {}", request.protocol),
            ));
        }
        if !is_valid_request_id(&request.request_id) {
            return Err(Error::new(
                "request-id-invalid",
                "request_id must match sha256:<64 lowercase hex>",
            ));
        }
        if !is_valid_token(&request.operation) {
            return Err(Error::new(
                "operation-invalid",
                "operation must be a valid token",
            ));
        }
        if !request.input.is_object() {
            return Err(Error::new("input-invalid", "input must be a JSON object"));
        }

        let result = match request.operation.as_str() {
            "describe" => serde_json::to_value(&description)
                .map_err(|err| Error::new("response-json", err.to_string()))?,
            "target.version" if self.target_version.is_some() => {
                let parsed: TargetVersionInput = serde_json::from_value(request.input)
                    .map_err(|_| Error::new("target-version-invalid", "invalid version input"))?;
                if !is_valid_token(&parsed.version) {
                    return Err(Error::new(
                        "target-version-invalid",
                        "version must be a valid token",
                    ));
                }
                let supported = match self.target_version.as_ref().unwrap() {
                    TargetVersionPolicy::Spec(spec) => spec.supports(&parsed.version)?,
                    TargetVersionPolicy::Callback(cb) => cb(&parsed.version),
                };
                serde_json::to_value(TargetVersionResult {
                    version: parsed.version,
                    supported,
                })
                .map_err(|err| Error::new("response-json", err.to_string()))?
            }
            "check" if self.check_handler.is_some() => {
                let handler = self.check_handler.as_ref().unwrap();
                let checked = match serde_json::from_value::<CheckInput>(request.input) {
                    Ok(input) => handler(&input).unwrap_or_else(|_| CheckResult::partial()),
                    Err(_) => CheckResult::partial(),
                };
                serde_json::to_value(checked)
                    .map_err(|err| Error::new("response-json", err.to_string()))?
            }
            op => {
                let Some((_, handler)) = self.operations.iter().find(|(name, _)| name == op) else {
                    return Err(Error::new(
                        "operation-unsupported",
                        format!("unsupported operation: {op}"),
                    ));
                };
                let value = handler(request.input)?;
                if !value.is_object() {
                    return Err(Error::new(
                        "result-invalid",
                        format!("operation {op} must return a JSON object"),
                    ));
                }
                value
            }
        };

        Ok(Response {
            protocol: PROTOCOL.to_owned(),
            request_id: request.request_id,
            result,
        })
    }

    /// Validates byte cap, UTF-8/JSON decoding, and dispatches one raw request.
    pub fn handle_bytes(&self, raw: &[u8]) -> Result<Response, Error> {
        if raw.len() > MAX_REQUEST_BYTES {
            return Err(Error::new(
                "request-limit",
                format!("request exceeds {MAX_REQUEST_BYTES} bytes"),
            ));
        }
        let request: Request = serde_json::from_slice(raw)
            .map_err(|err| Error::new("request-invalid", err.to_string()))?;
        self.handle_request(request)
    }

    /// Reads at most `MAX_REQUEST_BYTES` from `reader` and writes one JSON response to `writer`.
    pub fn serve_io<R: Read, W: Write>(&self, reader: R, mut writer: W) -> Result<Response, Error> {
        self.describe()?;
        let mut raw = Vec::new();
        reader
            .take((MAX_REQUEST_BYTES + 1) as u64)
            .read_to_end(&mut raw)
            .map_err(|err| Error::new("request-read", err.to_string()))?;
        let response = self.handle_bytes(&raw)?;
        let encoded = serde_json::to_vec(&response)
            .map_err(|err| Error::new("response-json", err.to_string()))?;
        if encoded.len() > MAX_REQUEST_BYTES {
            return Err(Error::new(
                "response-limit",
                format!("response exceeds {MAX_REQUEST_BYTES} bytes"),
            ));
        }
        writer
            .write_all(&encoded)
            .map_err(|err| Error::new("response-write", err.to_string()))?;
        Ok(response)
    }

    /// Serves one `lekalo/runtime/v1` exchange on process stdin/stdout.
    pub fn serve(&self) -> Result<Response, Error> {
        self.serve_io(io::stdin().lock(), io::stdout().lock())
    }
}

/// Convenience entry point for serving one `lekalo/runtime/v1` exchange on stdin/stdout.
pub fn serve(runtime: &Runtime) -> Result<Response, Error> {
    runtime.serve()
}

/// Convenience entry point for serving one `lekalo/runtime/v1` exchange over custom streams.
pub fn serve_io<R: Read, W: Write>(
    runtime: &Runtime,
    reader: R,
    writer: W,
) -> Result<Response, Error> {
    runtime.serve_io(reader, writer)
}

fn validate_token_list(values: &[String], code: &'static str) -> Result<Vec<String>, Error> {
    if values.len() > MAX_LIST_ITEMS {
        return Err(Error::new(
            code,
            format!("list exceeds {MAX_LIST_ITEMS} items"),
        ));
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(values.len());
    for item in values {
        if !is_valid_token(item) {
            return Err(Error::new(code, format!("invalid token: {item}")));
        }
        if !seen.insert(item.as_str()) {
            return Err(Error::new(code, format!("duplicate token: {item}")));
        }
        out.push(item.clone());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn valid_id() -> String {
        format!("sha256:{}", "d".repeat(64))
    }

    fn req_bytes(operation: &str, input: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "protocol": PROTOCOL,
            "request_id": valid_id(),
            "operation": operation,
            "input": input,
        }))
        .unwrap()
    }

    #[test]
    fn describe_emits_strict_default_fields_and_opt_in_binding_apis() {
        let rt = Runtime::new("example-rs", "0.2.0")
            .capabilities(["source.declarations/v1"])
            .check(|_| Ok(CheckResult::complete(BTreeMap::new())));

        let reply = rt.handle_bytes(&req_bytes("describe", json!({}))).unwrap();
        assert_eq!(reply.protocol, PROTOCOL);
        assert_eq!(reply.request_id, valid_id());
        let obj = reply.result.as_object().unwrap();
        let keys: Vec<&str> = obj.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            vec!["capabilities", "id", "operations", "rules_api", "version"]
        );
        assert_eq!(
            reply.result,
            json!({
                "id": "example-rs",
                "version": "0.2.0",
                "rules_api": [RULES_API],
                "capabilities": ["source.declarations/v1"],
                "operations": ["check"],
            })
        );

        let with_bindings = Runtime::new("example-rs", "0.2.0")
            .binding_apis(["rust.queries/v1"])
            .check(|_| Ok(CheckResult::complete(BTreeMap::new())));
        let binding_reply = with_bindings
            .handle_bytes(&req_bytes("describe", json!({})))
            .unwrap();
        assert_eq!(
            binding_reply.result["binding_apis"],
            json!(["rust.queries/v1"])
        );
    }

    #[test]
    fn service_only_runtime_defaults_rules_api_empty_and_dispatches_operations() {
        let svc = Runtime::new("example-sql", "1.0.0")
            .capabilities(["sql/v1/sqlite/storage.compare-types"])
            .operation("sql.dispatch", |input| {
                Ok(json!({"value": {"dialect": input["dialect"], "equal": [true]}}))
            });

        let desc = svc.describe().unwrap();
        assert!(desc.rules_api.is_empty());
        assert_eq!(desc.operations, vec!["sql.dispatch"]);

        let reply = svc
            .handle_bytes(&req_bytes(
                "sql.dispatch",
                json!({"dialect": "sqlite", "operation": "storage.compare-types", "input": {}}),
            ))
            .unwrap();
        assert_eq!(
            reply.result,
            json!({"value": {"dialect": "sqlite", "equal": [true]}})
        );
    }

    #[test]
    fn target_version_supports_exact_lists_ranges_and_callbacks() {
        let editions = TargetVersions::exact(["2021", "2024"]);
        assert!(editions.supports("2024").unwrap());
        assert!(!editions.supports("2018").unwrap());

        let range = TargetVersions::range(Some("1.75"), Some("1.91"));
        assert!(range.supports("1.89.0").unwrap());
        assert!(range.supports("1.91.5").unwrap());
        assert!(!range.supports("1.92").unwrap());
        assert!(!range.supports("1").unwrap());

        let rt = Runtime::new("rust-rt", "0.2.0")
            .target_versions(TargetVersions {
                versions: vec!["2021".into(), "2024".into()],
                min: Some("1.75".into()),
                max: Some("1.91".into()),
            })
            .check(|_| Ok(CheckResult::complete(BTreeMap::new())));

        assert_eq!(
            rt.describe().unwrap().operations,
            vec!["check", "target.version"]
        );
        let ok = rt
            .handle_bytes(&req_bytes("target.version", json!({"version": "2024"})))
            .unwrap();
        assert_eq!(ok.result, json!({"version": "2024", "supported": true}));

        let miss = rt
            .handle_bytes(&req_bytes("target.version", json!({"version": "1.70"})))
            .unwrap();
        assert_eq!(miss.result, json!({"version": "1.70", "supported": false}));

        let cb_rt = Runtime::new("cb-rt", "0.2.0")
            .target_version_fn(|v| v == "1.91")
            .check(|_| Ok(CheckResult::complete(BTreeMap::new())));
        assert_eq!(
            cb_rt
                .handle_bytes(&req_bytes("target.version", json!({"version": "1.91"})))
                .unwrap()
                .result,
            json!({"version": "1.91", "supported": true})
        );
    }

    #[test]
    fn check_error_boundary_returns_partial_on_errors_and_bad_input() {
        let rt = Runtime::new("check-rt", "0.1.0").check(|input| {
            if input.files.iter().any(|f| f.content.contains("ERR")) {
                return Err("parse failed".into());
            }
            let mut facts = BTreeMap::new();
            for pack in &input.rules {
                let mut per_pack = BTreeMap::new();
                for check in &pack.rules.checks {
                    per_pack.insert(check.id.clone(), json!({"declarations": []}));
                }
                facts.insert(pack.id.clone(), per_pack);
            }
            Ok(CheckResult::complete(facts))
        });

        let ok = rt
            .handle_bytes(&req_bytes(
                "check",
                json!({
                    "component": "core",
                    "files": [{"path": "lib.rs", "digest": valid_id(), "content": "pub fn ok() {}"}],
                    "rules": [{
                        "id": "pack-1",
                        "version": "1.0.0",
                        "digest": valid_id(),
                        "rules": {
                            "schema": RULES_API,
                            "requires": [],
                            "checks": [{"id": "c1", "schema": {}}]
                        }
                    }]
                }),
            ))
            .unwrap();
        assert_eq!(
            ok.result,
            json!({"state": "complete", "facts": {"pack-1": {"c1": {"declarations": []}}}})
        );

        let err_reply = rt
            .handle_bytes(&req_bytes(
                "check",
                json!({
                    "component": "core",
                    "files": [{"path": "bad.rs", "digest": valid_id(), "content": "ERR"}],
                    "rules": []
                }),
            ))
            .unwrap();
        assert_eq!(err_reply.result, json!({"state": "partial", "facts": {}}));

        let bad_input = rt.handle_bytes(&req_bytes("check", json!({}))).unwrap();
        assert_eq!(bad_input.result, json!({"state": "partial", "facts": {}}));
    }

    #[test]
    fn runtime_versions_follow_the_shared_semver_cases() {
        let cases: BTreeMap<String, Vec<String>> =
            serde_json::from_str(include_str!("../../semver-cases.json")).unwrap();
        for (group, valid) in [("valid", true), ("invalid", false)] {
            for version in &cases[group] {
                assert_eq!(is_valid_semver(version), valid, "{version:?}");
            }
        }
    }

    #[test]
    fn enforces_protocol_request_id_unknown_fields_and_8mib_limit() {
        let rt = Runtime::new("strict-rt", "1.0.0")
            .check(|_| Ok(CheckResult::complete(BTreeMap::new())));

        assert!(is_valid_request_id(&valid_id()));
        assert!(!is_valid_request_id("sha256:SHORT"));
        assert!(is_valid_semver("1.2.3-rc.1+build.4"));
        assert!(!is_valid_semver("v1.0.0"));

        let bad_proto = serde_json::to_vec(&json!({
            "protocol": "lekalo/runtime/v2",
            "request_id": valid_id(),
            "operation": "describe",
            "input": {}
        }))
        .unwrap();
        assert_eq!(
            rt.handle_bytes(&bad_proto).unwrap_err().code,
            "protocol-unsupported"
        );

        let bad_id = serde_json::to_vec(&json!({
            "protocol": PROTOCOL,
            "request_id": "not-sha256",
            "operation": "describe",
            "input": {}
        }))
        .unwrap();
        assert_eq!(
            rt.handle_bytes(&bad_id).unwrap_err().code,
            "request-id-invalid"
        );

        let extra_field = serde_json::to_vec(&json!({
            "protocol": PROTOCOL,
            "request_id": valid_id(),
            "operation": "describe",
            "input": {},
            "extra": true
        }))
        .unwrap();
        assert_eq!(
            rt.handle_bytes(&extra_field).unwrap_err().code,
            "request-invalid"
        );

        let oversized = vec![b' '; MAX_REQUEST_BYTES + 1];
        let mut out = Vec::new();
        let err = serve_io(&rt, oversized.as_slice(), &mut out).unwrap_err();
        assert_eq!(err.code, "request-limit");
        assert!(out.is_empty());

        let valid_input = req_bytes("describe", json!({}));
        let mut served_out = Vec::new();
        let response = serve_io(&rt, valid_input.as_slice(), &mut served_out).unwrap();
        let parsed: Response = serde_json::from_slice(&served_out).unwrap();
        assert_eq!(parsed, response);
    }
}
