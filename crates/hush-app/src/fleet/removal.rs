//! A confirmation belongs to one link, not to whichever link wins the next frame.

use super::{DaemonId, Fleet, FleetExt as _};
use crate::toast;
use gpui_kit::App;
use hush_core::{fleet::MachineLink, ids::MachineId};
use hush_protocol::{Request, WorkerRemoval};

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Removal {
    Pairing {
        daemon: DaemonId,
        online: bool,
    },
    Worker {
        daemon: DaemonId,
        worker: WorkerRemoval,
    },
}

impl Removal {
    pub fn machine(id: MachineId, cx: &App) -> Option<(String, Self)> {
        let fleet = cx.fleet();
        let machine = fleet.machine(id)?;
        let daemon = machine.daemon;
        let removal = match machine.link {
            MachineLink::Ssh { .. } => Self::Worker {
                daemon,
                worker: Self::worker(&fleet, daemon, id)?,
            },
            MachineLink::Local => Self::pairing(daemon, cx)?,
            MachineLink::Daemon { .. } => {
                let daemons = cx.daemons();
                let paired = daemons
                    .read(cx)
                    .list()
                    .iter()
                    .find(|d| d.paired.as_ref().is_some_and(|p| p.machine == id))?;
                Self::pairing(paired.id, cx)?
            }
        };
        Some((machine.name.clone(), removal))
    }

    pub fn pairing(daemon: DaemonId, cx: &App) -> Option<Self> {
        let daemons = cx.daemons();
        let d = daemons.read(cx).get(daemon)?;
        d.paired.as_ref()?;
        Some(Self::Pairing {
            daemon,
            online: d.is_online(),
        })
    }

    fn worker(fleet: &Fleet, daemon: DaemonId, machine: MachineId) -> Option<WorkerRemoval> {
        let view = fleet.view(daemon)?;
        let owner = view.daemon.as_ref()?.machine;
        WorkerRemoval::capture(owner, machine, &view.state)
    }

    /// A change in consequences needs another confirmation. Never switch links.
    pub fn confirm(&self, cx: &mut App) -> Option<Self> {
        let current = match self {
            Self::Pairing { daemon, .. } => Self::pairing(*daemon, cx),
            Self::Worker { daemon, worker } => Self::worker(&cx.fleet(), *daemon, worker.machine)
                .filter(|now| {
                    now.owner == worker.owner
                        && now.destination == worker.destination
                        && now.port == worker.port
                })
                .map(|worker| Self::Worker {
                    daemon: *daemon,
                    worker,
                }),
        };
        let Some(current) = current else {
            toast::failed("That connection changed. Check the fleet again.", cx);
            return None;
        };
        if &current != self {
            return Some(current);
        }
        match current {
            Self::Pairing { daemon, .. } => {
                cx.daemons()
                    .update(cx, |daemons, cx| daemons.forget(daemon, cx));
            }
            Self::Worker { daemon, worker } => cx.send(daemon, Request::RemoveWorker(worker)),
        }
        None
    }
}
