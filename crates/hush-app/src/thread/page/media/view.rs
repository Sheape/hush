use super::{Again, Media, PartEvent, Shown, Stage, Target, Then, Way, files};
use crate::{
    theme::ActiveHush as _,
    ui::{ForFingers as _, Markdown, Meter, fmt, is_touch, open_link},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Escape, Input, MoveDown, MoveUp},
        text::TextView,
        v_flex,
    },
    prelude::*,
    *,
};
use hush_protocol::page::MediaKind;
use std::sync::Arc;

const TALLEST: f32 = 560.;
const PAGE_HEIGHT: Pixels = px(440.);
const SOUND_HEIGHT: Pixels = px(56.);
const NARROW: f32 = 260.;

impl Render for Media {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sit(window, cx);
        let is_picture = matches!(self.shown, Some(Shown::Picture(_)));
        let here = self.focus.is_focused(window);
        let ring = here.then(|| {
            div()
                .absolute()
                .inset(px(-3.))
                .rounded(px(16.))
                .border_2()
                .border_color(cx.theme().ring)
        });
        v_flex()
            .id("media")
            .test_support()
            .key_context("PageMedia")
            .track_focus(&self.focus)
            .tab_index(0)
            .role(Role::Figure)
            .aria_label(self.says())
            .on_key_down(cx.listener(Self::key))
            .group("media")
            .w_full()
            .child(
                div()
                    .relative()
                    .w_full()
                    .child(match is_picture {
                        true => self.picture(window, cx),
                        false => self.card(cx),
                    })
                    .children(ring),
            )
            .children(self.words_below(cx))
    }
}

impl Media {
    fn says(&self) -> SharedString {
        let (_, what) = self.look();
        match self.words().trim() {
            "" => format!("{what}: {}", self.name()).into(),
            words => format!("{what}: {words}").into(),
        }
    }

    fn look(&self) -> (IconName, &'static str) {
        match (&self.stage, self.kind()) {
            (Stage::Elsewhere, _) => (IconName::Globe, "Picture on the web"),
            (Stage::Missing(_), _) => (IconName::FileX, "Missing file"),
            (_, Some(MediaKind::Image)) => (IconName::Image, "Picture"),
            (_, Some(MediaKind::Video)) => (IconName::Film, "Video"),
            (_, Some(MediaKind::Audio)) => (IconName::Music, "Sound"),
            (_, Some(MediaKind::Html)) => (IconName::AppWindow, "Web page"),
            _ => (IconName::File, "File"),
        }
    }

    fn tool(&self, id: &'static str, icon: IconName, label: &'static str, cx: &App) -> Button {
        Button::new(id)
            .ghost()
            .small()
            .size(px(28.))
            .rounded_full()
            .for_fingers(cx)
            .icon(Icon::new(icon).size(px(15.)))
            .accessibility_label(label)
            .tooltip(label)
    }

    fn tools(&self, cx: &mut Context<Self>) -> Vec<Button> {
        let mut tools = Vec::new();
        if let Some(file) = self.file() {
            if self.can_open(cx) && self.kind() != Some(MediaKind::File) {
                let label = match files::runs(&file.name) {
                    true => "Open in your browser, which runs its scripts",
                    false => "Open in another app",
                };
                let open = self.tool("open", IconName::ExternalLink, label, cx);
                tools.push(open.on_click(cx.listener(|this, _, window, cx| this.open(window, cx))));
            }
            let save = self.tool("save-file", IconName::Download, "Save a copy", cx);
            tools.push(save.on_click(cx.listener(|this, _, window, cx| this.save(window, cx))));
        }
        if self.reading {
            return tools;
        }
        if !matches!(self.stage, Stage::Missing(_)) {
            let caption = self.tool("caption", IconName::Captions, "Write a caption", cx);
            tools.push(
                caption.on_click(cx.listener(|this, _, window, cx| this.write_caption(window, cx))),
            );
        }
        let replace = self.tool(
            "replace",
            IconName::Replace,
            "Replace with another file",
            cx,
        );
        tools.push(replace.on_click(cx.listener(|this, _, window, cx| this.replace(window, cx))));
        let remove = self.tool("remove", IconName::Trash, "Remove from the page", cx);
        tools.push(remove.on_click(cx.listener(|_, _, _, cx| cx.emit(PartEvent::Remove))));
        tools
    }

