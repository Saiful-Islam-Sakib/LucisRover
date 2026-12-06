use std::time::SystemTime;

/// Absolute date and time, for dialogs that compare files precisely.
pub(crate) fn format_time(t: SystemTime) -> String {
    chrono::DateTime::<chrono::Local>::from(t)
        .format("%Y-%m-%d %H:%M")
        .to_string()
}
