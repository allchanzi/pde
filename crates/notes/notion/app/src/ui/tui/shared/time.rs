use std::time::{SystemTime, UNIX_EPOCH};

/// Wall-clock `HH:MM UTC` for the header.
pub fn clock() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
        % 86_400;
    format!("{:02}:{:02} UTC", secs / 3600, secs % 3600 / 60)
}
