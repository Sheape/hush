use super::{HarnessGlyph, status};
use crate::{fleet::Of, theme::ActiveHush as _};
use gpui_kit::{component::ActiveTheme as _, prelude::*, *};
use hush_core::{
    agent::{Agent, AgentStatus},
    fleet::{Machine, MachineStatus, Os},
    harness::HarnessKind,
};
use std::{cell::RefCell, collections::HashMap, sync::Arc, time::Duration};

pub use hush_avatar::{Mascot as MascotKind, Mood};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Picture {
    Agent(u64),
    Mascot(MascotKind, Mood),
}

/// Draws a [`Picture`] so many points wide.
enum Drawing {}

impl Asset for Drawing {
    type Source = (Picture, u32);
    type Output = Option<Arc<RenderImage>>;

    fn load(
        (picture, points): Self::Source,
        cx: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        let renderer = cx.svg_renderer();
        async move {
            let svg = match picture {
                Picture::Agent(seed) => hush_avatar::svg(seed),
                Picture::Mascot(who, mood) => hush_avatar::mascot(who, mood),
            };
            // Without a stated size it would be rasterised 4800 pixels wide.
            let sized = svg.replacen(
                "<svg ",
                &format!(r#"<svg width="{points}" height="{points}" "#),
                1,
            );
            renderer.render_single_frame(sized.as_bytes(), 1.0).ok()
        }
    }
}

const RECENT: usize = 128;

#[derive(Default)]
struct Drawings(RefCell<Recent>);
impl Global for Drawings {}

#[derive(Default)]
struct Recent {
    pictures: HashMap<(Picture, u32), bool>,
    used: usize,
    scheduled: bool,
}

fn drawing(
    picture: Picture,
    size: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    let key = (picture, f32::from(size).ceil() as u32);
    remember(key, cx);
    window.use_asset::<Drawing>(&key, cx).flatten()
}

fn remember(key: (Picture, u32), cx: &mut App) {
    let drawings = match cx.try_global::<Drawings>() {
        Some(drawings) => drawings,
        None => cx.default_global::<Drawings>(),
    };
    let mut recent = drawings.0.borrow_mut();
    if recent.pictures.insert(key, true) != Some(true) {
        recent.used += 1;
    }
    if !recent.scheduled && (recent.used >= RECENT || recent.pictures.len() > 2 * RECENT) {
        recent.scheduled = true;
        drop(recent);
        cx.defer(trim_drawings);
    }
}

fn trim_drawings(cx: &mut App) {
    let mut recent = cx.global::<Drawings>().0.take();
    recent.pictures.retain(|key, used| {
        if std::mem::take(used) {
            return true;
        }
        let Some(image) = cx.fetch_asset::<Drawing>(key) else {
            return true;
        };
        cx.remove_asset::<Drawing>(key);
        if let Some(image) = image {
            cx.drop_image(image, None);
        }
        false
    });
    recent.used = 0;
    recent.scheduled = false;
    cx.global::<Drawings>().0.replace(recent);
}

/// A face as a bitmap, for elements that paint faces themselves. `None` until it is
/// drawn, and then the current view renders again.
pub fn face(
    seed: u64,
    size: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    drawing(Picture::Agent(seed), size, window, cx)
}

fn picture(picture: Picture, size: Pixels, window: &mut Window, cx: &mut App) -> AnyElement {
    match drawing(picture, size, window, cx) {
        Some(image) => img(image)
            .size(size)
            .flex_none()
            .rounded_full() // a parent's radius would not clip it
            .into_any_element(),
        None => {
            let color = match picture {
                Picture::Agent(seed) => {
                    let [r, g, b] = hush_avatar::background(seed);
                    rgb(u32::from_be_bytes([0, r, g, b])).into()
                }
                Picture::Mascot(..) => cx.theme().muted,
            };
            div()
                .size(size)
                .flex_none()
                .rounded_full()
                .bg(color)
                .into_any_element()
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum AvatarSize {
    /// 20 px, for lists and running text. No badge.
    Small,
    /// 28 px, for strips, trees and message authors.
    #[default]
    Medium,
    /// 40 px, for cards.
    Large,
    /// 72 px, for one agent alone.
    Huge,
}

impl AvatarSize {
    pub fn px(self) -> Pixels {
        px(match self {
            Self::Small => 20.,
            Self::Medium => 28.,
            Self::Large => 40.,
            Self::Huge => 72.,
        })
    }

    /// The badge's side and the glyph's.
    fn badge(self) -> Option<(f32, f32)> {
        match self {
            Self::Small => None,
            Self::Medium => Some((15., 11.)),
            Self::Large => Some((18., 12.)),
            Self::Huge => Some((24., 16.)),
        }
    }
}

/// An agent's face, with its harness at the lower right and, on request, a ring in
/// the colour of its status. The ring breathes while the agent works.
#[derive(IntoElement)]
pub struct AgentAvatar {
    seed: u64,
    size: AvatarSize,
    harness: Option<HarnessKind>,
    ring: Option<AgentStatus>,
    surface: Option<Hsla>,
}

impl AgentAvatar {
    pub fn new(agent: &Agent) -> Self {
        Self {
            harness: Some(agent.spec.harness),
            ..Self::from_seed(agent.persona.avatar_seed)
        }
    }
    /// A face without an agent, as in a picker.
    pub fn from_seed(seed: u64) -> Self {
        Self {
            seed,
            size: AvatarSize::default(),
            harness: None,
            ring: None,
            surface: None,
        }
    }
    pub fn size(mut self, size: AvatarSize) -> Self {
        self.size = size;
        self
    }
    /// Leave the harness out where it is said beside the face.
    pub fn plain(mut self) -> Self {
        self.harness = None;
        self
    }
    /// Adds 6 px to the width and height.
    pub fn ring(mut self, status: AgentStatus) -> Self {
        self.ring = Some(status);
        self
    }
    /// The colour behind it if not the window's, to cut the badge out of the face.
    pub fn on(mut self, surface: Hsla) -> Self {
        self.surface = Some(surface);
        self
    }
}

impl RenderOnce for AgentAvatar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let face = self.size.px();
        let outer = if self.ring.is_some() {
            face + px(6.)
        } else {
            face
        };
        let surface = self.surface.unwrap_or(cx.theme().background);
        let ring = self.ring.map(|status| {
            let color = status::agent(status).0.color(cx);
            let ring = div()
                .absolute()
                .size_full()
                .rounded_full()
                .border(px(1.5))
                .border_color(color);
            match status {
                AgentStatus::Working | AgentStatus::Starting => {
                    // Slowly and at few frames: each one redraws the view around it.
                    let breath = Animation::new(Duration::from_millis(2400))
                        .repeat_synced()
                        .with_max_fps(12.);
                    ring.with_animation(("breath", self.seed), breath, |ring, t| {
                        let wave = (t * std::f32::consts::TAU).cos() * 0.5 + 0.5;
                        ring.opacity(0.35 + 0.65 * wave)
                    })
                    .into_any_element()
                }
                AgentStatus::Idle | AgentStatus::Stopped => ring.opacity(0.45).into_any_element(),
                _ => ring.into_any_element(),
            }
        });
        let badge = self
            .harness
            .zip(self.size.badge())
            .map(|(kind, (side, glyph))| {
                div()
                    .absolute()
                    .right(px(-3.))
                    .bottom(px(-3.))
                    .size(px(side + 3.))
                    .rounded(px(side * 0.3 + 1.5))
                    .bg(surface)
                    .p(px(1.5))
                    .child(
                        div()
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(side * 0.3))
                            .bg(cx.theme().foreground)
                            .child(
                                HarnessGlyph::new(kind)
                                    .size(px(glyph))
                                    .color(cx.theme().background),
                            ),
                    )
            });
        div()
            .relative()
            .flex_none()
            .size(outer)
            .flex()
            .items_center()
            .justify_center()
            .children(ring)
            .child(picture(Picture::Agent(self.seed), face, window, cx))
            .children(badge)
    }
}

/// Up to three small overlapping faces, then a count.
#[derive(IntoElement)]
pub struct AvatarStack {
    seeds: Vec<u64>,
    surface: Hsla,
}

impl AvatarStack {
    /// The most relevant agents first. `surface` is the colour behind the stack.
    pub fn new<'a>(agents: impl IntoIterator<Item = Of<'a, Agent>>, surface: Hsla) -> Self {
        let agents = agents.into_iter();
        Self {
            seeds: agents.map(|a| a.it.persona.avatar_seed).collect(),
            surface,
        }
    }
}

