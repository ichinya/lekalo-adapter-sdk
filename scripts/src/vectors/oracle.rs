//! Batch request (B), response (V), and correlated client (C) exchanges.
//! The wire oracle takes hex frames so even malformed UTF-8 reaches it intact.
use super::*;
use std::collections::BTreeMap;

struct Row {
    mode: char,
    bytes: Vec<u8>,
    response: Option<Vec<u8>>,
    accept: bool,
    reason: Option<String>,
}
#[derive(Default)]
pub(super) struct Inventory {
    rows: BTreeMap<String, Row>,
    semantic_responses: usize,
    semantic_clients: usize,
    emitted: usize,
}

impl Inventory {
    fn push(&mut self, path: String, row: Row) -> Result<()> {
        ensure!(
            self.rows.insert(path.clone(), row).is_none(),
            "oracle-inventory-duplicate: {path}"
        );
        Ok(())
    }
    fn wire(
        &mut self,
        path: String,
        mode: char,
        bytes: Vec<u8>,
        accept: bool,
        reason: Option<&str>,
    ) -> Result<()> {
        self.push(
            path,
            Row {
                mode,
                bytes,
                response: None,
                accept,
                reason: reason.map(str::to_string),
            },
        )
    }
    fn client(
        &mut self,
        path: &str,
        request: &[u8],
        response: &[u8],
        accept: bool,
        reason: Option<&str>,
    ) -> Result<()> {
        self.push(
            format!("{path}#client"),
            Row {
                mode: 'C',
                bytes: request.to_vec(),
                response: Some(response.to_vec()),
                accept,
                reason: reason.map(str::to_string),
            },
        )
    }
    pub(super) fn emission(
        &mut self,
        path: String,
        bytes: Vec<u8>,
        request: Option<&[u8]>,
    ) -> Result<()> {
        if let Some(req) = request {
            self.emitted += 1;
            self.client(&path, req, &bytes, false, Some("operation-failed"))?;
        }
        self.wire(path, 'V', bytes, true, None)
    }
    pub(super) fn load() -> Result<Self> {
        let mut inventory = Self::default();
        for name in corpus("valid")? {
            let bytes = fs::read(format!("{CORPUS}/valid/{name}"))?;
            let doc: V = serde_json::from_slice(&bytes)?;
            let response = doc.get("status").is_some()
                || (doc.is_array()
                    && matches!(doc[4].as_str(), Some("ok" | "error"))
                    && doc[2].is_string());
            inventory.wire(
                format!("valid/{name}"),
                if response { 'V' } else { 'B' },
                bytes,
                true,
                None,
            )?;
        }
        for name in corpus("invalid")? {
            let bytes = fs::read(format!("{CORPUS}/invalid/{name}"))?;
            let expect = expectation(&name)?;
            let text = String::from_utf8_lossy(&bytes);
            if text.contains("\"status\"") && text.contains("\"evidence\"") {
                inventory.wire(
                    format!("invalid/{name}"),
                    'V',
                    bytes,
                    expect["productionAccepts"] == true,
                    None,
                )?;
            } else if expect["stage"] != "none" {
                inventory.wire(format!("invalid/{name}"), 'B', bytes, false, None)?;
            }
        }
        for name in corpus("semantic")? {
            let path = format!("semantic/{name}");
            let vector = document(&format!("{CORPUS}/{path}"))?;
            if let Some(request) = vector.get("request") {
                inventory.wire(path.clone(), 'B', serde_json::to_vec(request)?, true, None)?;
            }
            if let Some(response) = vector.get("response") {
                inventory.semantic_responses += 1;
                let bytes = serde_json::to_vec(response)?;
                if let Some(expect) = vector.get("productionClientExpect") {
                    ensure!(
                        vector["request"]["operation"] == "describe",
                        "oracle-client-context: {name}"
                    );
                    inventory.semantic_clients += 1;
                    inventory.client(
                        &path,
                        &serde_json::to_vec(&vector["request"])?,
                        &bytes,
                        expect["accepted"] == true,
                        expect["reason"].as_str(),
                    )?;
                }
                inventory.wire(
                    format!("{path}#response"),
                    'V',
                    bytes,
                    vector
                        .get("productionResponseAccepts")
                        .is_none_or(|v| v == true),
                    None,
                )?;
            }
        }
        for name in corpus("upgrade")? {
            let path = format!("upgrade/{name}");
            let row = document(&format!("{CORPUS}/{path}"))?;
            let bytes = match row["rawRequest"].as_str() {
                Some(s) => s.as_bytes().to_vec(),
                None => serde_json::to_vec(&row["request"])?,
            };
            inventory.wire(
                path,
                'B',
                bytes,
                row["accept"] == true,
                row["reason"].as_str(),
            )?;
        }
        Ok(inventory)
    }
    pub(super) fn verify(self) -> Result<V> {
        let oracle =
            env::var("LEKALO_SDK_ORACLE").context("oracle-missing: set LEKALO_SDK_ORACLE")?;
        ensure!(
            self.rows
                .get("invalid/request-invalid-utf8.json")
                .is_some_and(|r| r.bytes.contains(&0xff)),
            "oracle-byte-preservation: UTF-8 control"
        );
        let mut input = String::new();
        for row in self.rows.values() {
            input.push(row.mode);
            input.push('\t');
            input.push_str(&hex::encode(&row.bytes));
            if let Some(response) = &row.response {
                input.push('\t');
                input.push_str(&hex::encode(response));
            }
            input.push('\n');
        }
        let out = execute(&mut Command::new(oracle), input.as_bytes(), 300)?;
        let lines = success(&out)?
            .lines()
            .filter(|s| !s.trim().is_empty())
            .collect::<Vec<_>>();
        ensure!(
            lines.len() == self.rows.len(),
            "oracle-row-count: {} vs {}",
            lines.len(),
            self.rows.len()
        );
        let mut counts = json!({"rows":lines.len(),"requests":0,"responses":0,"semanticRequests":0,"semanticResponses":0,"clientContexts":0,"semanticClientContexts":0});
        for ((path, row), line) in self.rows.iter().zip(lines) {
            let verdict: V = serde_json::from_str(line)?;
            ensure!(
                verdict["accepted"] == row.accept,
                "oracle-disagreement: {path} expected {}, got {verdict}",
                row.accept
            );
            if !row.accept {
                if let Some(reason) = &row.reason {
                    ensure!(
                        verdict["reason"] == *reason,
                        "oracle-reason: {path} expected {reason}, got {verdict}"
                    );
                }
            }
            let semantic = path.starts_with("semantic/");
            let field = match row.mode {
                'C' => {
                    if semantic {
                        inc(&mut counts, "semanticClientContexts");
                    }
                    "clientContexts"
                }
                'V' => {
                    if semantic {
                        inc(&mut counts, "semanticResponses");
                    }
                    "responses"
                }
                _ if semantic => "semanticRequests",
                _ => "requests",
            };
            inc(&mut counts, field);
        }
        ensure!(
            self.semantic_responses > 0 && counts["semanticResponses"] == self.semantic_responses,
            "oracle-semantic-responses: {counts}"
        );
        ensure!(
            self.semantic_clients > 0
                && counts["semanticClientContexts"] == self.semantic_clients
                && counts["clientContexts"] == self.semantic_clients + self.emitted,
            "oracle-client-context-accounting: {counts}"
        );
        Ok(counts)
    }
}
