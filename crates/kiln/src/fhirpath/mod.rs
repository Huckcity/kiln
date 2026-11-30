//! FHIRPath: parser, evaluator and FHIR-specific functions.

pub mod eval;
pub mod parser;
pub mod value;

pub use eval::{evaluate, to_bool, Env, EvalError, Hooks, NoHooks};
pub use parser::{parse, Expr, ParseError};
pub use value::{Collection, NodeRef, Value};

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

/// A cache of parsed expressions (invariants are evaluated many times).
#[derive(Default)]
pub struct ExprCache {
    map: RwLock<HashMap<String, Result<Arc<Expr>, String>>>,
}

impl ExprCache {
    pub fn get(&self, src: &str) -> Result<Arc<Expr>, String> {
        if let Some(e) = self.map.read().unwrap().get(src) {
            return e.clone();
        }
        let r = parse(src).map(Arc::new).map_err(|e| e.to_string());
        self.map.write().unwrap().insert(src.to_string(), r.clone());
        r
    }
}
