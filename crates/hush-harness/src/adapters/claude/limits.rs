//! Plan limits. Claude Code reports them in two shapes with different units.

use hush_core::{limits::LimitWindow, time::Timestamp};
use serde_json::Value;

const SESSION: u64 = 5 * 3600;
const WEEK: u64 = 7 * 24 * 3600;

/// The windows in `rate_limits`, from a `get_usage` reply or a `/usage` report:
/// 0 to 100 and ISO 8601. Rows are shown as sent, so new meters need no release.
pub fn from_report(limits: &Value) -> Vec<LimitWindow> {
    let rows = limits["limits"].as_array().into_iter().flatten();
    let windows: Vec<_> = rows.filter_map(row).collect();
    if !windows.is_empty() {
        return windows;
    }
    [
        ("five_hour", "Session", SESSION),
        ("seven_day", "Weekly", WEEK),
    ]
    .into_iter()
    .filter_map(|(name, label, length)| {
        let window = &limits[name];
        Some(LimitWindow {
            label: label.into(),
            used_percent: percent(&window["utilization_precise"], &window["utilization"])?,
            resets_at: window["resets_at"].as_str().and_then(parse_time),
            length_secs: Some(length),
        })
    })
    .collect()
}

fn row(row: &Value) -> Option<LimitWindow> {
    let kind = row["kind"].as_str()?;
    let scope = &row["scope"];
    let scope = scope["model"]["display_name"]
        .as_str()
        .or(scope["surface"]["display_name"].as_str())
        .or(scope["surface"].as_str());
    let label = match (kind, scope) {
        (_, Some(scope)) => scope.to_string(),
        ("session", _) => "Session".into(),
        ("weekly_all", _) => "Weekly".into(),
        _ => words(kind),
    };
    Some(LimitWindow {
        label,
        used_percent: percent(&row["percent_precise"], &row["percent"])?,
        resets_at: row["resets_at"].as_str().and_then(parse_time),
        length_secs: match row["group"].as_str() {
            Some("session") => Some(SESSION),
            Some("weekly") => Some(WEEK),
            _ => None,
        },
    })
}

fn percent(precise: &Value, rounded: &Value) -> Option<f32> {
    precise.as_f64().or(rounded.as_f64()).map(|p| p as f32)
}

/// The windows in a `rate_limit_event`: fractions and Unix seconds. It lacks the
/// limits that apply to one model.
pub fn from_event(info: &Value) -> Vec<LimitWindow> {
    let window = |kind: &str, w: &Value| {
        let (label, length) = match kind {
            "five_hour" => ("Session".into(), Some(SESSION)),
            "seven_day" => ("Weekly".into(), Some(WEEK)),
            other => match other.strip_prefix("seven_day_") {
                Some(model) => (words(model), Some(WEEK)),
                None => (words(other), None),
            },
        };
        Some(LimitWindow {
            label,
            used_percent: (w["utilization"].as_f64()? * 100.0) as f32,
            resets_at: w["resetsAt"].as_i64().map(Timestamp::from_secs),
            length_secs: length,
        })
    };
    match info["unifiedWindows"].as_object() {
        Some(all) => all.iter().filter_map(|(k, w)| window(k, w)).collect(),
        None => info["rateLimitType"]
            .as_str()
            .and_then(|kind| window(kind, info))
            .into_iter()
            .collect(),
    }
}

/// Usage credits, which take over when a plan limit is reached.
pub fn credits(limits: &Value) -> Vec<String> {
    if limits["extra_usage"]["is_enabled"] != true {
        return vec![];
    }
    let used = &limits["spend"]["used"];
    let amount = used["amount_minor"].as_f64().map(|minor| {
        let digits = used["exponent"].as_u64().unwrap_or(2).min(6) as usize;
        let currency = used["currency"].as_str().unwrap_or("USD");
        let amount = minor / 10f64.powi(digits as i32);
        format!(": {amount:.digits$} {currency} used")
    });
    vec![format!("Usage credits on{}", amount.unwrap_or_default())]
}

/// "Claude Max" in one place and "max" in another.
pub fn plan_name(plan: &Value) -> Option<String> {
    let plan = plan.as_str()?.trim();
    let plan = plan.strip_prefix("Claude ").unwrap_or(plan);
    (!plan.is_empty()).then(|| words(plan))
}

/// `seven_day` to `Seven day`.
pub fn words(name: &str) -> String {
    let text = name.replace('_', " ");
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => text,
    }
}

/// An opaque key for an account. FNV-1a, because the key must be the same on every
/// machine and hush version, which the standard library's hasher does not promise.
pub fn account_key(account: &Value) -> Option<String> {
    let email = account["email"].as_str()?;
    let organization = account["organization"].as_str().unwrap_or_default();
    let hash = format!("claude\n{email}\n{organization}")
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        });
    Some(format!("{hash:016x}"))
}

/// Parse `2026-12-25T03:00:00.123+00:00` or `...Z`.
fn parse_time(text: &str) -> Option<Timestamp> {
    let (date, time) = text.split_once('T')?;
    let mut date = date.splitn(3, '-').map(|p| p.parse::<i64>().ok());
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    let zone = time.find(['Z', '+', '-'])?;
    let (clock, zone) = time.split_at(zone);
    let mut clock = clock.split(':').map(|p| p.parse::<f64>().ok());
    let (hour, minute, second) = (clock.next()??, clock.next()??, clock.next()??);
    let offset = match zone.split_at(1) {
        ("Z", _) => 0,
        (sign, zone) => {
            let (h, m) = zone.split_once(':')?;
            let minutes = h.parse::<i64>().ok()? * 60 + m.parse::<i64>().ok()?;
            if sign == "-" { -minutes } else { minutes }
        }
    };
    // Days since 1970 in the proleptic Gregorian calendar, with years from March.
    let y = if month <= 2 { year - 1 } else { year };
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days =
        365 * y + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + day_of_year - 719_468;
    let seconds = (hour * 3600.0 + minute * 60.0 + second) * 1000.0;
    Some(Timestamp(
        days * 86_400_000 + seconds as i64 - offset * 60_000,
    ))
}
