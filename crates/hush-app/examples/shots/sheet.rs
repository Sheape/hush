//! The shared components side by side, to judge them together.

use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme as _, h_flex, v_flex},
    prelude::*,
    *,
};
use hush_app::{
    fleet::FleetExt as _,
    theme::ActiveHush as _,
    ui::{
        AgentAvatar, AvatarSize, Chip, DiffView, HarnessGlyph, Mascot, MascotKind, Meter, Mood,
        SectionHeader,
    },
};
use hush_core::{agent::AgentStatus, harness::HarnessKind};

pub struct Sheet;

const PATCH: &str = "\
--- a/src/retry.rs
+++ b/src/retry.rs
@@ -4,3 +4,4 @@
 fn wait(attempt: u32) -> Duration {
-    Duration::from_millis(200 << attempt)
+    let base = 200 << attempt.min(5);
+    Duration::from_millis(base + jitter(base / 4))
 }
";

impl Render for Sheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let surface = cx.theme().background;
        let glyphs = |size: f32, cx: &App| {
            let color = cx.theme().foreground;
            h_flex().gap_4().children(
                HarnessKind::ALL.map(|kind| HarnessGlyph::new(kind).size(px(size)).color(color)),
            )
        };
        let sizes = [
            AvatarSize::Small,
            AvatarSize::Medium,
            AvatarSize::Large,
            AvatarSize::Huge,
        ];
        let statuses = [
            AgentStatus::Working,
            AgentStatus::Waiting,
            AgentStatus::Done,
            AgentStatus::Failed,
            AgentStatus::Idle,
        ];
        let fleet = cx.fleet();
        let agents: Vec<_> = fleet.agents().take(12).collect();
        let hush = cx.hush();
        v_flex()
            .size_full()
            .p_6()
            .gap_4()
            .bg(surface)
            .text_sm()
            .text_color(cx.theme().foreground)
            .child(SectionHeader::new("Harness glyphs at 12, 16 and 48 px"))
            .child(glyphs(12., cx))
            .child(glyphs(16., cx))
            .child(glyphs(48., cx))
            .child(SectionHeader::new("Avatars"))
            .children(sizes.map(|size| {
                h_flex()
                    .gap_4()
                    .children(
                        agents
                            .iter()
                            .zip(statuses.iter().cycle())
                            .map(|(agent, status)| {
                                AgentAvatar::new(agent).size(size).ring(*status).on(surface)
                            }),
                    )
            }))
            .child(SectionHeader::new("Mascots"))
            .child(
                h_flex().gap_4().children(
                    [
                        MascotKind::Ferris,
                        MascotKind::HermitCrab,
                        MascotKind::Penguin,
                    ]
                    .into_iter()
                    .flat_map(|who| {
                        [Mood::Happy, Mood::Asleep, Mood::Worried]
                            .map(|mood| Mascot::new(who, mood).size(px(72.)))
                    }),
                ),
            )
            .child(SectionHeader::new("Meters and chips"))
            .child(
                h_flex()
                    .gap_4()
                    .child(
                        Meter::new("a", "a third", 34.)
                            .color(hush.load[0])
                            .tick(Some(50.)),
                    )
                    .child(
                        Meter::new("b", "most", 78.)
                            .color(hush.load[1])
                            .tick(Some(60.)),
                    )
                    .child(Meter::new("c", "all", 100.).color(hush.load[2]))
                    .child(Meter::new("d", "none", 0.).color(hush.load[2])),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(Chip::new("Orchestrator"))
                    .child(Chip::new("main").icon(IconName::GitBranch))
                    .child(Chip::new("Waiting for you").color(hush.waiting)),
            )
            .child(SectionHeader::new("Diff"))
            .child(DiffView::new("diff", PATCH))
    }
}
