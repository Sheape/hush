use crate::{theme::ActiveHush as _, usage::days};
use gpui_kit::{component::ActiveTheme as _, *};
use hush_core::{
    harness::Permission,
    time::Timestamp,
    watch::{Outcome, Reading, Watch, WatchKind},
};
use jiff::{ToSpan as _, tz::TimeZone};

const HOUR: u32 = 60;
const DAY: u32 = 24 * HOUR;
const WEEK: u32 = 7 * DAY;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Asks,
    Blocked,
    News(WatchKind, Timestamp),
    Quiet(Timestamp),
    New,
    Paused,
    Away,
}

impl State {
    pub fn of(watch: &Watch, online: bool, asks: bool) -> Self {
        let last = watch.history.first();
        match last.map(|reading| (reading.outcome, reading.at)) {
            _ if !online => Self::Away,
            _ if asks => Self::Asks,
            Some((Outcome::Blocked, _)) if watch.paused => Self::Blocked,
            _ if watch.paused => Self::Paused,
            Some((Outcome::Changed, at)) => Self::News(WatchKind::Change, at),
            Some((Outcome::Report, at)) => Self::News(WatchKind::Report, at),
            Some((Outcome::Quiet | Outcome::Blocked, at)) => Self::Quiet(at),
            None => Self::New,
        }
    }

    pub fn rank(self) -> u8 {
        match self {
            Self::Asks | Self::Blocked => 0,
            Self::News(..) => 1,
            Self::Quiet(_) | Self::New => 2,
            Self::Paused | Self::Away => 3,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Asks => "Needs you",
            Self::Blocked => "Blocked",
            Self::News(WatchKind::Change, _) => "Changed",
            Self::News(WatchKind::Report, _) => "Report",
            Self::Quiet(_) => "Checked",
            Self::New => "Not checked yet",
            Self::Paused => "Paused",
            Self::Away => "Not connected",
        }
    }

    pub fn since(self) -> Option<Timestamp> {
        match self {
            Self::News(_, at) | Self::Quiet(at) => Some(at),
            _ => None,
        }
    }

    pub fn color(self, cx: &App) -> Hsla {
        match self {
            Self::Asks => cx.hush().waiting,
            Self::Blocked => cx.hush().failed,
            Self::News(..) => cx.theme().primary,
            _ => cx.hush().faint,
        }
    }
}

pub fn news(watch: &Watch) -> Option<&Reading> {
    let mut history = watch.history.iter();
    history.find(|reading| matches!(reading.outcome, Outcome::Changed | Outcome::Report))
}

pub fn outcome(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Quiet => "Nothing new",
        Outcome::Changed => "Changed",
        Outcome::Report => "Report",
        Outcome::Blocked => "Blocked",
    }
}

pub fn every(minutes: u32) -> String {
    let (n, unit) = match minutes {
        n if n % WEEK == 0 => (n / WEEK, "week"),
        n if n % DAY == 0 => (n / DAY, "day"),
        n if n % HOUR == 0 => (n / HOUR, "hour"),
        n => (n, "minute"),
    };
    match n {
        1 => unit.into(),
        n => format!("{n} {unit}s"),
    }
}

pub fn span(minutes: u32) -> String {
    let every = every(minutes);
    match every.starts_with(|c: char| c.is_ascii_digit()) {
        true => every,
        false => format!("1 {every}"),
    }
}

pub fn rate(minutes: u32) -> String {
    let up_to = |n: u32, unit: &str| match n {
        0 => format!("less than 1 check a {unit}"),
        1 => format!("1 check a {unit}"),
        n => format!("up to {n} checks a {unit}"),
    };
    match minutes {
        0..=DAY => up_to(DAY / minutes.max(1), "day"),
        _ => up_to(WEEK / minutes, "week"),
    }
}

pub fn permission(permission: Permission) -> &'static str {
    match permission {
        Permission::Plan => "It can look, but not change anything.",
        Permission::Ask => {
            "It is told to change nothing. If it still wants to edit or run something, it asks, \
             and the check waits until you answer."
        }
        Permission::AcceptEdits => {
            "It is told to change nothing, but could edit files without asking. Before other \
             things it asks, and the check waits until you answer."
        }
        Permission::Full => {
            "It is told to change nothing, but could edit files and run commands without asking, \
             also while you are away."
        }
    }
}

pub fn to_come(at: Timestamp) -> String {
    let clock = days::clock(at, Timestamp::now(), &TimeZone::system());
    let (first, rest) = clock.split_at(1);
    first.to_uppercase() + rest
}

pub fn gone_by(at: Timestamp, now: Timestamp, zone: &TimeZone) -> String {
    let [at, now] = [at, now].map(|t| {
        let moment = jiff::Timestamp::from_millisecond(t.0).unwrap_or_default();
        moment.to_zoned_datetime(zone.clone())
    });
    if at.date() == now.date() {
        at.strftime("%-H:%M").to_string()
    } else if at.date() == now.date().saturating_sub(1.day()) {
        at.strftime("Yest. %-H:%M").to_string()
    } else {
        at.strftime("%-d %b %-H:%M").to_string()
    }
}

pub fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