impl RenderOnce for AvatarStack {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let more = self.seeds.len().saturating_sub(3);
        let (shown, surface, faint) = (3 - usize::from(more > 0), self.surface, cx.hush().faint);
        div()
            .flex()
            .flex_none()
            .children(self.seeds.iter().take(shown).enumerate().map(|(i, seed)| {
                div()
                    .when(i > 0, |this| this.ml(px(-8.)))
                    .rounded_full()
                    .border(px(1.5))
                    .border_color(surface)
                    .child(picture(Picture::Agent(*seed), px(18.), window, cx))
            }))
            .when(more > 0, |this| {
                this.child(
                    div()
                        .ml(px(-8.))
                        .size(px(21.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .border(px(1.5))
                        .border_color(surface)
                        .bg(cx.theme().muted)
                        .text_size(px(9.))
                        .text_color(faint)
                        .child(format!("+{}", more + 1)),
                )
            })
    }
}

/// Up to three faces, or two and a count, in a box that is always [`Self::SIZE`] wide,
/// so that what stands beside it lines up in a list.
#[derive(IntoElement)]
pub struct AvatarCluster {
    seeds: Vec<u64>,
    count: usize,
    surface: Hsla,
}

impl AvatarCluster {
    pub const SIZE: Pixels = px(30.);

