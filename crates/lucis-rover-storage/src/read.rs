//! Readable storage facts and independent source diagnostics, not mutation receipts.

use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReadReport<T> {
    pub value: T,
    pub diagnostics: Vec<ReadIssue>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ReadIssueKind {
    Unsupported,
    Unavailable,
    InvalidData,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReadIssue {
    pub source: String,
    pub kind: ReadIssueKind,
    pub detail: String,
}

impl fmt::Display for ReadIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let status = match self.kind {
            ReadIssueKind::Unsupported => "isn't supported",
            ReadIssueKind::Unavailable => "is unavailable",
            ReadIssueKind::InvalidData => "returned invalid data",
        };
        write!(f, "{} {status}: {}", self.source, self.detail)
    }
}
