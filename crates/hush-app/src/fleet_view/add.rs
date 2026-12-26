//! Adding a machine: one that runs hush, by pairing with it, or one that only compiles,
//! over ssh.

use super::{Goal, Wanted};
use crate::{
    fleet::{DaemonId, FleetExt as _},
    theme::ActiveHush as _,
    ui::{Chip, ForFingers as _, Markdown, Mascot, MascotKind, Mood, is_touch, switch},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonGroup, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        spinner::Spinner,
        switch::Switch,
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::fleet::MachineLink;
use hush_net::{Endpoint, PairingUrl};
use hush_protocol::{Failure, Peer, Request, Response};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    /// hush runs there.
    Pair,
    /// Nothing runs there.
    Ssh,
}

enum Peers {
    Looking,
    Found(Vec<Peer>),
    Failed(SharedString),
}

pub(super) struct AddMachine {
    peers: Peers,
    /// Set once a machine is chosen or is to be typed in.
    way: Option<Way>,
    address: Entity<InputState>,
    code: Entity<InputState>,
    name: Entity<InputState>,
    accepts_jobs: bool,
    problem: Option<SharedString>,
    asking: Option<Task<()>>,
    _looking: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl AddMachine {
    pub fn open(link: Option<PairingUrl>, window: &mut Window, cx: &mut App) {
        let form = cx.new(|cx| {
            let mut form = Self::new(window, cx);
            if let Some(PairingUrl { ref code, .. }) = link {
                let address = link.as_ref().map(|link| link.endpoint().to_string());
                form.choose(Way::Pair, address.unwrap_or_default(), window, cx);
                form.code
                    .update(cx, |input, cx| input.set_value(code.clone(), window, cx));
            } else if !can_ask(cx) {
                form.set_way(Way::Pair, window, cx);
            }
            form
        });
        window.open_dialog(cx, move |dialog, _, _| {
            let on_enter = form.clone();
            dialog
                .title("Add a machine")
                .w(px(500.))
                .child(form.clone())
                // Enter sends the form, which closes the dialog once it worked.
                .on_ok(move |_, window, cx| {
                    on_enter.update(cx, |form, cx| form.submit(window, cx));
                    false
                })
        });
    }

    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = |placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
        };
        let address = input("", window, cx);
        let code = input("Code or link", window, cx);
        let name = input("Its own name", window, cx);
        let _subscriptions = [&address, &code, &name]
            .map(|input| {
                cx.subscribe(input, |_, _, event, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify(); // what can be sent may differ
                    }
                })
            })
            .into();
        let mut form = Self {
            peers: Peers::Looking,
            way: None,
            address,
            code,
            name,
            accepts_jobs: true,
            problem: None,
            asking: None,
            _looking: Task::ready(()),
            _subscriptions,
        };
        if can_ask(cx) {
            form.look(cx);
        }
        form
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        self.peers = Peers::Looking;
        let daemon = asked(cx);
        let answer = cx.call(daemon, Request::DiscoverMachines);
        self._looking = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.peers = match answer {
                    Ok(Response::Peers { peers }) => Peers::Found(new_ones(peers, cx)),
                    Ok(_) => Peers::Failed("The daemon answered something else.".into()),
                    Err(failure) => Peers::Failed(failure.message.into()),
                };
                cx.notify();
            });
        });
        cx.notify();
    }

    fn choose(&mut self, way: Way, address: String, window: &mut Window, cx: &mut Context<Self>) {
        let known = !address.is_empty();
        self.set_way(way, window, cx);
        self.address
            .update(cx, |input, cx| input.set_value(address, window, cx));
        let first = if known && way == Way::Pair {
            &self.code
        } else {
            &self.address
        };
        first.update(cx, |input, cx| input.focus(window, cx));
    }

    fn set_way(&mut self, way: Way, window: &mut Window, cx: &mut Context<Self>) {
        self.way = Some(way);
        self.problem = None;
        self.asking = None;
        let example = match way {
            Way::Pair => "granite or 100.101.102.103",
            Way::Ssh => "you@host, or a name from your ssh config",
        };
        self.address
            .update(cx, |input, cx| input.set_placeholder(example, window, cx));
        cx.notify();
    }

    fn is_filled(&self, cx: &App) -> bool {
        let given = |input: &Entity<InputState>| !input.read(cx).value().trim().is_empty();
        match self.way {
            // A pairing link has both in one.
            Some(Way::Pair) => given(&self.address) && given(&self.code) || self.link(cx).is_some(),
            Some(Way::Ssh) => given(&self.address),
            None => false,
        }
    }

    /// A pairing link pasted into either field.
    fn link(&self, cx: &App) -> Option<PairingUrl> {
        let parse = |input: &Entity<InputState>| input.read(cx).value().trim().parse().ok();
        parse(&self.code).or_else(|| parse(&self.address))
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.asking.is_some() || !self.is_filled(cx) {
            return;
        }
        self.problem = None;
        let address = self.address.read(cx).value().trim().to_string();
        match self.way {
            Some(Way::Pair) => self.pair(&address, window, cx),
            Some(Way::Ssh) => self.add_worker(&address, window, cx),
            None => {}
        }
        cx.notify();
    }

    fn pair(&mut self, address: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (endpoint, code) = match self.link(cx) {
            Some(link) => (link.endpoint(), link.code),
            None => match address.parse::<Endpoint>() {
                Ok(endpoint) => {
                    let code = self.code.read(cx).value().trim().to_string();
                    (endpoint, code)
                }
                Err(why) => {
                    self.problem = Some(format!("That address does not work: {why}.").into());
                    return;
                }
            },
        };
        let daemons = cx.daemons();
        let paired = daemons.update(cx, |daemons, cx| daemons.pair(endpoint, code, cx));
        self.asking = Some(cx.spawn_in(window, async move |this, cx| {
            let paired = paired.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.finish(paired.map(|_| None), window, cx)
            });
        }));
    }

    fn add_worker(&mut self, address: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (destination, port) = destination(address);
        let name = self.name.read(cx).value().trim().to_string();
        let request = Request::AddMachine {
            name: Some(name).filter(|name| !name.is_empty()),
            link: MachineLink::Ssh { destination, port },
            accepts_jobs: self.accepts_jobs,
        };
        let daemon = asked(cx);
        let answer = cx.call(daemon, request);
        self.asking = Some(cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await.map(|response| match response {
                Response::Machine { machine } => Some(Goal::Show(machine)),
                _ => None,
            });
            let _ = this.update_in(cx, |this, window, cx| this.finish(answer, window, cx));
        }));
    }

    fn finish(
        &mut self,
        outcome: Result<Option<Goal>, Failure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.asking = None;
        match outcome {
            Ok(goal) => {
                window.close_dialog(cx);
                cx.set_global(Wanted(goal));
            }
            Err(failure) => self.problem = Some(failure.message.into()),
        }
        cx.notify();
    }

    // What it looks like --------------------------------------------------------------

    fn pick(&self, cx: &mut Context<Self>) -> AnyElement {
        let quiet = cx.theme().muted_foreground;
        let line = |text: SharedString| div().py_4().text_color(quiet).child(text);
        let peers = match &self.peers {
            Peers::Looking => h_flex()
                .gap_2()
                .child(Spinner::new().small())
                .child(line("Looking for machines on your tailnet".into()))
                .into_any_element(),
            Peers::Failed(why) => h_flex()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .py_3()
                        .text_color(quiet)
                        .child(Markdown::new("discover-problem", why.clone())),
                )
                .child(
                    Button::new("look-again")
                        .for_fingers(cx)
                        .small()
                        .outline()
                        .label("Look again")
                        .on_click(cx.listener(|this, _, _, cx| this.look(cx))),
                )
                .into_any_element(),
            Peers::Found(peers) if peers.is_empty() => {
                line("No other machines on your tailnet.".into()).into_any_element()
            }
            Peers::Found(peers) => v_flex()
                .id("peers")
                .max_h(px(312.))
                .overflow_y_scroll()
                .mx(px(-8.))
                .children(peers.iter().enumerate().map(|(i, peer)| row(i, peer, cx)))
                .into_any_element(),
        };
        v_flex()
            .gap_3()
            .child(peers)
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_between()
                    .child(div().text_color(quiet).child("Not in the list?"))
                    .child(
                        Button::new("by-hand")
                            .for_fingers(cx)
                            .outline()
                            .label("Type an address")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.choose(Way::Ssh, String::new(), window, cx)
                            })),
                    ),
            )
            .into_any_element()
    }

    fn form(&self, way: Way, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let quiet = cx.theme().muted_foreground;
        let busy = self.asking.is_some();
        let field = |label: &'static str, input: AnyElement| {
            h_flex()
                .gap_3()
                .child(div().flex_none().w(px(72.)).text_color(quiet).child(label))
                .child(div().flex_1().child(input))
        };
        let tab = |id: &'static str, label: &'static str, this_way: Way| {
            Button::new(id)
                .for_fingers(cx)
                .label(label)
                .selected(way == this_way)
                .on_click(
                    cx.listener(move |this, _, window, cx| this.set_way(this_way, window, cx)),
                )
        };
        let explain = match way {
            Way::Pair => {
                "Agents can run there. On that machine run `hush pair` and enter the code it \
                 prints. The link it prints works too."
            }
            Way::Ssh => {
                "Agents can build and test there. hush logs in with your own ssh keys, installs \
                 nothing and shows its cores and memory here."
            }
        };
        let jobs = h_flex()
            .justify_between()
            .child(
                v_flex().child("Accepts jobs").child(
                    div()
                        .text_xs()
                        .text_color(quiet)
                        .child("Agents may send builds and tests there."),
                ),
            )
            .child(switch(
                Switch::new("accepts-jobs").accessibility_label("Accepts jobs"),
                self.accepts_jobs,
                true,
                cx.listener(|this, on: &bool, _, cx| {
                    this.accepts_jobs = *on;
                    cx.notify();
                }),
                cx,
            ));
        let _ = window;
        let choice = can_ask(cx);
        v_flex()
            .gap_4()
            .when(choice, |this| {
                this.child(
                    ButtonGroup::new("way")
                        .outline()
                        .child(tab("way-pair", "hush runs there", Way::Pair))
                        .child(tab("way-ssh", "Only over ssh", Way::Ssh)),
                )
            })
            .child(
                div()
                    .text_color(quiet)
                    .child(Markdown::new(("explain", way as usize), explain)),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(field(
                        "Address",
                        Input::new(&self.address)
                            .id("address")
                            .for_fingers(cx)
                            .into_any_element(),
                    ))
                    .child(match way {
                        Way::Pair => field(
                            "Code",
                            Input::new(&self.code)
                                .id("code")
                                .for_fingers(cx)
                                .into_any_element(),
                        ),
                        Way::Ssh => field(
                            "Name",
                            Input::new(&self.name)
                                .id("name")
                                .for_fingers(cx)
                                .into_any_element(),
                        ),
                    }),
            )
            .when(way == Way::Ssh, |this| this.child(jobs))
            .children(self.problem.clone().map(|problem| {
                div()
                    .id("add-problem")
                    .test_support()
                    .px_3()
                    .py_2()
                    .rounded(cx.theme().radius)
                    .bg(cx.hush().failed.opacity(0.12))
                    .child(Markdown::new("problem", problem))
            }))
            .child(
                h_flex()
                    .justify_between()
                    .child(div().when(choice, |this| {
                        let back = Button::new("back").for_fingers(cx).ghost();
                        let back = back.icon(IconName::ArrowLeft).label("Back");
                        this.child(back.on_click(cx.listener(|this, _, _, cx| {
                            this.way = None;
                            this.asking = None;
                            this.problem = None;
                            cx.notify();
                        })))
                    }))
                    .child(
                        Button::new("submit")
                            .for_fingers(cx)
                            .primary()
                            .loading(busy)
                            .disabled(!self.is_filled(cx))
                            .label(match (way, busy) {
                                (Way::Pair, false) => "Pair",
                                (Way::Pair, true) => "Pairing",
                                (Way::Ssh, false) => "Add",
                                (Way::Ssh, true) => "Trying to log in",
                            })
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
            .into_any_element()
    }
}

