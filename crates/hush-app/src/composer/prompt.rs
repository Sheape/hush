//! The field a message is written in, with its pictures and its draft. The composer
//! and the page for a new thread share it.

use super::{
    drafts::{self, Draft, Quote, Returned},
    images::{self, Picture},
};
use crate::{
    theme::ActiveHush as _,
    ui::{ForFingers as _, is_touch},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{InputEvent, Textarea, TextareaState},
        v_flex,
    },
    prelude::*,
    *,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub(super) const TEXT: Rems = rems(15.5 / 14.);

pub enum PromptEvent {
    /// Enter was pressed.
    Submit,
    Edited,
}

pub struct Prompt {
    /// The draft it edits.
    key: String,
    input: Entity<TextareaState>,
    quotes: Vec<Quote>,
    images: Vec<Picture>,
    problem: Option<SharedString>,
    placeholder: SharedString,
    label: SharedString,
    lines: (usize, usize),
    compact: bool,
    /// Pictures being read. A message without them would be sent by mistake.
    reading: Vec<Task<()>>,
    unread: usize,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<PromptEvent> for Prompt {}

impl Prompt {
    pub fn new(key: String, rows: usize, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let draft = drafts::get(&key, cx);
        let end = draft.text.len();
        let input = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx)
                .auto_grow(rows, 8)
                // Shift+Enter still breaks the line. A phone has only the one key.
                .submit_on_enter(!is_touch(cx))
                .default_value(draft.text);
            input.set_selections(vec![(end..end, false)], cx);
            input
        });
        let _subscriptions = [
            cx.subscribe(&input, |this, _, event, cx| match event {
                InputEvent::PressEnter { shift: false, .. } if !is_touch(cx) => {
                    cx.emit(PromptEvent::Submit)
                }
                InputEvent::Change => {
                    this.problem = None;
                    this.edited(cx);
                }
                _ => {}
            }),
            cx.subscribe_in(
                &drafts::drafts(cx),
                window,
                |this, _, Returned(key), window, cx| {
                    if *key == this.key {
                        this.load(window, cx);
                    }
                },
            ),
        ];
        Self {
            key,
            input,
            quotes: draft.quotes,
            images: draft.images,
            problem: draft.problem,
            placeholder: SharedString::default(),
            label: SharedString::default(),
            lines: (rows, 8),
            compact: false,
            reading: Vec::new(),
            unread: 0,
            _subscriptions,
        }
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft = drafts::get(&self.key, cx);
        self.quotes = draft.quotes;
        self.images = draft.images;
        self.problem = draft.problem;
        let end = draft.text.len();
        self.input.update(cx, |input, cx| {
            input.set_value(draft.text, window, cx);
            input.set_selections(vec![(end..end, false)], cx);
        });
        cx.emit(PromptEvent::Edited);
        cx.notify();
    }

    fn edited(&mut self, cx: &mut Context<Self>) {
        drafts::set(&self.key, self.draft(cx), cx);
        cx.emit(PromptEvent::Edited);
        cx.notify();
    }

    fn draft(&self, cx: &App) -> Draft {
        Draft {
            text: self.input.read(cx).value().to_string(),
            quotes: self.quotes.clone(),
            images: self.images.clone(),
            problem: None,
        }
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn has_images(&self) -> bool {
        !self.images.is_empty()
    }

    pub(crate) fn untouched(&self, cx: &App) -> bool {
        self.unread == 0
            && self.problem.is_none()
            && self.input.read(cx).value().is_empty()
            && !self.has_images()
            && !self.has_quotes()
    }

    pub fn has_words(&self, cx: &App) -> bool {
        !self.input.read(cx).value().trim().is_empty()
    }

    /// A quote alone asks for nothing.
    pub fn is_empty(&self, cx: &App) -> bool {
        !self.has_images() && !self.has_words(cx)
    }

    pub fn has_quotes(&self) -> bool {
        !self.quotes.is_empty()
    }

    pub fn quote(&mut self, quote: Quote, cx: &mut Context<Self>) {
        if !self.quotes.contains(&quote) {
            self.quotes.push(quote);
            self.edited(cx);
        }
    }

    /// The message as it stands. `None` while there is nothing to send, or not yet.
    pub fn message(&mut self, cx: &mut Context<Self>) -> Option<Draft> {
        if self.unread > 0 {
            self.complain(
                "The picture is still being read. Try again in a moment.",
                cx,
            );
            return None;
        }
        (!self.is_empty(cx)).then(|| self.draft(cx))
    }

    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.quotes.clear();
        self.images.clear();
        self.problem = None;
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.edited(cx);
    }

    /// Say why nothing was sent, below the text.
    pub fn complain(&mut self, why: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.problem = Some(why.into());
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.input.read(cx).focus_handle(cx).is_focused(window)
    }

    pub fn set_placeholder(
        &mut self,
        text: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = text.into();
        self.set_labeled_placeholder(text.clone(), text, window, cx);
    }

    pub(super) fn set_labeled_placeholder(
        &mut self,
        text: SharedString,
        label: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.label != label {
            self.label = label;
            cx.notify();
        }
        if self.placeholder != text {
            self.placeholder = text.clone();
            self.input
                .update(cx, |input, cx| input.set_placeholder(text, window, cx));
        }
    }

    pub(super) fn fit(&mut self, least: usize, most: usize, compact: bool, cx: &mut Context<Self>) {
        if self.compact != compact {
            self.compact = compact;
            cx.notify();
        }
        if self.lines != (least, most) {
            self.lines = (least, most);
            self.input
                .update(cx, |input, cx| input.set_auto_grow(least, most, cx));
        }
    }

    /// Read pictures in the background and attach them.
    fn add(
        &mut self,
        pictures: Vec<impl FnOnce() -> Result<Picture, String> + Send + 'static>,
        cx: &mut Context<Self>,
    ) {
        if self.unread == 0 {
            self.reading.clear();
        }
        self.unread += pictures.len();
        self.problem = None;
        for read in pictures {
            let read = cx.background_spawn(async move { read() });
            self.reading.push(cx.spawn(async move |this, cx| {
                let read = read.await;
                let _ = this.update(cx, |this, cx| {
                    this.unread -= 1;
                    let held: usize = this.images.iter().map(Picture::size).sum();
                    match read {
                        Ok(picture) if held + picture.size() > images::LIMIT => {
                            this.complain(images::too_large(), cx);
                        }
                        Ok(picture) => {
                            this.images.push(picture);
                            this.edited(cx);
                        }
                        Err(why) => this.complain(why, cx),
                    }
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    pub fn add_files(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        let read = |path: &PathBuf| {
            let path = path.clone();
            move || images::read(path)
        };
        self.add(paths.iter().map(read).collect(), cx);
    }

    /// Whether there was a picture to take. Text is left to the field.
    fn paste(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) -> bool {
        let mut found = false;
        for entry in item.entries() {
            match entry {
                ClipboardEntry::Image(image) => {
                    let image = image.clone();
                    self.add(vec![move || images::encode(image)], cx);
                    found = true;
                }
                ClipboardEntry::ExternalPaths(paths)
                    if paths.paths().iter().all(|p| is_picture(p)) =>
                {
                    self.add_files(paths.paths(), cx);
                    found = true;
                }
                _ => {}
            }
        }
        found
    }

    fn quotes(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (accent, quiet) = (cx.theme().primary, cx.theme().muted_foreground);
        let wash = cx.hush().wash;
        let quotes = self.quotes.iter().enumerate().map(|(ix, quote)| {
            h_flex()
                .id(("quote", ix))
                .test_support()
                .items_start()
                .gap_2()
                .py(px(6.))
                .pl_3()
                .pr(px(6.))
                .rounded(px(12.))
                .bg(wash)
                .child(match self.compact {
                    true => div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(quiet)
                        .child(quote.text.clone())
                        .into_any_element(),
                    false => v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .text_color(accent)
                                .truncate()
                                .child(quote.source.clone()),
                        )
                        .child(
                            div()
                                .text_color(quiet)
                                .line_clamp(2)
                                .child(quote.text.clone()),
                        )
                        .into_any_element(),
                })
                .child(
                    Button::new(("remove-quote", ix))
                        .xsmall()
                        .for_fingers(cx)
                        .ghost()
                        .icon(IconName::Close)
                        .accessibility_label(format!("Remove the quote from {}", quote.source))
                        .tooltip("Remove the quote")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if ix < this.quotes.len() {
                                this.quotes.remove(ix);
                            }
                            this.edited(cx);
                        })),
                )
        });
        v_flex()
            .id("quotes")
            .max_h(px(if self.compact { 64. } else { 150. }))
            .overflow_y_scroll()
            .gap_1()
            .px_2()
            .pt_2()
            .when(self.compact, |this| this.pt(px(4.)))
            .children(quotes)
    }

    fn thumbnails(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, line) = (cx.theme().muted, cx.hush().hairline);
        let solid = cx.theme().background;
        h_flex()
            .flex_wrap()
            .gap_2()
            .px_3()
            .pt_3()
            .children(self.images.iter().enumerate().map(|(ix, picture)| {
                div()
                    .id(("picture", ix))
                    .test_support()
                    .relative()
                    .size(px(56.))
                    .child(
                        img(Arc::clone(&picture.image))
                            .size_full()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(line)
                            .bg(muted)
                            .object_fit(ObjectFit::Cover),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(2.))
                            .right(px(2.))
                            .rounded(px(4.))
                            .bg(solid)
                            .child(
                                Button::new(("remove-picture", ix))
                                    .xsmall()
                                    .for_fingers(cx)
                                    .ghost()
                                    .icon(IconName::Close)
                                    .tooltip("Remove the picture")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if ix < this.images.len() {
                                            this.images.remove(ix);
                                        }
                                        this.edited(cx);
                                    })),
                            ),
                    )
            }))
            .children((0..self.unread).map(|_| {
                div()
                    .size(px(56.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(line)
                    .bg(muted)
            }))
    }
}

