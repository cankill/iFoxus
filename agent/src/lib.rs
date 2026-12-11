//! Read-only reports over an explicitly selected Go statistics archive.
mod activity;
mod activity_chart;
mod history;
mod telegram;
pub use history::{AppInfo, History, Period, Report};
pub use telegram::{ApiCall, authorized, handle};

pub use activity::{ActivityCheckpoint, Bucket as InputBucket, Minute as InputMinute};