    fn picture(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(Shown::Picture(picture)) = &self.shown else {
            return div().into_any_element();
        };
        let shape = picture.size;
        let width = shape
            .width
            .min(TALLEST * shape.width / shape.height)
            .max(1.);
        let tools = self.tools(cx);
        let always = is_touch(cx) || self.focus.contains_focused(window, cx) || self.work.is_some();
        let on_picture = width >= NARROW;
        let tools = h_flex()
            .map(|this| match on_picture {
                true => this.absolute().top_2().right_2(),
                false => this.mt_1().self_start(),
            })
            .p(px(2.))
            .rounded_full()
            .bg(cx.hush().card.opacity(0.94))
            .shadow_md()
            .block_mouse_except_scroll()
            .when(!always, |this| {
                this.invisible().group_hover("media", |this| this.visible())
            })
            .children(tools);
        let still = picture.still.then(|| {
            div()
                .absolute()
                .left_2()
                .bottom_2()
                .px_2()
                .py(px(2.))
                .rounded_full()
                .bg(cx.hush().card.opacity(0.94))
                .text_xs()
                .child("Open it to see it move")
        });
        let pressed = div()
            .id("picture")
            .test_support()
            .size_full()
            .cursor_pointer()
            .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                window.focus(&this.focus, cx);
                if event.click_count() == 2 {
                    this.press(window, cx);
                }
            }))
            .child(
                img(Arc::clone(&picture.image))
                    .size_full()
                    .rounded(px(12.))
                    .object_fit(ObjectFit::Contain),
            );
        let frame = div()
            .relative()
            .w_full()
            .max_w(px(width))
            .aspect_ratio(shape.width / shape.height)
            .child(pressed)
            .children(still);
        v_flex()
            .w_full()
            .map(|this| match on_picture {
                true => this.child(frame.child(tools)),
                false => this.child(frame).child(tools),
            })
            .children(self.underway(cx).map(|row| div().pt_2().child(row)))
            .into_any_element()
    }

    fn card(&self, cx: &mut Context<Self>) -> AnyElement {
        let (icon, what) = self.look();
        let quiet = cx.theme().muted_foreground;
        let missing = matches!(self.stage, Stage::Missing(_));
        let about: SharedString = match &self.stage {
            Stage::New | Stage::Asking(_) => "Looking it up".into(),
            Stage::Known(file) => format!("{what} · {}", fmt::bytes(file.len)).into(),
            Stage::Missing(why) => why.clone(),
            Stage::Elsewhere => match self.line.as_ref().map(|line| &line.target) {
                Some(Target::Elsewhere(address)) => address.clone().into(),
                _ => "Not a file".into(),
            },
        };
        let name = match self.stage {
            Stage::Elsewhere => what.into(),
            _ => self.name(),
        };
        let tile = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(38.))
            .rounded(px(10.))
            .bg(cx.hush().wash_strong)
            .child(Icon::new(icon).size(px(18.)).text_color(quiet));
        let head = h_flex()
            .w_full()
            .flex_wrap()
            .gap_x_3()
            .gap_y_2()
            .child(tile)
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(130.))
                    .child(div().font_medium().truncate().child(name))
                    .child(
                        div()
                            .id("about")
                            .test_support()
                            .text_xs()
                            .aria_label(about.clone())
                            .text_color(if missing { cx.hush().failed } else { quiet })
                            .when(!missing, |this| this.truncate())
                            .child(about),
                    ),
            )
            .children(self.main_button(cx))
            .child(h_flex().flex_none().children(self.tools(cx)));
        v_flex()
            .w_full()
            .gap_3()
            .p_3()
            .rounded(px(14.))
            .bg(cx.hush().wash)
            .text_sm()
            .child(head)
            .children(self.underway(cx))
            .children(self.opened(cx))
            .into_any_element()
    }

    fn main_button(&self, cx: &mut Context<Self>) -> Option<Button> {
        let label = match (&self.stage, &self.shown) {
            _ if self.work.is_some() || self.problem.is_some() => return None,
            (Stage::Elsewhere, _) => "Open in browser",
            (Stage::Missing(_), _) => "Try again",
            (Stage::New | Stage::Asking(_), _) => return None,
            (_, Some(Shown::Player(_) | Shown::Page { .. })) => "Close",
            (Stage::Known(_), _) => match self.kind()? {
                MediaKind::Image | MediaKind::Html => "Show",
                MediaKind::Video | MediaKind::Audio => "Play",
                MediaKind::File if self.can_open(cx) => "Open",
                MediaKind::File => return None,
            },
        };
        let button = Button::new("main").small().for_fingers(cx).label(label);
        Some(button.on_click(
            cx.listener(|this, _, window, cx| match (&this.stage, &this.shown) {
                (Stage::Missing(_), _) => this.ask(window, cx),
                (_, Some(_)) => this.close(window, cx),
                _ => this.press(window, cx),
            }),
        ))
    }

    fn underway(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let quiet = cx.theme().muted_foreground;
        let row = h_flex().w_full().flex_wrap().gap_x_3().gap_y_1().text_sm();
        if let Some(work) = &self.work {
            let action = if work.uploading { "Sending" } else { "Loading" };
            let says = match work.total {
                0 => action.to_string(),
                total => format!(
                    "{} {} of {}",
                    action,
                    fmt::bytes(work.done),
                    fmt::bytes(total)
                ),
            };
            let share = work.done as f32 / work.total.max(1) as f32 * 100.;
            return Some(
                row.id("work")
                    .test_support()
                    .role(Role::Status)
                    .aria_label(says.clone())
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(80.))
                            .child(Meter::new("done", action, share).height(px(4.))),
                    )
                    .child(div().text_color(quiet).child(says))
                    .child(
                        Button::new("cancel")
                            .xsmall()
                            .ghost()
                            .for_fingers(cx)
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx))),
                    )
                    .into_any_element(),
            );
        }
        let problem = self.problem.as_ref()?;
        let again = match &problem.again {
            Again::Get(Then::Open) => "Open in another app",
            _ => "Try again",
        };
        Some(
            row.id("problem")
                .test_support()
                .role(Role::Alert)
                .aria_label(problem.says.clone())
                .child(
                    div()
                        .flex_1()
                        .min_w(px(160.))
                        .text_color(cx.hush().failed)
                        .child(problem.says.clone()),
                )
                .child(
                    Button::new("again")
                        .xsmall()
                        .for_fingers(cx)
                        .label(again)
                        .on_click(cx.listener(|this, _, window, cx| this.again(window, cx))),
                )
                .into_any_element(),
        )
    }

    fn opened(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let frame = div().w_full().rounded(px(10.)).overflow_hidden();
        match self.shown.as_ref()? {
            Shown::Picture(_) => None,
            Shown::Player(player) => {
                let shape = self.shape.unwrap_or(size(16., 9.));
                let frame = frame.id("player").test_support();
                Some(match self.kind() {
                    Some(MediaKind::Audio) => frame.h(SOUND_HEIGHT),
                    _ => frame
                        .max_w(px(TALLEST * shape.width / shape.height))
                        .aspect_ratio(shape.width / shape.height),
                })
                .map(|frame| frame.child(player.view()).into_any_element())
            }
            Shown::Page { view, html, source } => {
                let turn = Button::new("source")
                    .xsmall()
                    .ghost()
                    .for_fingers(cx)
                    .icon(IconName::Code)
                    .label(if *source {
                        "Show the page"
                    } else {
                        "Show its source"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(Shown::Page { source, .. }) = &mut this.shown {
                            *source = !*source;
                            cx.notify();
                        }
                    }));
                let page = match view {
                    _ if *source => scrolled(
                        "page-source",
                        Markdown::new("source-text", html.source.clone()),
                    ),
                    Some(view) => frame
                        .id("page")
                        .test_support()
                        .h(PAGE_HEIGHT)
                        .child(view.clone())
                        .into_any_element(),
                    None => scrolled("page-words", only_words(&html.body)),
                };
                Some(
                    v_flex()
                        .w_full()
                        .gap_2()
                        .child(page)
                        .child(
                            h_flex()
                                .w_full()
                                .flex_wrap()
                                .justify_between()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(
                                    div()
                                        .id("page-notice")
                                        .test_support()
                                        .min_w_0()
                                        .max_w_full()
                                        .whitespace_normal()
                                        .child("Its scripts do not run here, and nothing is loaded from the web."),
                                )
                                .child(turn),
                        )
                        .into_any_element(),
                )
            }
        }
    }

    fn words_below(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let quiet = cx.theme().muted_foreground;
        if self.reading {
            let words = self.words().trim();
            let words = (!words.is_empty()).then(|| words.to_string())?;
            return Some(
                div()
                    .px_1()
                    .pt_1p5()
                    .text_sm()
                    .text_color(quiet)
                    .child(words)
                    .into_any_element(),
            );
        }
        if !self.captioning && self.words().is_empty() {
            return None;
        }
        Some(
            div()
                .id("words")
                .pt_1()
                .text_color(quiet)
                .capture_action(cx.listener(|this, _: &MoveUp, window, cx| {
                    window.focus(&this.focus, cx);
                    cx.stop_propagation();
                }))
                .capture_action(cx.listener(|_, _: &MoveDown, _, cx| {
                    cx.emit(PartEvent::Leave(Way::Down));
                    cx.stop_propagation();
                }))
                .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                    window.focus(&this.focus, cx);
                    cx.stop_propagation();
                }))
                .child(
                    Input::new(&self.caption)
                        .small()
                        .appearance(false)
                        .aria_label("Caption"),
                )
                .into_any_element(),
        )
    }
}

fn scrolled(id: &'static str, what: impl IntoElement) -> AnyElement {
    div()
        .id(id)
        .test_support()
        .w_full()
        .max_h(PAGE_HEIGHT)
        .overflow_y_scroll()
        .child(what)
        .into_any_element()
}

fn only_words(html: &SharedString) -> impl IntoElement {
    TextView::html("page-text", html.clone())
        .selectable(true)
        .image_source(|_| ImageSource::Custom(Arc::new(|_, _| None)))
        .on_link_click(|url, _, _, cx| open_link(url, cx))
}
