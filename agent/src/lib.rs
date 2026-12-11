//! Read-only reports over an explicitly selected Go statistics archive.
mod history;
mod telegram;
pub use history::{AppInfo, History, Period, Report};
pub use telegram::{ApiCall, handle};
