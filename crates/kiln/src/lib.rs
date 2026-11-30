//! Kiln: a fast, standalone FHIR validator and FHIRPath engine.

pub mod compose;
pub mod context;
pub mod fhirpath;
pub mod json;
pub mod model;
pub mod outcome;
pub mod parse;
pub mod snapshot;
pub mod structure;
pub mod terminology;
pub mod ucum;
pub mod validator;

pub use context::Context;
pub use outcome::{Issue, Outcome, Severity};
