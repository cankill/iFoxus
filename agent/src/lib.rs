//! Read-only reports over an explicitly selected Go statistics archive.
mod activity;
mod activity_chart;
mod chin;
mod history;
mod telegram;
pub use chin::progress as label_progress;
pub use history::{AppInfo, History, Period, Report};
pub use telegram::{ApiCall, PresenceSchedule, authorized, handle, handle_current};

pub use activity::{ActivityCheckpoint, Bucket as InputBucket, Minute as InputMinute};