impl Render for AddMachine {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().text_sm().child(match self.way {
            None => self.pick(cx),
            Some(way) => self.form(way, window, cx),
        })
    }
}

fn row(at: usize, peer: &Peer, cx: &mut Context<AddMachine>) -> impl IntoElement + use<> {
    let (quiet, hover, ring) = (
        cx.theme().muted_foreground,
        cx.theme().muted,
        cx.theme().ring,
    );
    let system = peer.os.to_lowercase();
    let (who, supported) = match system.as_str() {
        "macos" | "darwin" => (MascotKind::Ferris, true),
        "linux" => (MascotKind::Penguin, true),
        _ => (MascotKind::HermitCrab, false),
    };
    let usable = peer.online && supported;
    let mood = if usable { Mood::Idle } else { Mood::Asleep };
    let state = match (supported, peer.online, peer.has_daemon) {
        (false, ..) => Chip::new(format!("{} is not supported", peer.os)),
        (true, false, _) => Chip::new("Offline"),
        (true, true, true) => Chip::new("hush runs there").color(cx.hush().working),
        (true, true, false) => Chip::new("ssh only"),
    };
    let way = if peer.has_daemon { Way::Pair } else { Way::Ssh };
    let address = peer.address.clone();
    let about: Vec<&str> = [Some(peer.address.as_str()), peer.owner.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    h_flex()
        .id(("peer", at))
        .test_support()
        .role(Role::Button)
        .aria_label(format!("Add {}", peer.name))
        .h(px(48.))
        .flex_none()
        .px(px(7.))
        .gap_3()
        .rounded(cx.theme().radius)
        .border_1()
        .border_color(transparent_black())
        .child(Mascot::new(who, mood).size(px(30.)))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().truncate().child(peer.name.clone()))
                .child(
                    div()
                        .truncate()
                        .text_xs()
                        .text_color(quiet)
                        .child(about.join(", ")),
                ),
        )
        .child(state)
        .map(|this| {
            if !usable {
                return this.opacity(0.55);
            }
            this.tab_index(0)
                .cursor_pointer()
                .hover(|this| this.bg(hover))
                .focus_visible(|this| this.border_color(ring))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.choose(way, address.clone(), window, cx)
                }))
        })
}

