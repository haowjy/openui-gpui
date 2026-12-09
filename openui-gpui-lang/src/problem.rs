//! Errors (spec §8): what went wrong, where, ready to hand back to the agent that wrote it.

use serde::Serialize;

/// Who found it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Parser,
    Runtime,
    Query,
    Mutation,
}

/// The error object of spec §8.3, plus a line for the agent.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    pub source: Source,
    pub code: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub statement_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub component: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    /// The page renders through it (a fallback entry).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub warning: bool,
}

impl Problem {
    pub fn new(source: Source, code: &'static str, message: impl Into<String>) -> Problem {
        Problem {
            source,
            code,
            statement_id: None,
            component: None,
            path: None,
            message: message.into(),
            hint: None,
            tool_name: None,
            warning: false,
        }
    }

    /// Nothing renders.
    pub fn fatal(&self) -> bool {
        matches!(self.code, "no-root" | "parse-failed" | "parse-exception") && !self.warning
    }
}
