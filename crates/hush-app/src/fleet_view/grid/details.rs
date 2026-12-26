//! What is known about a core, and claiming or releasing it. Shown for the core under
//! the pointer or the keyboard's cursor, and kept open, with buttons, on a click.

use super::{CoreGrid, load};
use crate::{
    fleet::{Fleet, FleetExt as _, Of},
    fleet_view::marks::Mark,
    theme::ActiveHush as _,
    thread::open_agent,
    ui::{AgentAvatar, Ago, AvatarSize, ForFingers as _, fmt, hairline, status},
};
use gpui_kit::{
    component::{
        ActiveTheme as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        command::{Command, CommandItem, CommandState},
        h_flex, v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{
    agent::{Agent, AgentOrigin},
    fleet::{CoreClass, CoreLease, CoreRequest, CoreSet, Os},
    ids::{AgentId, LeaseId},
};
use hush_protocol::Request;
use load::Whose;

/// The details kept open.
pub(super) struct Claiming {
    what: What,
    problem: Option<SharedString>,
    asking: Option<Task<()>>,
}

enum What {
    /// The core at the cursor, with the focus on the button that releases it.
    Held(FocusHandle),
    /// Free cores, as places in the layout, and the list to pick an agent from.
    Free(Vec<usize>, Entity<CommandState>),
}

impl Claiming {
    fn new(what: What) -> Self {
        Self {
            what,
            problem: None,
            asking: None,
        }
    }

    pub fn held(window: &mut Window, cx: &mut Context<CoreGrid>) -> Self {
        let button = cx.focus_handle();
        let focus = button.clone();
        window.defer(cx, move |window, cx| focus.focus(window, cx));
        Self::new(What::Held(button))
    }

    pub fn free(places: Vec<usize>, window: &mut Window, cx: &mut Context<CoreGrid>) -> Self {
        let list = cx.new(|cx| CommandState::new(window, cx));
        // Once it is on screen.
        let focus = list.clone();
        window.defer(cx, move |window, cx| {
            focus.update(cx, |list, cx| list.focus(window, cx));
        });
        Self::new(What::Free(places, list))
    }
}

impl CoreGrid {
    /// The card to show now, if any, under the grid so that it hides no core.
    pub(super) fn details(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let by_keyboard = self.walked && self.focus.is_focused(window);
        let (places, card) = match &self.claiming {
            Some(claiming) => match &claiming.what {
                What::Held(button) => (
                    vec![self.cursor],
                    self.core_card(self.cursor, Some(button), cx)?,
                ),
                What::Free(places, list) => (places.clone(), self.claim_card(places, list, cx)?),
            },
            None if self.dragging || self.anchor.is_some() => return None,
            None if self.lingered => {
                let place = self.hovered?;
                (vec![place], self.core_card(place, None, cx)?)
            }
            None if by_keyboard => (vec![self.cursor], self.core_card(self.cursor, None, cx)?),
            None => return None,
        };
        let cell = self.layout.cells.get(*places.last()?)?.bounds;
        let column = Bounds::new(
            point(cell.left(), px(0.)),
            size(cell.size.width, self.layout.size.height),
        );
        let open = self.claiming.is_some();
        let theme = cx.theme();
        let card = v_flex()
            .id("core-details")
            .test_support()
            .w(px(300.))
            .p_3()
            .gap_2()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_md()
            .text_sm()
            .text_color(theme.foreground)
            .when(open, |this| {
                this.occlude()
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| this.shut(cx)))
            })
            .child(card);
        let place = anchored()
            .position_mode(AnchoredPositionMode::Local)
            .attach(column, Anchor::BottomLeft)
            .anchor(Anchor::TopLeft)
            .offset(point(px(0.), px(8.)))
            .child(card);
        // At the grid's corner, where the places of the cells count from.
        let corner = div().absolute().top_0().left_0();
        Some(
            corner
                .child(deferred(place).with_priority(1))
                .into_any_element(),
        )
    }

    /// `release` is the focus of the button for that, when it is to have one.
    fn core_card(
        &self,
        place: usize,
        release: Option<&FocusHandle>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let info = self.info.as_ref()?;
        let at = self.layout.cells.get(place)?.core;
        let core = info.cores.get(at)?;
        let quiet = cx.theme().muted_foreground;
        let class = match core.class {
            CoreClass::Performance => "Performance",
            CoreClass::Efficiency => "Efficiency",
            CoreClass::LowPower => "Low power",
            CoreClass::Uniform => "",
        };
        let threads = info.cores.iter().filter(|c| c.physical == core.physical);
        let twins: CoreSet = threads
            .map(|c| c.index)
            .filter(|i| *i != core.index)
            .collect();
        let shared = (!twins.is_empty()).then(|| format!("shares its hardware with {twins}"));
        let about: Vec<String> = [Some(class.to_string()).filter(|c| !c.is_empty()), shared]
            .into_iter()
            .flatten()
            .collect();
        let parts = self.now.get(at);
        let fleet = cx.fleet();
        let line = |swatch: AnyElement, name: SharedString, percent: f32| {
            h_flex()
                .gap_2()
                .child(swatch)
                .child(div().flex_1().min_w_0().truncate().child(name))
                .child(fmt::percent(percent))
        };
        let plain = |color: Hsla| {
            div()
                .flex_none()
                .w(px(10.))
                .h(px(18.))
                .rounded(px(3.))
                .bg(color)
                .into_any_element()
        };
        let whose = parts.map(|parts| {
            let shown = parts
                .iter()
                .filter(|(whose, percent)| *percent >= 0.5 && *whose != Whose::Unknown);
            v_flex()
                .gap_1()
                .children(shown.map(|(whose, percent)| match whose {
                    Whose::Agent(id) => {
                        let agent = fleet.agent(*id);
                        let name = agent.map_or("An agent".into(), |a| a.persona.name.clone());
                        let swatch = Mark::of(*id, cx).swatch().into_any_element();
                        line(swatch, name.into(), *percent)
                    }
                    _ => line(plain(cx.hush().load[0]), "Other programs".into(), *percent),
                }))
        });
        let hidden = parts.is_some() && info.os == Os::MacOs;
        let lease = self.holders.get(at).and_then(Option::as_ref);
        let lease = lease.and_then(|h| fleet.leases().find(|l| l.id == h.lease));
        let held = lease.map(|lease| self.lease_lines(&lease, &fleet, cx));
        let ids = lease.map(|lease| (lease.id, lease.agent, lease.cores.len()));
        let problem = self.claiming.as_ref().and_then(|c| c.problem.clone());
        let busy = self.claiming.as_ref().is_some_and(|c| c.asking.is_some());
        let card = v_flex()
            .gap_2()
            .child(
                h_flex()
                    .justify_between()
                    .child(div().font_semibold().child(format!("Core {}", core.index)))
                    .child(match parts {
                        Some(parts) => format!("{} busy", fmt::percent(load::total(parts))),
                        None => "Not measured".into(),
                    }),
            )
            .when(!about.is_empty(), |this| {
                let mut text = about.join(", ");
                if let Some(first) = text.get_mut(..1) {
                    first.make_ascii_uppercase();
                }
                this.child(div().text_xs().text_color(quiet).child(text))
            })
            .children(whose)
            .when(hidden, |this| {
                let text = "macOS does not say whose load this is.";
                this.child(div().text_xs().text_color(quiet).child(text))
            })
            .child(hairline(cx))
            .child(match held {
                Some(held) => held,
                None => div()
                    .text_xs()
                    .text_color(quiet)
                    .child("Free. Click to claim it for an agent, or drag over several.")
                    .into_any_element(),
            })
            .children(problem.map(|text| problem_line(text, cx)))
            .when_some(
                ids.zip(release),
                |this, ((lease, agent, count), release)| {
                    this.child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("release-cores")
                                    .for_fingers(cx)
                                    .track_focus(release)
                                    .small()
                                    .outline()
                                    .label(match count {
                                        1 => "Release this core".to_string(),
                                        n => format!("Release all {n} cores"),
                                    })
                                    .loading(busy)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let request = Request::ReleaseCores { lease };
                                        this.ask(request, window, cx);
                                    })),
                            )
                            .child(open_thread(agent, cx)),
                    )
                },
            );
        Some(card.into_any_element())
    }

    fn lease_lines(&self, lease: &Of<CoreLease>, fleet: &Fleet, cx: &App) -> AnyElement {
        let quiet = cx.theme().muted_foreground;
        let agent = fleet.agent(lease.agent);
        let until = if lease.by_user {
            "You gave it these cores. They stay claimed until you release them."
        } else {
            "It claimed them itself. The claim ends with its turn."
        };
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .gap_2()
                    .child(Mark::of(lease.agent, cx).swatch())
                    .children(agent.map(|a| AgentAvatar::new(&a).size(AvatarSize::Small)))
                    .child(div().flex_1().min_w_0().truncate().child(match agent {
                        Some(agent) => format!("Claimed by {}", agent.persona.name),
                        None => "Claimed".into(),
                    }))
                    .child(
                        h_flex()
                            .flex_none()
                            .text_xs()
                            .text_color(quiet)
                            .child(Ago::new(("held", lease_key(lease.id)), lease.since)),
                    ),
            )
            .children(lease.reason.clone().map(|reason| {
                div()
                    .text_xs()
                    .line_clamp(4)
                    .child(SharedString::from(reason))
            }))
            .child(
                div()
                    .text_xs()
                    .text_color(quiet)
                    .child(format!("Cores {}. {until}", lease.cores)),
            )
            .into_any_element()
    }

    fn claim_card(
        &self,
        places: &[usize],
        list: &Entity<CommandState>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let info = self.info.as_ref()?;
        let quiet = cx.theme().muted_foreground;
        let fleet = cx.fleet();
        let claiming = self.claiming.as_ref()?;
        let cores = self.core_set(places);
        // Its daemon has to know the machine, so only agents of the same one.
        let mut agents: Vec<Of<Agent>> = fleet
            .agents()
            .filter(|a| a.daemon == self.daemon && a.origin != AgentOrigin::Native)
            .collect();
        agents.sort_by_key(|a| {
            let (tone, _) = status::agent(a.status);
            (std::cmp::Reverse(tone), std::cmp::Reverse(a.updated_at))
        });
        let ids: Vec<AgentId> = agents.iter().map(|a| a.id).collect();
        let items = agents.iter().map(|agent| {
            let held = self.held_by(agent.id, &fleet);
            let thread = fleet.thread(agent.thread).map(|t| t.title.clone());
            item(agent, thread.unwrap_or_default(), held)
        });
        let effect = if info.os.enforces_leases() {
            "Its commands will run on these cores only, until you release them."
        } else {
            "macOS cannot bind programs to cores. The claim keeps other agents off them and \
             limits how much its builds run at once, until you release it."
        };
        let list = Command::new(list)
            .placeholder("Find an agent")
            .bordered(false)
            .max_h(px(216.))
            .items(items.collect::<Vec<_>>())
            .empty(|_, _, cx| {
                div()
                    .py_4()
                    .text_center()
                    .text_color(cx.theme().muted_foreground)
                    .child("No such agent")
            })
            .on_confirm({
                let this = cx.weak_entity();
                move |at, window, cx| {
                    let Some(agent) = ids.get(at.row) else { return };
                    let _ = this.update(cx, |this, cx| this.claim(*agent, window, cx));
                }
            })
            .on_cancel({
                let this = cx.weak_entity();
                move |window, cx| {
                    let _ = this.update(cx, |this, cx| this.close(window, cx));
                }
            });
        let title = match cores.len() {
            1 => format!("Claim core {cores} for"),
            n => format!("Claim {n} cores for"),
        };
        Some(
            v_flex()
                .gap_2()
                .child(
                    h_flex()
                        .justify_between()
                        .gap_2()
                        .child(div().font_semibold().child(title))
                        .when(cores.len() > 1, |this| {
                            this.child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(quiet)
                                    .child(cores.to_string()),
                            )
                        }),
                )
                .child(div().mx(px(-12.)).child(list))
                .children(claiming.problem.clone().map(|text| problem_line(text, cx)))
                .child(div().text_xs().text_color(quiet).child(effect))
                .into_any_element(),
        )
    }

    fn core_set(&self, places: &[usize]) -> CoreSet {
        let cells = places.iter().filter_map(|p| self.layout.cells.get(*p));
        cells
            .filter_map(|cell| Some(self.cores().get(cell.core)?.index))
            .collect()
    }

    /// The cores an agent has on this machine already.
    fn held_by(&self, agent: AgentId, fleet: &Fleet) -> Option<CoreSet> {
        let mut leases = fleet.leases();
        let own = leases.find(|l| l.machine == self.machine && l.agent == agent);
        own.map(|l| l.cores.clone())
    }

    fn claim(&mut self, agent: AgentId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Claiming {
            what: What::Free(places, _),
            ..
        }) = &self.claiming
        else {
            return;
        };
        // A claim replaces the agent's last one, so ask for both together.
        let wanted = self.core_set(places);
        let held = self.held_by(agent, &cx.fleet()).unwrap_or_default();
        let request = Request::ClaimCores {
            agent,
            machine: self.machine,
            request: CoreRequest::Exact {
                cores: held.iter().chain(wanted.iter()).collect(),
            },
            reason: None,
        };
        self.ask(request, window, cx);
    }

    /// Send it, and close the details when it worked.
    fn ask(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        let answer = cx.call(self.daemon, request);
        let Some(claiming) = &mut self.claiming else {
            return;
        };
        claiming.problem = None;
        claiming.asking = Some(cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| match answer {
                Ok(_) => this.close(window, cx),
                Err(failure) => {
                    if let Some(claiming) = &mut this.claiming {
                        claiming.problem = Some(failure.message.into());
                        claiming.asking = None;
                    }
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }
}

fn lease_key(id: LeaseId) -> u64 {
    id.as_uuid().as_u128() as u64
}

fn open_thread(agent: AgentId, cx: &App) -> impl IntoElement + use<> {
    Button::new("open-thread")
        .for_fingers(cx)
        .small()
        .ghost()
        .label("Open thread")
        .on_click(move |_, _, cx| open_agent(agent, cx))
}

fn problem_line(text: SharedString, cx: &App) -> impl IntoElement {
    div()
        .id("claim-problem")
        .test_support()
        .text_xs()
        .text_color(cx.hush().failed)
        .child(text)
}

fn item(agent: &Agent, thread: String, held: Option<CoreSet>) -> CommandItem {
    let (seed, name) = (agent.persona.avatar_seed, agent.persona.name.clone());
    let detail: SharedString = match held {
        Some(cores) => format!("adds to {cores}").into(),
        None => thread.clone().into(),
    };
    CommandItem::new()
        .label(name.clone())
        .keywords([thread, agent.role.clone()])
        .child(move |_, cx| {
            h_flex()
                .w_full()
                .gap_2()
                .text_sm()
                .child(AgentAvatar::from_seed(seed).size(AvatarSize::Small))
                .child(div().flex_none().child(name.clone()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(cx.hush().faint)
                        .child(detail.clone()),
                )
        })
}
