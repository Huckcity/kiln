//! Validation issues and their OperationOutcome form.

use crate::json::{arr, obj, s, Json, JsonKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Fatal,
    Error,
    Warning,
    Information,
}

impl Severity {
    pub fn as_str(&self) -> &'static str {
        match self {
            Severity::Fatal => "fatal",
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Information => "information",
        }
    }
    pub fn parse(s: &str) -> Severity {
        match s {
            "fatal" => Severity::Fatal,
            "error" => Severity::Error,
            "warning" => Severity::Warning,
            _ => Severity::Information,
        }
    }
    pub fn is_error(&self) -> bool {
        matches!(self, Severity::Fatal | Severity::Error)
    }
}

#[derive(Debug, Clone)]
pub struct Issue {
    pub severity: Severity,
    /// OperationOutcome issue type code (structure, required, value, invariant, ...)
    pub code: &'static str,
    pub message: String,
    pub path: String,
    pub line: u32,
    pub col: u32,
    /// Stable machine-readable id for the kind of check that produced this.
    pub rule: &'static str,
    /// Profile or definition that this issue is relative to, if any.
    pub source: Option<String>,
}

impl Issue {
    pub fn to_json(&self) -> Json {
        let mut props: Vec<(&str, Json)> = vec![];
        if let Some(src) = &self.source {
            props.push((
                "extension",
                arr(vec![obj(vec![
                    (
                        "url",
                        s("http://hl7.org/fhir/StructureDefinition/operationoutcome-issue-source"),
                    ),
                    ("valueString", s(src)),
                ])]),
            ));
        }
        props.push(("severity", s(self.severity.as_str())));
        props.push(("code", s(self.code)));
        props.push(("details", obj(vec![("text", s(&self.message))])));
        props.push((
            "diagnostics",
            s(&format!("[{},{}] {}", self.line, self.col, self.rule)),
        ));
        if !self.path.is_empty() {
            props.push(("expression", arr(vec![s(&self.path)])));
        }
        obj(props)
    }
    pub fn display(&self) -> String {
        let loc = if self.line > 0 {
            format!("{}:{} ", self.line, self.col)
        } else {
            String::new()
        };
        format!(
            "{}{:<11} {} — {}",
            loc,
            self.severity.as_str().to_uppercase(),
            if self.path.is_empty() {
                "(document)"
            } else {
                &self.path
            },
            self.message
        )
    }
}

#[derive(Debug, Clone, Default)]
pub struct Outcome {
    pub issues: Vec<Issue>,
}

impl Outcome {
    pub fn errors(&self) -> usize {
        self.issues.iter().filter(|i| i.severity.is_error()).count()
    }
    pub fn warnings(&self) -> usize {
        self.issues
            .iter()
            .filter(|i| i.severity == Severity::Warning)
            .count()
    }
    pub fn infos(&self) -> usize {
        self.issues
            .iter()
            .filter(|i| i.severity == Severity::Information)
            .count()
    }
    pub fn is_valid(&self) -> bool {
        self.errors() == 0
    }
    pub fn to_json(&self) -> Json {
        let mut issues: Vec<Json> = self.issues.iter().map(|i| i.to_json()).collect();
        if issues.is_empty() {
            issues.push(obj(vec![
                ("severity", s("information")),
                ("code", s("informational")),
                ("details", obj(vec![("text", s("All OK"))])),
            ]));
        }
        obj(vec![
            ("resourceType", s("OperationOutcome")),
            ("issue", Json::new(JsonKind::Array(issues))),
        ])
    }
}
