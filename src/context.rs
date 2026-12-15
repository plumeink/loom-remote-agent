//! Input construction and provider adapters. Run ownership, permissions and
//! committing a model decision belong to the caller.

mod history;
mod metrics;
mod model;
mod notes;
mod receipts;

pub use history::*;
pub use metrics::*;
pub use model::*;
pub use notes::*;
pub(crate) use receipts::{bound_tool_results, fit_receipts, is_note_page};
