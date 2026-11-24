//! Clipboard timestamps: elephant sends RFC 2822 dates; Walker shows them
//! relative ("5 minutes ago") or with a strftime format.

use chrono::{DateTime, Local};

pub fn clipboard_time(subtext: &str, format: &str) -> String {
    let Ok(t) = DateTime::parse_from_rfc2822(subtext) else {
        return subtext.to_string();
    };
    if format == "relative" {
        let secs = (Local::now().timestamp() - t.timestamp()).max(0);
        relative(secs)
    } else {
        t.with_timezone(&Local).format(format).to_string()
    }
}

/// Like chrono-humanize, which GTK Walker uses.
pub fn relative(secs: i64) -> String {
    let (n, unit) = match secs {
        0..=44 => return "now".into(),
        45..=89 => return "a minute ago".into(),
        s if s < 45 * 60 => ((s + 59) / 60, "minutes"),
        s if s < 90 * 60 => return "an hour ago".into(),
        s if s < 22 * 3600 => ((s + 1800) / 3600, "hours"),
        s if s < 36 * 3600 => return "a day ago".into(),
        s if s < 7 * 86400 => ((s + 43200) / 86400, "days"),
        s if s < 11 * 86400 => return "a week ago".into(),
        s if s < 26 * 86400 => ((s + 3 * 86400) / (7 * 86400), "weeks"),
        s if s < 46 * 86400 => return "a month ago".into(),
        s if s < 320 * 86400 => ((s + 15 * 86400) / (30 * 86400), "months"),
        s if s < 548 * 86400 => return "a year ago".into(),
        s => ((s + 182 * 86400) / (365 * 86400), "years"),
    };
    format!("{n} {unit} ago")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_times() {
        assert_eq!(relative(10), "now");
        assert_eq!(relative(60), "a minute ago");
        assert_eq!(relative(5 * 60), "5 minutes ago");
        assert_eq!(relative(3 * 3600), "3 hours ago");
        assert_eq!(relative(3 * 86400), "3 days ago");
        assert_eq!(clipboard_time("not a date", "relative"), "not a date");
        assert!(clipboard_time("Mon, 02 Jan 2006 15:04:05 -0700", "%Y").starts_with("2006"));
    }
}
