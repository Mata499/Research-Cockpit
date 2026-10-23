use chrono::{DateTime, FixedOffset, Utc};

const BEIJING_OFFSET_SECONDS: i32 = 8 * 60 * 60;

fn beijing_offset() -> FixedOffset {
    FixedOffset::east_opt(BEIJING_OFFSET_SECONDS).expect("Beijing UTC+8 offset must be valid")
}

pub fn now() -> DateTime<FixedOffset> {
    Utc::now().with_timezone(&beijing_offset())
}

pub fn today() -> String {
    now().format("%Y-%m-%d").to_string()
}

pub fn rfc3339() -> String {
    now().to_rfc3339()
}
