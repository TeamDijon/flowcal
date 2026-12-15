//! Flowcal in Rust: a local Shopify Flow interpreter checked against real Flow on a development store, in lsf's pattern.
//! R1, the skeleton (notes/2026-11-22-direction.md): parse (API JSON and `.flow`), conditions, the fixture store with
//! both semantics, the engine and its trace (test and production modes), the scenario timeline, and the conformance
//! protocol (fixtures/conformance/README.md). R2: Flow Liquid and Get data. R3: Run code (QuickJS).
//!
//! Values are `serde_json::Value` throughout: the store's step runs, the fixtures and the protocol are all JSON.

pub mod compare;
pub mod condition;
pub mod conform;
pub mod diff;
pub mod engine;
pub mod export;
pub mod graphql;
pub mod http;
pub mod hash;
pub mod liquid;
pub mod lsf;
pub mod parse;
pub mod recurrence;
pub mod runcode;
pub mod scenario;
pub mod search;
pub mod segment;
pub mod shopifyql;
pub mod sidekick;
pub mod store;
pub mod tasks;
pub mod time;
pub mod toml;
pub mod tz;
pub mod validate;

use std::fmt;

/// The two ways a step or a request fails. `NotCovered`: Flowcal does not model this (a fidelity row, never a pass).
/// `Error`: a refusal Flow itself would make, or a broken input.
#[derive(Debug, Clone, PartialEq)]
pub enum FlowError {
    NotCovered(String),
    Error(String),
}

impl FlowError {
    pub fn message(&self) -> &str {
        match self {
            FlowError::NotCovered(m) | FlowError::Error(m) => m,
        }
    }
    pub fn is_not_covered(&self) -> bool {
        matches!(self, FlowError::NotCovered(_))
    }
}

impl fmt::Display for FlowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for FlowError {}

pub type Result<T> = std::result::Result<T, FlowError>;

pub fn not_covered<T>(m: impl Into<String>) -> Result<T> {
    Err(FlowError::NotCovered(m.into()))
}

pub fn error<T>(m: impl Into<String>) -> Result<T> {
    Err(FlowError::Error(m.into()))
}

/// JavaScript's `String(v)` for the values Flow handles (what a Liquid output or a string comparison sees).
pub fn js_string(v: &serde_json::Value) -> String {
    use serde_json::Value;
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(|x| if x.is_null() { String::new() } else { js_string(x) }).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".into(),
    }
}