/// Whether any daemon can look around or log in. A phone runs none itself.
fn can_ask(cx: &App) -> bool {
    !is_touch(cx) || cx.daemons().read(cx).list().iter().any(|d| d.is_online())
}

/// The daemon that looks around and logs in: the one here, or else any that answers.
fn asked(cx: &App) -> DaemonId {
    let daemons = cx.daemons();
    let mut online = daemons.read(cx).list().iter().filter(|d| d.is_online());
    online.next().map_or(DaemonId::LOCAL, |d| d.id)
}

/// Leaves out machines that are in the fleet, and puts those that can be added first.
fn new_ones(peers: Vec<Peer>, cx: &App) -> Vec<Peer> {
    let mut known: Vec<String> = Vec::new();
    let host = |address: &str| {
        let host = address.rsplit('@').next().unwrap_or(address);
        let host = host.trim_start_matches("ws://");
        host.split(':').next().unwrap_or(host).to_lowercase()
    };
    for machine in cx.fleet().machines() {
        known.extend(machine.info.iter().map(|i| i.hostname.to_lowercase()));
        match &machine.link {
            MachineLink::Local => {}
            MachineLink::Daemon { address } => known.push(host(address)),
            MachineLink::Ssh { destination, .. } => known.push(host(destination)),
        }
    }
    let daemons = cx.daemons();
    let paired = daemons
        .read(cx)
        .list()
        .iter()
        .filter_map(|d| d.paired.as_ref());
    known.extend(paired.map(|paired| host(&paired.address)));
    let mut peers: Vec<Peer> = peers
        .into_iter()
        .filter(|p| !known.contains(&p.address.to_lowercase()))
        .filter(|p| !known.contains(&p.name.to_lowercase()))
        .filter(|p| !matches!(p.os.to_lowercase().as_str(), "android" | "ios" | "tvos"))
        .collect();
    peers.sort_by_key(|p| (!p.online, !p.has_daemon, p.name.to_lowercase()));
    peers
}

/// `you@host:2222` as ssh wants it. An IPv6 address keeps its colons.
fn destination(address: &str) -> (String, Option<u16>) {
    match address.split_once(':') {
        Some((host, port)) if port.parse::<u16>().is_ok() => (host.into(), port.parse().ok()),
        _ => (address.into(), None),
    }
}
