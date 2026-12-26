use super::ledger::Key;
use crate::fleet::FleetExt as _;
use gpui_kit::{App, SharedString};
use hush_core::harness::HarnessKind;

/// What a line of the table is called.
pub struct Name {
    pub title: SharedString,
    pub detail: Option<SharedString>,
    pub glyph: Option<HarnessKind>,
}

pub fn name(key: &Key, cx: &App) -> Name {
    let fleet = cx.fleet();
    let plain = |title: &str| Name {
        title: title.to_string().into(),
        detail: None,
        glyph: None,
    };
    match key {
        Key::Provider(harness) => Name {
            glyph: Some(*harness),
            ..plain(harness.label())
        },
        Key::Model(harness, model) => {
            let machines = fleet.machines();
            let label = machines
                .iter()
                .flat_map(|machine| &machine.harnesses)
                .filter(|status| status.kind == *harness)
                .flat_map(|status| &status.models)
                .find(|known| Some(known.id.as_str()) == model.as_deref())
                .map(|known| known.label.as_str());
            Name {
                detail: Some(harness.label().into()),
                glyph: Some(*harness),
                ..plain(label.or(model.as_deref()).unwrap_or("Unknown model"))
            }
        }
        Key::Project(None) => plain("Deleted projects"),
        Key::Project(Some(id)) => match fleet.project(*id) {
            Some(project) => {
                // Two machines often have a project of the same name.
                let machine = fleet.machine_of(project.daemon);
                Name {
                    detail: machine.map(|m| m.name.clone().into()),
                    ..plain(&project.name)
                }
            }
            None => plain("Deleted project"),
        },
        Key::Thread(None) => plain("Deleted threads"),
        Key::Thread(Some(id)) => match fleet.thread(*id) {
            Some(thread) => Name {
                detail: fleet.project(thread.project).map(|p| p.name.clone().into()),
                ..plain(&thread.title)
            },
            None => plain("Deleted thread"),
        },
    }
}
