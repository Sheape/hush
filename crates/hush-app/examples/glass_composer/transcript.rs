use super::{native::Composer, palette::*};
use gpui_kit::{prelude::*, *};
use hush_app::ui::{AgentAvatar, AvatarSize};
use tokio::sync::mpsc;

const DEMO: &[(bool, &str)] = &[
    (
        true,
        "Can we send builds to the NUC without making the editor wait?",
    ),
    (
        false,
        "Yes. The Mac can keep the editor and the language server local. I’d move the build only when the NUC has enough free cores.",
    ),
    (true, "What if the connection drops halfway through?"),
    (
        false,
        "Retry locally if the worker goes offline. Keep compiler failures separate so we don’t run the same broken build twice.",
    ),
    (true, "Compare the two machines using the sample data."),
    (
        false,
        "The NUC has more headroom right now. The colored bars show the idle cores in this example.",
    ),
    (true, "How much work should I send there?"),
    (
        false,
        "Start with one build. Leave room for the next check and keep interactive work on the Mac.",
    ),
    (true, "And for an experiment without a project?"),
    (
        false,
        "Use a temporary folder per conversation. You can keep its files as a project later or archive them together.",
    ),
    (true, "What happens while I’m away?"),
    (
        false,
        "I’ll put changes and blocked checks in your Inbox. Quiet checks stay in the watch history.",
    ),
];

pub struct Thread {
    composer: Composer,
    scroll: ScrollHandle,
    clear: bool,
    messages: Vec<String>,
}
impl Thread {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let composer = Composer::mount(window, tx);
        // No GPUI updates from inside AppKit's event dispatch.
        cx.spawn(async move |this, cx| {
            while let Some(message) = rx.recv().await {
                if this
                    .update(cx, |thread, cx| {
                        thread.messages.push(message);
                        thread.scroll.scroll_to_bottom();
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            composer,
            scroll: ScrollHandle::new(),
            clear: false,
            messages: vec![],
        }
    }
}

fn meters() -> impl IntoElement {
    let mut panel = div()
        .flex()
        .flex_col()
        .gap_3()
        .mt_2()
        .p_4()
        .bg(rgb(INSET))
        .rounded_xl();
    for (name, total, idle, tone) in [("MacBook Pro", 10, 4, BLUE), ("NUC 14 Pro", 18, 14, MINT)] {
        panel = panel.child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .text_size(px(13.))
                .child(div().w(px(102.)).child(name))
                .child(div().flex().flex_1().gap_1().children((0..total).map(|i| {
                    div().flex_1().h(px(18.)).rounded_sm().bg(rgb(if i < idle {
                        tone
                    } else {
                        RULE
                    }))
                })))
                .child(
                    div()
                        .w(px(74.))
                        .text_right()
                        .text_color(rgb(DIM))
                        .child(format!("{idle} idle")),
                ),
        );
    }
    panel
}

fn message(you: bool, text: String, chart: bool) -> impl IntoElement {
    div()
        .flex()
        .items_start()
        .gap_3()
        .flex_shrink_0()
        .w_full()
        .child(AgentAvatar::from_seed(if you { 42 } else { 16 }).size(AvatarSize::Large))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(if you { AMBER } else { MINT }))
                        .child(if you { "You" } else { "Mira" })
                        .when(!you, |row| {
                            row.child(
                                div()
                                    .text_color(rgb(DIM))
                                    .font_weight(FontWeight::NORMAL)
                                    .text_size(px(12.))
                                    .child("Codex   ·   GPT-6.3 Astra   ·   High"),
                            )
                        }),
                )
                .child(div().text_size(px(16.)).line_height(px(24.)).child(text))
                .when(chart, |col| col.child(meters())),
        )
}

impl Render for Thread {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.composer.layout();
        let mut feed = div()
            .id("messages")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .flex()
            .flex_col()
            .items_center()
            .gap(px(27.))
            .px(px(30.))
            .pt(px(28.));
        for (i, (you, text)) in DEMO.iter().enumerate() {
            feed = feed.child(
                div()
                    .w_full()
                    .max_w(px(680.))
                    .flex_shrink_0()
                    .child(message(*you, text.to_string(), i == 5)),
            );
        }
        for text in &self.messages {
            feed = feed.child(
                div()
                    .w_full()
                    .max_w(px(680.))
                    .flex_shrink_0()
                    .child(message(true, text.clone(), false)),
            );
        }
        feed = feed.child(div().h(px(146.)).flex_shrink_0());
        let mut tabs = div().bg(rgb(INSET)).rounded_full().flex().p_1();
        for clear in [false, true] {
            tabs = tabs.child(
                div()
                    .id(if clear { "clear" } else { "regular" })
                    .cursor_pointer()
                    .rounded_full()
                    .px_3()
                    .py_1()
                    .text_size(px(13.))
                    .when(clear == self.clear, |d| {
                        d.bg(rgb(RULE)).text_color(rgb(TEXT))
                    })
                    .child(if clear { "Clear" } else { "Regular" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.clear = clear;
                        this.composer.set_clear(clear);
                        cx.notify();
                    })),
            );
        }
        let header = div()
            .h(px(64.))
            .flex_shrink_0()
            .px_5()
            .flex()
            .items_center()
            .gap_3()
            .border_b_1()
            .border_color(rgb(RULE))
            .text_color(rgb(DIM))
            .child(
                div()
                    .text_color(rgb(TEXT))
                    .text_size(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Assistant"),
            )
            .child(div().text_size(px(12.)).child("Local demo"))
            .child(div().flex_1())
            .child(
                div()
                    .id("jump")
                    .cursor_pointer()
                    .text_size(px(13.))
                    .text_color(rgb(MINT))
                    .child(format!("Latest  ↓  ·  {} sent", self.messages.len()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.scroll.scroll_to_bottom();
                        cx.notify()
                    })),
            )
            .child(tabs);
        div()
            .size_full()
            .bg(rgb(BASE))
            .text_color(rgb(TEXT))
            .font_family("IBM Plex Sans")
            .flex()
            .flex_col()
            .child(header)
            .child(feed)
            // Dim the underlying text near the scroll edge. Clear glass lets
            // the glyphs through even when the editor has its own text.
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .w_full()
                    .h(px(162.))
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(rgba(BASE << 8), 0.),
                        linear_color_stop(
                            rgba((BASE << 8) | if self.clear { 0xe0 } else { 0x60 }),
                            if self.clear { 0.32 } else { 0.55 },
                        ),
                    )),
            )
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .w_full()
                    .h(px(49.))
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(rgba(BASE << 8), 0.),
                        linear_color_stop(rgb(BASE), 0.61),
                    )),
            )
    }
}
