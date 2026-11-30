//! Snapshot generation for differential-only StructureDefinitions.

use crate::context::Context;
use crate::json::Json;

pub fn generate(_sd: &Json, _ctx: &Context) -> Option<Vec<Json>> {
    None
}
