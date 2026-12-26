use super::{Mascot, MascotKind, Mood};
use gpui_kit::{
    component::{ActiveTheme as _, StyledExt as _, button::Button, h_flex, v_flex},
    prelude::*,
    *,
};

/// Fills a pane that has nothing to show, or shows that something went wrong: who,
/// what, and one or two ways on.
#[derive(IntoElement)]
pub struct Empty {
    mascot: (MascotKind, Mood),
    title: SharedString,
    detail: Option<SharedString>,
    actions: Vec<Button>,
}

impl Empty {
    /// The hermit crab, idle, over a short sentence.
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            mascot: (MascotKind::HermitCrab, Mood::Idle),
            title: title.into(),
            detail: None,
            actions: Vec::new(),
        }
    }
    /// Something is wrong: a worried crab.
    pub fn problem(title: impl Into<SharedString>) -> Self {
        Self::new(title).mascot(MascotKind::HermitCrab, Mood::Worried)
    }
    pub fn mascot(mut self, who: MascotKind, mood: Mood) -> Self {
        self.mascot = (who, mood);
        self
    }
    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }
    pub fn action(mut self, button: Button) -> Self {
        self.actions.push(button);
        self
    }
}

impl RenderOnce for Empty {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let (who, mood) = self.mascot;
        let words = [Some(&self.title), self.detail.as_ref()];
        let words: Vec<&str> = words.into_iter().flatten().map(|w| w.as_ref()).collect();
        v_flex()
            .id("empty")
            .test_support()
            .role(Role::Group)
            .aria_label(words.join(". "))
            .size_full()
            .items_center()
            .justify_center()
            .p_6()
            .child(Mascot::new(who, mood).size(px(88.)))
            .child(div().mt_4().text_base().font_semibold().child(self.title))
            .children(self.detail.map(|detail| {
                div()
                    .mt_1()
                    .max_w(px(380.))
                    .text_center()
                    .text_color(cx.theme().muted_foreground)
                    .child(detail)
            }))
            .when(!self.actions.is_empty(), |this| {
                this.child(h_flex().mt_4().gap_2().children(self.actions))
            })
    }
}
