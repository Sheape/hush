//! Numbers as text. Nothing here is precise; put exact values in a tooltip with
//! [`count`].

use hush_core::usage::UsageTotal;
use std::time::Duration;

/// `950`, `12.4k`, `1.2M`.
pub fn tokens(n: u64) -> String {
    let scaled = |value: f64, unit: &str| {
        if value < 99.95 {
            format!("{value:.1}{unit}")
        } else {
            format!("{value:.0}{unit}")
        }
    };
    match n {
        0..1_000 => n.to_string(),
        1_000..999_500 => scaled(n as f64 / 1e3, "k"),
        999_500..999_500_000 => scaled(n as f64 / 1e6, "M"),
        _ => scaled(n as f64 / 1e9, "B"),
    }
}

/// `1,234,567`.
pub fn count(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// `$0.42`, `<$0.01`, `$1,204`.
pub fn usd(micro_usd: u64) -> String {
    match micro_usd {
        0 => "$0".into(),
        1..5_000 => "<$0.01".into(),
        5_000..999_995_000 => format!("${:.2}", micro_usd as f64 / 1e6),
        _ => format!("${}", count((micro_usd + 500_000) / 1_000_000)),
    }
}

/// What something cost, honest about estimates: `≈$1.20`. `None` when nothing is
/// known about the price.
pub fn cost(total: &UsageTotal) -> Option<String> {
    if total.unpriced && total.micro_usd == 0 {
        return None;
    }
    let about = if total.estimated { "≈" } else { "" };
    let more = if total.unpriced { "+" } else { "" };
    Some(format!("{about}{}{more}", usd(total.micro_usd)))
}

/// `512 MB`, `31.8 GB`, in units of 1024 like the machines' own tools.
pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1023.5 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit < 3 || value >= 99.95 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// The two largest units: `41s`, `2m 05s`, `2h 5m`, `5d 2h`.
pub fn duration(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..60 => format!("{s}s"),
        60..3_600 => format!("{}m {:02}s", s / 60, s % 60),
        3_600..86_400 => format!("{}h {}m", s / 3_600, s / 60 % 60),
        _ => format!("{}d {}h", s / 86_400, s / 3_600 % 24),
    }
}

/// Time left without seconds, rounded up so that it never says "0m" early:
/// `5d 2h`, `41m`, `now`.
pub fn countdown(left: Duration) -> String {
    let minutes = left.as_secs().div_ceil(60);
    match (minutes / 1_440, minutes / 60 % 24, minutes % 60) {
        (0, 0, 0) => "now".into(),
        (0, 0, m) => format!("{m}m"),
        (0, h, m) => format!("{h}h {m}m"),
        (d, h, _) => format!("{d}d {h}h"),
    }
}

/// One unit, for lists: `now`, `5m`, `3h`, `2d`, `6w`.
pub fn ago(age: Duration) -> String {
    let minutes = age.as_secs() / 60;
    match minutes {
        0 => "now".into(),
        1..60 => format!("{minutes}m"),
        60..1_440 => format!("{}h", minutes / 60),
        1_440..20_160 => format!("{}d", minutes / 1_440),
        _ => format!("{}w", minutes / 10_080),
    }
}

/// `39%`.
pub fn percent(value: f32) -> String {
    format!("{value:.0}%")
}

/// `1 machine`, `3 machines`.
pub fn plural(n: usize, one: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {one}s")
    }
}
