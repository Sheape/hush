//! Choosing the mode and filling its slots.

use super::{
    modes::ModeCard,
    setup::{Mode, ROUNDS, Setup},
};
use crate::{
    fleet::DaemonId,
    theme::ActiveHush as _,
    ui::{ForFingers as _, SectionHeader, agent_spec::SpecButton, fmt},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::agent::AgentSpec;

/// The setup changed.
pub struct Edited;

pub struct Crew {
    pub setup: Setup,
    daemon: DaemonId,
    /// Fields for the slots of the mode on show, in their order.
    fields: Vec<Fields>,
    next_id: usize,
}

struct Fields {
    /// Stays with the slot when one before it is removed.
    id: usize,
    name: Entity<InputState>,
    brief: Entity<InputState>,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<Edited> for Crew {}

impl Crew {
    pub fn new(
        setup: Setup,
        daemon: DaemonId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            setup,
            daemon,
            fields: Vec::new(),
            next_id: 0,
        };
        this.lay_out(window, cx);
        this
    }

    pub fn load(
        &mut self,
        setup: Setup,
        daemon: DaemonId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Laying it out again would take the focus from a name being written.
        if self.setup != setup || self.daemon != daemon {
            self.setup = setup;
            self.daemon = daemon;
            self.lay_out(window, cx);
        }
        cx.notify();
    }

    fn lay_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.fields.clear();
        for at in 0..self.setup.slots().len() {
            let fields = self.fields_for(at, window, cx);
            self.fields.push(fields);
        }
    }

    fn fields_for(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) -> Fields {
        let id = self.next_id;
        self.next_id += 1;
        let (slot, mode) = (&self.setup.slots()[at], self.setup.mode);
        let hint = match mode {
            Mode::Pipeline => "What this stage does with what came before",
            _ => "What this one takes care of",
        };
        let (name, brief) = (slot.name.clone(), slot.brief.clone());
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(mode.label(at))
                .default_value(name)
        });
        let brief = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(hint)
                .default_value(brief)
        });
        let _subscriptions = [&name, &brief].map(|input| {
            cx.subscribe(input, move |this: &mut Self, _, event, cx| {
                if let InputEvent::Change = event {
                    this.wrote(id, cx);
                }
            })
        });
        Fields {
            id,
            name,
            brief,
            _subscriptions,
        }
    }

    fn wrote(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(at) = self.fields.iter().position(|f| f.id == id) else {
            return;
        };
        let fields = &self.fields[at];
        let name = fields.name.read(cx).value().to_string();
        let brief = fields.brief.read(cx).value().to_string();
        if let Some(slot) = self.setup.slot(at) {
            (slot.name, slot.brief) = (name, brief);
        }
        self.edited(cx);
    }

    fn edited(&mut self, cx: &mut Context<Self>) {
        cx.emit(Edited);
        cx.notify();
    }

    fn choose(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if self.setup.mode != mode {
            self.setup.mode = mode;
            self.lay_out(window, cx);
            self.edited(cx);
        }
    }

    fn set_spec(&mut self, id: usize, spec: AgentSpec, cx: &mut Context<Self>) {
        let at = self.fields.iter().position(|f| f.id == id);
        if let Some(slot) = at.and_then(|at| self.setup.slot(at)) {
            slot.spec = spec;
            self.edited(cx);
        }
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.setup.add();
        let fields = self.fields_for(self.setup.slots().len() - 1, window, cx);
        if self.setup.mode.briefed() {
            fields.name.update(cx, |input, cx| input.focus(window, cx));
        }
        self.fields.push(fields);
        self.edited(cx);
    }

    fn remove(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.fields.iter().position(|f| f.id == id) else {
            return;
        };
        if !self.setup.can_remove(at) {
            return;
        }
        self.setup.remove(at);
        self.fields.remove(at);
        for (at, fields) in self.fields.iter().enumerate() {
            let label = self.setup.mode.label(at);
            fields
                .name
                .update(cx, |input, cx| input.set_placeholder(label, window, cx));
        }
        self.edited(cx);
    }

    fn slot(&self, at: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (mode, slot, fields) = (self.setup.mode, &self.setup.slots()[at], &self.fields[at]);
        let (id, this) = (fields.id, cx.weak_entity());
        let label = mode.label(at);
        let name = div().flex_none().w(px(136.));
        let name = if mode.briefed() {
            let field = div().id(("slot-name", at)).child(
                Input::new(&fields.name)
                    .small()
                    .aria_label(format!("Name of {label}")),
            );
            name.child(field.test_support())
        } else {
            name.font_medium().child(label.clone())
        };
        v_flex()
            .id(("slot", id))
            .py_2()
            .gap_2()
            .border_t_1()
            .border_color(cx.hush().hairline)
            .child(
                h_flex()
                    .gap_3()
                    .min_h(px(24.))
                    .child(name)
                    .child(h_flex().flex_1().min_w_0().child(SpecButton::new(
                        ("slot-spec", id),
                        slot.spec.clone(),
                        self.daemon,
                        move |spec, _, cx| {
                            let _ = this.update(cx, |this, cx| this.set_spec(id, spec, cx));
                        },
                    )))
                    .when(self.setup.can_remove(at), |this| {
                        this.child(
                            Button::new(("slot-remove", at))
                                .for_fingers(cx)
                                .small()
                                .ghost()
                                .icon(IconName::Close)
                                .tooltip(format!("Remove {}", label.to_lowercase()))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.remove(id, window, cx)
                                })),
                        )
                    }),
            )
            .when(mode.briefed(), |this| {
                this.child(
                    Input::new(&fields.brief)
                        .small()
                        .aria_label(format!("What {label} does")),
                )
            })
    }

    fn rounds(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let rounds = self.setup.rounds;
        let step = |id: &'static str, icon, label, to: Option<u8>, cx: &mut Context<Self>| {
            Button::new(id)
                .for_fingers(cx)
                .xsmall()
                .outline()
                .icon(icon)
                .accessibility_label(label)
                .tooltip(label)
                .disabled(to.is_none())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.setup.rounds = to.unwrap_or(this.setup.rounds);
                    this.edited(cx);
                }))
        };
        let allowed = |to: Option<u8>| to.filter(|to| ROUNDS.contains(to));
        let (less, more) = (
            allowed(rounds.checked_sub(1)),
            allowed(rounds.checked_add(1)),
        );
        h_flex()
            .py_2()
            .gap_2()
            .border_t_1()
            .border_color(cx.hush().hairline)
            .child(div().w(px(136.)).font_medium().child("Stops after"))
            .child(step(
                "fewer-rounds",
                IconName::Minus,
                "One round less",
                less,
                cx,
            ))
            .child(fmt::plural(rounds.into(), "round"))
            .child(step(
                "more-rounds",
                IconName::Plus,
                "One round more",
                more,
                cx,
            ))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("or as soon as the reviewer is happy"),
            )
    }
}