    /// `seeds` are the first three faces or fewer of `count`, `surface` is the colour
    /// behind them.
    pub fn new(seeds: &[u64], count: usize, surface: Hsla) -> Self {
        Self {
            seeds: seeds.to_vec(),
            count,
            surface,
        }
    }
}

impl RenderOnce for AvatarCluster {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Left, top and width of each face.
        let places: &[(f32, f32, f32)] = match self.count {
            0 | 1 => &[(2., 2., 26.)],
            2 => &[(0., 0., 20.), (11., 11., 19.)],
            _ => &[(6.5, 0., 17.), (0., 13., 17.), (13., 13., 17.)],
        };
        let surface = self.surface;
        let edge = if self.count > 1 { 1.5 } else { 0. };
        let place = |(left, top, width): (f32, f32, f32)| {
            div()
                .absolute()
                .left(px(left - edge))
                .top(px(top - edge))
                .size(px(width + 2. * edge))
                .rounded_full()
                .border(px(edge))
                .border_color(surface)
        };
        let faces = if self.count > 3 { 2 } else { 3 };
        div()
            .relative()
            .flex_none()
            .size(Self::SIZE)
            .children(self.seeds.iter().take(faces).zip(places).map(|(seed, at)| {
                place(*at).child(picture(Picture::Agent(*seed), px(at.2), window, cx))
            }))
            .when(self.count > 3, |this| {
                this.child(
                    place(places[2])
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(surface.blend(cx.theme().foreground.opacity(0.12)))
                        .text_size(px(9.))
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("+{}", (self.count - 2).min(99))),
                )
            })
    }
}

/// One of the animals: Ferris for macOS machines, the penguin for Linux ones, the
/// hermit crab for hush itself.
#[derive(IntoElement)]
pub struct Mascot {
    who: MascotKind,
    mood: Mood,
    size: Pixels,
}

impl Mascot {
    pub fn new(who: MascotKind, mood: Mood) -> Self {
        Self {
            who,
            mood,
            size: px(40.),
        }
    }
    /// A machine's animal, asleep while the machine is out of reach.
    pub fn of_machine(machine: &Of<Machine>) -> Self {
        let os = machine.info.as_ref().map(|info| info.os);
        let who = match os {
            Some(Os::MacOs) => MascotKind::Ferris,
            Some(Os::Linux) => MascotKind::Penguin,
            None => MascotKind::HermitCrab,
        };
        let awake = machine.online && machine.status == MachineStatus::Online;
        Self::new(who, if awake { Mood::Idle } else { Mood::Asleep })
    }
    /// 40 px unless told otherwise.
    pub fn size(mut self, size: impl Into<Pixels>) -> Self {
        self.size = size.into();
        self
    }
}

impl RenderOnce for Mascot {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        picture(Picture::Mascot(self.who, self.mood), self.size, window, cx)
    }
}

#[cfg(all(test, feature = "shots"))]
mod tests {
    use super::{Drawing, Picture, RECENT, face, picture, remember, trim_drawings};
    use gpui_kit::{
        Context, IntoElement, ParentElement as _, Render, TestAppContext, Window, div, px,
    };
    use std::sync::Arc;

    struct Gallery(u64);

    impl Render for Gallery {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let _ = face(0, px(28.), window, cx);
            for seed in self.0 + 1..self.0 + RECENT as u64 - 1 {
                let _ = face(seed, px(20.), window, cx);
            }
            div().child(picture(Picture::Agent(self.0), px(20.), window, cx))
        }
    }

    #[gpui_kit::test]
    fn old_faces_leave_the_app_and_atlas_without_replacing_hot_sizes(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| Gallery(0));
        cx.run_until_parked();
        let (old, hot) = cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            let mut image = |size| {
                cx.fetch_asset::<Drawing>(&(Picture::Agent(0), size))
                    .flatten()
                    .unwrap()
            };
            let old = image(20);
            assert!(window.has_image_atlas_entry(&old));
            (old, image(28))
        });
        view.update(cx, |view, cx| {
            view.0 = RECENT as u64;
            cx.notify();
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert!(!cx.has_asset::<Drawing>(&(Picture::Agent(0), 20)));
            assert!(!window.has_image_atlas_entry(&old));
            let kept = cx
                .fetch_asset::<Drawing>(&(Picture::Agent(0), 28))
                .flatten()
                .unwrap();
            assert!(Arc::ptr_eq(&hot, &kept));
            let new = cx
                .fetch_asset::<Drawing>(&(Picture::Agent(RECENT as u64), 20))
                .flatten()
                .unwrap();
            assert!(window.has_image_atlas_entry(&new));
        });
    }

    #[gpui_kit::test]
    fn trimming_preserves_pending_drawings_until_they_finish(cx: &mut TestAppContext) {
        let key = (Picture::Agent(2), 20);
        cx.update(|cx| {
            remember(key, cx);
            assert!(cx.fetch_asset::<Drawing>(&key).is_none());
            trim_drawings(cx);
            trim_drawings(cx);
            assert!(cx.has_asset::<Drawing>(&key));
        });
        cx.run_until_parked();
        cx.update(|cx| {
            let image = cx.fetch_asset::<Drawing>(&key).flatten().unwrap();
            let weak = Arc::downgrade(&image);
            drop(image);
            trim_drawings(cx);
            assert!(!cx.has_asset::<Drawing>(&key));
            assert!(weak.upgrade().is_none());
        });
    }
}
