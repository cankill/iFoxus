//! Read-only reports over an explicitly selected Go statistics archive.
mod history;
mod telegram;
pub use history::{History, Period, Report};
pub use telegram::{ApiCall, handle};
