//! What the user chose to see. It lives in the preferences, so the page, its keys and
//! the palette all change the same thing, and it is there again next time.

use super::{days::Period, ledger::Filter, ledger::Group};
use crate::prefs;
use gpui_kit::App;
use hush_core::{harness::HarnessKind, ids::MachineId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tab {
    #[default]
    Limits,
    Cost,
    Tokens,
}

impl Tab {
    pub const ALL: [Self; 3] = [Self::Limits, Self::Cost, Self::Tokens];

    pub fn label(self) -> &'static str {
        match self {
            Self::Limits => "Limits",
            Self::Cost => "Cost",
            Self::Tokens => "Tokens",
        }
    }
}

/// Stored under the preference `usage`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choice {
    pub tab: Tab,
    pub group: Group,
    pub period: Period,
    pub machine: Option<MachineId>,
    pub harness: Option<HarnessKind>,
}

impl Choice {
    pub fn load(cx: &App) -> Self {
        prefs::get("usage", cx)
    }

    /// Whoever shows it hears of it through `observe_global::<Prefs>`.
    pub fn edit(cx: &mut App, change: impl FnOnce(&mut Self)) {
        let mut choice = Self::load(cx);
        change(&mut choice);
        prefs::set("usage", &choice, cx);
    }

    pub fn filter(&self) -> Filter {
        Filter {
            machine: self.machine,
            harness: self.harness,
        }
    }
}
