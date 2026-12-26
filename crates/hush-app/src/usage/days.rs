//! Calendar days where the user is. A day is not always 24 hours long, and daemons
//! only know offsets from UTC, so a period is asked for in stretches of one offset.

use hush_core::time::Timestamp;
use jiff::{ToSpan as _, civil::Date, tz::TimeZone};
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Period {
    Week,
    #[default]
    Month,
    Quarter,
}

impl Period {
    pub const ALL: [Self; 3] = [Self::Week, Self::Month, Self::Quarter];

    pub fn days(self) -> usize {
        match self {
            Self::Week => 7,
            Self::Month => 30,
            Self::Quarter => 90,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Week => "Last 7 days",
            Self::Month => "Last 30 days",
            Self::Quarter => "Last 90 days",
        }
    }

    /// The days of the period, oldest first, today last.
    pub fn ending(self, now: Timestamp, zone: &TimeZone) -> Vec<Date> {
        let today = moment(now).to_zoned_datetime(zone.clone()).date();
        let days = self.days() as i64;
        (0..days)
            .rev()
            .map(|ago| today.saturating_sub(ago.days()))
            .collect()
    }
}

/// A stretch of time in which the clock did not change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stretch {
    pub from: Timestamp,
    /// Not included.
    pub to: Timestamp,
    pub utc_offset_secs: i32,
}

/// Stretches that cover `days`, which follow each other, from the first midnight to
/// the last.
pub fn stretches(days: &[Date], zone: &TimeZone) -> Vec<Stretch> {
    let (Some(first), Some(last)) = (days.first(), days.last()) else {
        return Vec::new();
    };
    let (mut from, end) = (midnight(*first, zone), day_end(*last, zone));
    let mut stretches = Vec::new();
    while from < end {
        let next = zone.following(moment(from)).next();
        let to = next.map_or(end, |next| end.min(millis(next.timestamp())));
        stretches.push(Stretch {
            from,
            to,
            utc_offset_secs: zone.to_offset(moment(from)).seconds(),
        });
        from = to;
    }
    stretches
}

/// When the day after `day` begins.
pub fn day_end(day: Date, zone: &TimeZone) -> Timestamp {
    midnight(day.saturating_add(1.day()), zone)
}

fn midnight(day: Date, zone: &TimeZone) -> Timestamp {
    let start = day.to_zoned_datetime(zone.clone());
    start.map_or(Timestamp(i64::MAX), |start| millis(start.timestamp()))
}

fn moment(at: Timestamp) -> jiff::Timestamp {
    jiff::Timestamp::from_millisecond(at.0).unwrap_or_default()
}

fn millis(at: jiff::Timestamp) -> Timestamp {
    Timestamp(at.as_millisecond())
}

/// `Thu 24 December`.
pub fn long(day: Date) -> String {
    day.strftime("%a %-d %B").to_string()
}

/// `24 Dec`.
pub fn short(day: Date) -> String {
    day.strftime("%-d %b").to_string()
}

/// A moment to come as people say it: `today at 17:41`, `Tue at 9:00`,
/// `3 Jan at 12:00`.
pub fn clock(at: Timestamp, now: Timestamp, zone: &TimeZone) -> String {
    let [at, now] = [at, now].map(|t| moment(t).to_zoned_datetime(zone.clone()));
    let days = now
        .date()
        .until(at.date())
        .map_or(0, |span| span.get_days());
    let format = match days {
        0 => "today at %-H:%M",
        1 => "tomorrow at %-H:%M",
        2..7 => "%a at %-H:%M",
        _ => "%-d %b at %-H:%M",
    };
    at.strftime(format).to_string()
}