fn is_picture(path: &Path) -> bool {
    let extension = path.extension().map(|e| e.to_string_lossy().to_lowercase());
    extension.is_some_and(|e| ["png", "jpg", "jpeg", "gif", "webp"].contains(&e.as_str()))
}

/// Lets files be dropped anywhere on `element`, which holds this prompt.
pub fn takes_files(element: Stateful<Div>, prompt: &Entity<Prompt>, cx: &App) -> Stateful<Div> {
    let (prompt, accent) = (prompt.downgrade(), cx.theme().primary);
    element
        .drag_over::<ExternalPaths>(move |style, _, _, _| style.border_color(accent))
        .on_drop(move |paths: &ExternalPaths, window, cx| {
            let _ = prompt.update(cx, |prompt, cx| {
                prompt.add_files(paths.paths(), cx);
                prompt.focus(window, cx);
            });
        })
}

impl Render for Prompt {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        v_flex()
            .w_full()
            .when(self.has_quotes(), |this| this.child(self.quotes(cx)))
            .when(self.has_images() || self.unread > 0, |this| {
                this.child(self.thumbnails(cx))
            })
            .child(
                Textarea::new(&self.input)
                    .appearance(false)
                    .text_size(TEXT)
                    .aria_label(self.label.clone())
                    .on_paste(move |item, _, cx| {
                        this.update(cx, |this, cx| this.paste(item, cx))
                            .unwrap_or(false)
                    }),
            )
            .children(self.problem.clone().map(|why| {
                let color = cx.hush().failed;
                h_flex()
                    .id("prompt-problem")
                    .test_support()
                    .items_start()
                    .gap(px(6.))
                    .px_3()
                    .pb_1()
                    .text_xs()
                    .text_color(color)
                    .child(Icon::new(IconName::CircleAlert).xsmall().mt(px(2.)))
                    .child(div().flex_1().min_w_0().child(why))
            }))
    }
}