impl Render for Crew {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (mode, this) = (self.setup.mode, cx.weak_entity());
        let cards = Mode::ALL.map(|one| {
            let this = this.clone();
            ModeCard::new(one, one == mode, move |window, cx| {
                let _ = this.update(cx, |this, cx| this.choose(one, window, cx));
            })
        });
        let slots = self.setup.slots().len();
        let note = match mode {
            Mode::Orchestrator => Some("The lead picks from these workers as it needs them."),
            Mode::Lanes => Some("Every lane gets the whole prompt and a worktree of its own."),
            Mode::Team => Some("Everyone starts with the prompt and their own brief."),
            Mode::Pipeline => Some("Each stage starts when the one before it is done."),
            Mode::Solo | Mode::Review => None,
        };
        let quiet = cx.theme().muted_foreground;
        v_flex()
            .w_full()
            .gap_5()
            .child(
                v_flex()
                    .gap_1()
                    .child(SectionHeader::new("How they work"))
                    .child(
                        h_flex()
                            .id("modes")
                            .role(Role::RadioGroup)
                            .aria_label("How they work")
                            .items_stretch()
                            .flex_wrap()
                            .gap_2()
                            .children(cards),
                    ),
            )
            .child(
                v_flex()
                    .child(SectionHeader::new(if mode == Mode::Solo {
                        "Who does it"
                    } else {
                        "Who works on it"
                    }))
                    .children(note.map(|note| div().pb_2().text_color(quiet).child(note)))
                    .children((0..slots).map(|at| self.slot(at, cx)))
                    .when(mode == Mode::Review, |this| this.child(self.rounds(cx)))
                    .children(mode.adds().map(|what| {
                        h_flex()
                            .pt_2()
                            .border_t_1()
                            .border_color(cx.hush().hairline)
                            .child(
                                Button::new("add-slot")
                                    .for_fingers(cx)
                                    .small()
                                    .ghost()
                                    .icon(IconName::Plus)
                                    .label(format!("Add a {what}"))
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.add(window, cx)),
                                    ),
                            )
                    })),
            )
    }
}
