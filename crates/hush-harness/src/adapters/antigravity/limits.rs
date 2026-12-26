//! Plan limits from `agy usage --json`, which neither calls a model nor starts a
//! conversation.

use crate::PlanLimits;
use hush_core::{limits::LimitWindow, time::Timestamp};
use serde_json::Value;

/// Models share limits by group: Gemini, and everyone else's.
pub fn read(report: &Value) -> Option<PlanLimits> {
    let groups = report["command"]["data"]["groups"].as_array()?;
    let mut windows = vec![];
    for group in groups {
        let buckets = group["buckets"].as_array().into_iter().flatten();
        let mut of_group: Vec<_> = buckets.filter_map(|b| window(group, b)).collect();
        of_group.sort_by_key(|w| w.length_secs);
        windows.extend(of_group);
    }
    Some(PlanLimits {
        account: None,
        plan: None,
        windows,
        credits: vec![],
    })
}

fn window(group: &Value, bucket: &Value) -> Option<LimitWindow> {
    let kind = bucket["window"].as_str()?;
    let (name, length) = match kind {
        "5h" => ("session", Some(5 * 3600)),
        "weekly" => ("weekly", Some(7 * 24 * 3600)),
        other => (other, None),
    };
    let id = bucket["id"].as_str().unwrap_or_default();
    let group = group["name"].as_str().unwrap_or_default();
    let label = if id.starts_with("gemini-") || group == "Gemini Models" {
        let mut chars = name.chars();
        let first = chars.next().into_iter().flat_map(char::to_uppercase);
        first.chain(chars).collect()
    } else {
        format!("{} {name}", group.trim_end_matches(" models"))
    };
    Some(LimitWindow {
        label,
        // Plans that count requests may leave the fraction out. Unknown is not empty.
        used_percent: ((1.0 - bucket["remaining_fraction"].as_f64()?) * 100.0) as f32,
        // Missing until the window's first use starts it.
        resets_at: bucket["reset_time"].as_str().and_then(parse_time),
        length_secs: length,
    })
}

/// `2026-12-26T23:17:31Z`, the only form `agy` uses.
fn parse_time(text: &str) -> Option<Timestamp> {
    let (date, time) = text.strip_suffix('Z')?.split_once('T')?;
    let mut date = date.splitn(3, '-').map(|n| n.parse::<i64>().ok());
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    let mut time = time.splitn(3, ':').map(|n| n.parse::<f64>().ok());
    let (hour, minute, second) = (time.next()??, time.next()??, time.next()??);
    // Days since 1970, counting years from March so that leap days come last.
    let year = if month <= 2 { year - 1 } else { year };
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let leap_days = year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400);
    let days = 365 * year + leap_days + day_of_year - 719_468;
    let seconds = hour * 3600.0 + minute * 60.0 + second;
    Some(Timestamp(days * 86_400_000 + (seconds * 1000.0) as i64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn times() {
        let at = |t| parse_time(t).map(|t| t.0);
        assert_eq!(at("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(at("2024-02-29T23:59:59Z"), Some(1_709_251_199_000));
        assert_eq!(at("2026-12-25T03:00:00.5Z"), Some(1_798_167_600_500));
        assert_eq!(at("soon"), None);
    }

    #[test]
    fn unknown_amounts_and_empty_groups_show_nothing() {
        let report = json!({"command": {"data": {"groups": [
            {"name": "Gemini Models", "buckets": [{"id": "gemini-5h", "window": "5h"}]},
            {"name": "Info only"},
        ]}}});
        assert_eq!(read(&report).unwrap().windows, []);
        assert_eq!(read(&json!({"response": "x"})), None);
    }
}
