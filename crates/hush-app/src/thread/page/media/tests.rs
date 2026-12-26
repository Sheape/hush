use super::{Added, Adding, Media, choose, from_clipboard, from_files, line::Line, picture};
use crate::{
    demo,
    fleet::{Changed, FleetExt as _},
    nav::Route,
    prefs::Prefs,
    thread::page::embedded_block::{Part as _, PartEvent},
};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, ClipboardEntry, ClipboardItem, Context, ElementId,
    Entity, Image, ImageFormat, IntoElement, ParentElement as _, Render, Styled as _, Subscription,
    TestAppContext, Window, div, px, test::TestWindowExt as _,
};
use hush_core::ids::{AttachmentId, ThreadId};
use hush_protocol::{
    Request,
    page::{attachment_ids, markdown},
};
use proptest::prelude::*;
use std::{fs, path::PathBuf, time::Duration};

fn png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut rows = Vec::new();
    for _ in 0..height {
        rows.push(0);
        rows.extend(rgba.repeat(width as usize));
    }
    let mut packed = vec![0x78, 0x01];
    let mut blocks = rows.chunks(0xffff).peekable();
    while let Some(block) = blocks.next() {
        let len = block.len() as u16;
        packed.push(u8::from(blocks.peek().is_none()));
        packed.extend(len.to_le_bytes());
        packed.extend((!len).to_le_bytes());
        packed.extend(block);
    }
    let (a, b) = rows.iter().fold((1u32, 0u32), |(a, b), byte| {
        let a = (a + u32::from(*byte)) % 65521;
        (a, (b + a) % 65521)
    });
    packed.extend((b << 16 | a).to_be_bytes());
    let sides = [width.to_be_bytes(), height.to_be_bytes()].concat();
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    for (name, body) in [
        (b"IHDR", [sides.as_slice(), &[8, 6, 0, 0, 0]].concat()),
        (b"IDAT", packed),
        (b"IEND", Vec::new()),
    ] {
        let body = [name.as_slice(), &body].concat();
        let crc = body.iter().fold(!0u32, |crc, byte| {
            (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
                crc >> 1 ^ (0xedb8_8320 & (crc & 1).wrapping_neg())
            })
        });
        out.extend((body.len() as u32 - 4).to_be_bytes());
        out.extend(body);
        out.extend((!crc).to_be_bytes());
    }
    out
}

fn gif(width: u16, height: u16, frames: usize) -> Vec<u8> {
    let mut out = b"GIF89a".to_vec();
    out.extend(width.to_le_bytes());
    out.extend(height.to_le_bytes());
    out.extend([0x80, 0, 0, 255, 0, 0, 0, 0, 255]);
    for _ in 0..frames {
        out.extend([0x21, 0xf9, 4, 0, 10, 0, 0, 0]);
        out.extend([0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 1, 0]);
    }
    out.push(0x3b);
    out
}

fn svg(cx: &mut TestAppContext) -> gpui_kit::SvgRenderer {
    cx.update(|cx| cx.svg_renderer())
}

#[gpui_kit::test]
fn a_picture_is_kept_no_larger_than_it_is_drawn(cx: &mut TestAppContext) {
    let svg = svg(cx);
    let small = picture::decode(png(300, 200, [10, 200, 30, 255]), svg.clone()).unwrap();
    assert_eq!((small.size.width, small.size.height), (300., 200.));
    assert_eq!(small.bytes(), 300 * 200 * 4);

    let large = picture::decode(png(3001, 1000, [10, 200, 30, 128]), svg).unwrap();
    assert_eq!((large.size.width, large.size.height), (3001., 1000.));
    let kept = large.image.size(0);
    assert_eq!((kept.width.0, kept.height.0), (1504, 501));
    let pixels = large.image.as_bytes(0).unwrap();
    assert!(pixels.chunks(4).all(|pixel| pixel == [30, 200, 10, 128]));
}

#[gpui_kit::test]
fn long_stripes_fit_the_texture_in_both_directions(cx: &mut TestAppContext) {
    let svg = svg(cx);
    for (width, height, expected) in [(1, 50_000, (1, 2256)), (100_000, 1, (1504, 1))] {
        let stripe = picture::decode(png(width, height, [10, 20, 30, 128]), svg.clone()).unwrap();
        assert_eq!(
            (stripe.size.width, stripe.size.height),
            (width as f32, height as f32)
        );
        let kept = stripe.image.size(0);
        assert_eq!((kept.width.0, kept.height.0), expected);
        assert_eq!(stripe.bytes(), (expected.0 * expected.1 * 4) as usize);
        let (pixels, tail) = stripe.image.as_bytes(0).unwrap().as_chunks::<4>();
        assert!(tail.is_empty());
        assert!(pixels.iter().all(|pixel| *pixel == [30, 20, 10, 128]));
    }
}

#[gpui_kit::test]
async fn an_oversized_file_is_refused_before_decoding(cx: &mut TestAppContext) {
    let file = tempfile::NamedTempFile::new().unwrap();
    file.as_file().set_len((64 << 20) + 1).unwrap();
    let why = picture::read(file.path().into(), svg(cx))
        .await
        .err()
        .unwrap();
    assert!(why.contains("too large"), "{why}");
}

#[gpui_kit::test]
fn what_would_fill_the_memory_is_refused_before_it_is_decoded(cx: &mut TestAppContext) {
    let svg = svg(cx);
    let mut bomb = png(1, 1, [0; 4]);
    bomb[16..24].copy_from_slice(&[0, 0, 0x9c, 0x40, 0, 0, 0x9c, 0x40]);
    let why = picture::decode(bomb, svg.clone())
        .err()
        .expect("40000 x 40000 is too large");
    assert!(why.contains("too large"), "{why}");
    let why = picture::decode(b"<svg/>".to_vec(), svg.clone())
        .err()
        .unwrap();
    assert!(why.contains("cannot be shown"), "{why}");

    let moving = picture::decode(gif(40, 30, 5), svg.clone()).unwrap();
    assert_eq!((moving.image.frame_count(), moving.still), (5, false));
    assert_eq!(moving.bytes(), 40 * 30 * 4 * 5);
    let tall = picture::decode(gif(1, 32_768, 2), svg.clone()).unwrap();
    assert_eq!((tall.image.frame_count(), tall.still), (1, true));
    assert_eq!(tall.bytes(), 2256 * 4);
    let still = picture::decode(gif(1000, 1000, 200), svg).unwrap();
    assert_eq!((still.image.frame_count(), still.still), (1, true));
}

#[test]
fn only_a_line_that_is_one_file_is_one() {
    let id = AttachmentId::new();
    for line in [
        format!("![a](hush-media:{id})"),
        format!("[notes.pdf](hush-media:{id})"),
        format!("  ![a [b] \\] c](<hush-media:{id}> \"title\")  "),
        "![](https://example.com/a_(1).png)".into(),
        "![x](hush-media:nonsense)".into(),
    ] {
        assert!(Line::read(&line).is_some(), "{line}");
        let read = Line::read(&line).unwrap();
        assert_eq!(Line::read(&read.write()), Some(read), "{line}");
    }
    for line in [
        format!("See ![a](hush-media:{id})"),
        format!("![a](hush-media:{id}) and more"),
        format!("![a](hush-media:{id}) ![b](hush-media:{id})"),
        format!("- ![a](hush-media:{id})"),
        "[a link](https://example.com)".into(),
        "![a]()".into(),
        "![a".into(),
        String::new(),
    ] {
        assert!(Line::read(&line).is_none(), "{line}");
    }
}

proptest! {
    #[test]
    fn any_caption_survives_the_markdown(
        words in prop_oneof!["[^\r\n]{0,40}", r"[a-z 🎬\\\[\]]{0,16}\]: [a-z]{0,16}"],
        picture: bool,
    ) {
        let id = AttachmentId::new();
        let written = Line::stored(&words, id, picture).write();
        prop_assert_eq!(markdown::take(&written).1, markdown::Kind::Media, "{}", written);
        prop_assert!(attachment_ids(&written).eq([id]), "{}", written);
        let read = Line::read(&written);
        prop_assert_eq!(read.map(|line| line.words), Some(words), "{}", written);
    }

    #[test]
    fn nothing_that_was_written_makes_it_fail(line in r"[!\[\]()<>\\ a:\x22é🦀]{0,24}", bytes: Vec<u8>) {
        Line::read(&line);
        for start in [&b"\x89PNG"[..], b"\xff\xd8\xff", b"GIF89a", b"RIFF1234WEBPVP8X"] {
            picture::measure(&[start, &bytes].concat());
        }
    }
}

struct Host {
    thread: ThreadId,
    media: Vec<Entity<Media>>,
    adding: Option<Entity<Adding>>,
    lines: Vec<String>,
    said: Vec<PartEvent>,
    shown: bool,
    _subscriptions: Vec<Subscription>,
}

impl Host {
    fn add(&mut self, adding: Entity<Adding>, window: &mut Window, cx: &mut Context<Self>) {
        self._subscriptions.push(
            cx.subscribe_in(&adding, window, |this, _, event, window, cx| {
                match event {
                    Added::Lines(lines) => {
                        for line in lines {
                            this.lines.push(line.clone());
                            this.put(line, window, cx);
                        }
                    }
                    Added::Gone => this.adding = None,
                }
                cx.notify();
            }),
        );
        self.adding = Some(adding);
        cx.notify();
    }

    fn put(&mut self, line: &str, window: &mut Window, cx: &mut Context<Self>) {
        let media = cx.new(|cx| Media::new(self.thread, line, window, cx));
        self._subscriptions
            .push(cx.subscribe(&media, |this, _, event: &PartEvent, _| {
                this.said.push(match event {
                    PartEvent::Edited => PartEvent::Edited,
                    PartEvent::Below => PartEvent::Below,
                    PartEvent::Remove => PartEvent::Remove,
                    _ => return,
                });
            }));
        self.media.push(media);
        cx.notify();
    }
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let media = if self.shown { &self.media[..] } else { &[] };
        div()
            .p(px(20.))
            .size_full()
            .children(self.adding.clone())
            .children(media.iter().cloned())
    }
}

struct Desk<'a> {
    window: AnyWindowHandle,
    host: Entity<Host>,
    thread: ThreadId,
    cx: &'a mut TestAppContext,
    dir: tempfile::TempDir,
}

async fn open(wide: f32, cx: &mut TestAppContext) -> Desk<'_> {
    let thread = cx.update(|cx| {
        crate::init(Prefs::default(), cx);
        demo::install(cx);
        cx.set_reduce_motion(true);
        match demo::route("solo", cx) {
            Some(Route::Thread(thread)) => thread,
            _ => panic!("a demo thread"),
        }
    });
    let opened = cx.update(|cx| {
        let bounds = gpui_kit::Bounds::new(Default::default(), gpui_kit::size(px(wide), px(800.)));
        let options = gpui_kit::WindowOptions {
            window_bounds: Some(gpui_kit::WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, move |_, cx| {
            cx.new(|_| Host {
                thread,
                media: Vec::new(),
                adding: None,
                lines: Vec::new(),
                said: Vec::new(),
                shown: true,
                _subscriptions: Vec::new(),
            })
        })
    });
    let (window, host) = opened.await.expect("the window opens");
    Desk {
        window,
        host,
        thread,
        cx,
        dir: tempfile::tempdir().unwrap(),
    }
}

impl Desk<'_> {
    fn act<R>(&mut self, act: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let result = self
            .cx
            .update_window(self.window, |_, window, cx| act(window, cx));
        for _ in 0..4 {
            self.cx.executor().advance_clock(Duration::from_millis(200));
            self.cx.run_until_parked();
            let _ = self
                .cx
                .update_window(self.window, |_, window, cx| window.render_frame(cx));
        }
        result.expect("the window is open")
    }
    fn click(&mut self, id: impl Into<ElementId>) {
        self.act(|window, cx| window.click(id, cx));
    }
    fn shows(&mut self, id: impl Into<ElementId>) -> bool {
        self.act(|window, _| window.try_find(id).is_some_and(|found| found.visible()))
    }
    fn label(&mut self, id: &'static str) -> String {
        self.act(|window, _| window.find(id).label().unwrap_or_default().to_string())
    }
    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.dir.path().join(name);
        fs::write(&path, bytes).unwrap();
        path
    }
    fn add_files(&mut self, paths: &[PathBuf]) {
        let (host, thread) = (self.host.clone(), self.thread);
        self.act(|window, cx| {
            let adding = from_files(paths, thread, cx);
            host.update(cx, |host, cx| host.add(adding, window, cx));
        });
    }
    fn put(&mut self, line: &str) {
        let host = self.host.clone();
        self.act(|window, cx| host.update(cx, |host, cx| host.put(line, window, cx)));
    }
    fn host<R>(&mut self, read: impl FnOnce(&mut Host) -> R) -> R {
        self.host.clone().update(self.cx, |host, _| read(host))
    }
    fn markdown(&mut self) -> String {
        let media = self.host(|host| host.media[0].clone());
        self.cx.update(|cx| media.read(cx).markdown(cx))
    }
}

#[gpui_kit::test]
async fn a_pasted_picture_is_shown_as_it_is_and_gets_a_caption(cx: &mut TestAppContext) {
    let mut desk = open(900., cx).await;
    let (host, thread) = (desk.host.clone(), desk.thread);
    desk.act(|window, cx| {
        let words = ClipboardItem::new_string("only words".into());
        assert!(from_clipboard(&words, thread, cx).is_none());
        let image = Image::from_bytes(ImageFormat::Png, png(400, 100, [200, 40, 40, 255]));
        let item = ClipboardItem {
            entries: vec![ClipboardEntry::Image(image)],
        };
        let adding = from_clipboard(&item, thread, cx).expect("a picture");
        host.update(cx, |host, cx| host.add(adding, window, cx));
    });
    assert!(desk.host(|host| host.adding.is_none()));
    let bounds = desk.act(|window, _| window.find("picture").bounds());
    assert_eq!(
        (bounds.size.width, bounds.size.height),
        (px(400.), px(100.))
    );
    let line = desk.markdown();
    assert!(
        line.starts_with("![Pasted picture.png](hush-media:"),
        "{line}"
    );

    desk.act(|window, cx| window.click("picture", cx));
    desk.click("caption");
    desk.act(|window, cx| window.input("A [red] bar", cx));
    let captioned = line.replace("Pasted picture.png", "A \\[red\\] bar");
    assert_eq!(desk.markdown(), captioned);
    desk.act(|window, cx| window.press("enter", cx));
    let said = desk.host(|host| std::mem::take(&mut host.said));
    assert!(matches!(said.last(), Some(PartEvent::Below)));
    assert!(matches!(said.first(), Some(PartEvent::Edited)));

    let media = desk.host(|host| host.media[0].clone());
    desk.act(|window, cx| media.update(cx, |media, cx| media.set_markdown(&line, window, cx)));
    assert_eq!(desk.markdown(), line);
    assert!(desk.host(|host| host.said.is_empty()));
    assert!(desk.shows("picture"), "it is not loaded again");
}

#[gpui_kit::test]
async fn a_picture_fits_a_narrow_page(cx: &mut TestAppContext) {
    let mut desk = open(340., cx).await;
    let wide = desk.file("wide.png", &png(1200, 600, [1, 2, 3, 255]));
    desk.add_files(&[wide]);
    let bounds = desk.act(|window, _| window.find("picture").bounds());
    assert_eq!(
        (bounds.size.width, bounds.size.height),
        (px(300.), px(150.))
    );
    let video = desk.file(
        "a video with a rather long name.mp4",
        b"\0\0\0\x1cftypmp42\0\0\0\x01",
    );
    desk.add_files(&[video]);
    let (main, remove) = desk.act(|window, _| {
        let last = |id: &'static str| window.find_all(id).last().unwrap().bounds();
        (last("main"), last("remove"))
    });
    assert!(
        main.right() <= px(320.) && remove.right() <= px(320.),
        "{main:?} {remove:?}"
    );
}

#[gpui_kit::test]
async fn files_that_cannot_be_added_say_why_and_hold_up_no_other(cx: &mut TestAppContext) {
    let mut desk = open(900., cx).await;
    let empty = desk.file("empty.txt", b"");
    let good = desk.file("good.txt", b"words");
    desk.add_files(&[empty.clone(), desk.dir.path().to_path_buf(), good]);
    let lines = desk.host(|host| host.lines.clone());
    assert_eq!(lines.len(), 1);
    assert!(lines[0].starts_with("[good.txt](hush-media:"), "{lines:?}");
    let why = desk.act(|window, _| {
        let label = |id| window.find(("adding", id)).label().unwrap().to_string();
        [label(0usize), label(1usize)]
    });
    assert!(
        why[0].contains("empty") && why[1].contains("folder"),
        "{why:?}"
    );
    fs::write(&empty, b"not empty any more").unwrap();
    desk.click(("again", 0usize));
    assert_eq!(desk.host(|host| host.lines.len()), 2);
    assert!(desk.host(|host| host.adding.is_some()));
    desk.click(("stop", 1usize));
    assert!(desk.host(|host| host.adding.is_none()));
}

#[gpui_kit::test]
async fn choosing_nothing_leaves_nothing(cx: &mut TestAppContext) {
    let mut desk = open(900., cx).await;
    let (host, thread) = (desk.host.clone(), desk.thread);
    desk.act(|window, cx| {
        let adding = choose(None, thread, window, cx);
        host.update(cx, |host, cx| host.add(adding, window, cx));
    });
    assert!(desk.host(|host| host.adding.is_some()));
    desk.cx.simulate_path_prompt_response(|_| None);
    desk.act(|_, _| {});
    assert!(desk.host(|host| host.adding.is_none() && host.lines.is_empty()));
}

#[gpui_kit::test]
async fn only_what_the_user_presses_is_fetched_and_opened(cx: &mut TestAppContext) {
    let mut desk = open(900., cx).await;
    let video = desk.file("clip.mp4", b"\0\0\0\x1cftypmp42\0\0\0\x01");
    desk.add_files(&[video]);
    let fetched = || {
        let heard = demo::heard();
        heard
            .iter()
            .any(|request| matches!(request, Request::ReadPageChunk { .. }))
    };
    assert!(desk.label("about").contains("Video"));
    assert!(!fetched() && desk.cx.opened_path().is_none());
    desk.click("main");
    let opened = desk.cx.opened_path().expect("it was opened");
    assert!(opened.ends_with("clip.mp4") && fetched());
    #[cfg(target_os = "macos")]
    {
        let mut mark = [0; 64];
        let len = rustix::fs::getxattr(&opened, "com.apple.quarantine", &mut mark).unwrap();
        assert!(String::from_utf8_lossy(&mark[..len]).contains("hush"));
    }
}

#[gpui_kit::test]
async fn a_video_does_not_start_where_nobody_sees_it(cx: &mut TestAppContext) {
    let mut desk = open(900., cx).await;
    let video = desk.file("clip.mp4", b"\0\0\0\x1cftypmp42\0\0\0\x01");
    desk.add_files(&[video]);
    let host = desk.host.clone();
    let turn = |shown| {
        let host = host.clone();
        move |window: &mut Window, cx: &mut App| {
            host.update(cx, |host, cx| {
                host.shown = shown;
                cx.notify();
            });
            window.render_frame(cx);
        }
    };
    desk.act(|window, cx| {
        window.click("main", cx);
        turn(false)(window, cx);
    });
    assert!(desk.cx.opened_path().is_none());
    desk.act(turn(true));
    desk.click("main");
    assert!(desk.cx.opened_path().is_some());
}

#[gpui_kit::test]
async fn a_program_can_be_saved_and_not_opened(cx: &mut TestAppContext) {
    let mut desk = open(900., cx).await;
    let script = desk.file("run me.command", b"#!/bin/sh\n");
    desk.add_files(&[script]);
    assert!(!desk.shows("main") && !desk.shows("open"));
    desk.click("save-file");
    let to = desk.dir.path().join("saved.command");
    let chosen = to.clone();
    desk.cx.simulate_new_path_selection(|_| Some(chosen));
    desk.act(|_, _| {});
    assert_eq!(fs::read(&to).unwrap(), b"#!/bin/sh\n");
    assert!(desk.cx.opened_path().is_none());
}

#[gpui_kit::test]
async fn a_web_page_is_read_without_its_scripts(cx: &mut TestAppContext) {
    let mut desk = open(900., cx).await;
    let html = b"<!doctype html><h1>Plan</h1><script>alert(1)</script><img src='https://example.com/a.png'>";
    let page = desk.file("plan.html", html);
    desk.add_files(&[page]);
    assert!(!desk.shows("page-words"));
    desk.click("main");
    assert!(desk.shows("page-words"));
    desk.click("source");
    assert!(desk.shows("page-source"));
    desk.click("main");
    assert!(!desk.shows("page-source"));
    let wrapped = super::files::harmless("<LINK rel=preconnect><p title=\"&amp;\">é\"</p><meta x>");
    assert!(
        wrapped.contains("<x-LINK rel=preconnect>") && wrapped.contains("é&quot;</p><x-meta x>")
    );
    assert_eq!(wrapped.matches("srcdoc=\"").count(), 1);
    assert_eq!(
        wrapped
            .split("srcdoc=\"")
            .nth(1)
            .unwrap()
            .matches('"')
            .count(),
        1
    );
}

#[gpui_kit::test]
async fn what_an_agent_points_to_elsewhere_is_never_loaded(cx: &mut TestAppContext) {
    let mut desk = open(900., cx).await;
    demo::heard();
    desk.put("![A chart](https://example.com/chart.png)");
    assert_eq!(desk.label("about"), "https://example.com/chart.png");
    assert!(demo::heard().is_empty());
    let gone = format!("![Old](hush-media:{})", AttachmentId::new());
    desk.host(|host| host.media.clear());
    desk.put(&gone);
    assert!(desk.label("about").contains("gone"));
    assert_eq!(desk.markdown(), gone);
}

#[gpui_kit::test]
async fn another_file_takes_its_place_and_keeps_the_caption(cx: &mut TestAppContext) {
    let mut desk = open(900., cx).await;
    let (old, new) = (
        desk.file("old.txt", b"old"),
        desk.file("new.png", &png(300, 50, [9; 4])),
    );
    desk.add_files(&[old]);
    for (caption, want) in [("", "![new.png]("), ("Kept", "![Kept](")] {
        let line = desk.host(|host| host.lines[0].clone());
        let media = desk.host(|host| host.media[0].clone());
        let line = match caption {
            "" => line,
            _ => line.replace("old.txt", caption),
        };
        desk.act(|window, cx| media.update(cx, |media, cx| media.set_markdown(&line, window, cx)));
        desk.click("replace");
        let new = new.clone();
        desk.cx.simulate_path_prompt_response(|_| Some(vec![new]));
        desk.act(|_, _| {});
        let markdown = desk.markdown();
        assert!(markdown.starts_with(want), "{markdown}");
        assert!(desk.shows("picture"));
    }
}

#[gpui_kit::test]
async fn a_late_replacement_cannot_overwrite_a_changed_target(cx: &mut TestAppContext) {
    let mut desk = open(900., cx).await;
    let old = desk.file("old.txt", b"old");
    let new = desk.file("new.txt", b"new");
    desk.add_files(&[old]);
    let media = desk.host(|host| host.media[0].clone());
    let line = "![Changed](https://example.com/other.png)";
    desk.click("replace");
    desk.act(|window, cx| {
        media.update(cx, |media, cx| {
            assert!(media.replacing());
            media.set_markdown(line, window, cx);
            assert!(!media.replacing());
        })
    });
    desk.cx.simulate_path_prompt_response(|_| Some(vec![new]));
    desk.act(|_, _| {});
    assert_eq!(desk.markdown(), line);
    assert!(desk.host(|host| host.said.is_empty()));
}

#[gpui_kit::test]
async fn changing_a_target_mid_upload_cancels_the_replacement(cx: &mut TestAppContext) {
    let mut desk = open(900., cx).await;
    let old = desk.file("old.txt", b"old");
    let new = desk.file("new.txt", &vec![1; hush_protocol::page::CHUNK_BYTES + 1]);
    desk.add_files(&[old]);
    let media = desk.host(|host| host.media[0].clone());
    let line = "![Changed](https://example.com/other.png)";
    let window = desk.window;
    demo::heard();
    let _change = desk.cx.update(|cx| {
        cx.subscribe(&cx.daemons(), move |_, _: &Changed, cx| {
            if demo::heard()
                .iter()
                .any(|r| matches!(r, Request::StartPageUpload { .. }))
            {
                window
                    .update(cx, |_, window, cx| {
                        media.update(cx, |media, cx| {
                            assert!(media.replacing());
                            media.set_markdown(line, window, cx);
                            assert!(!media.replacing());
                        })
                    })
                    .unwrap();
            }
        })
    });
    desk.click("replace");
    desk.cx.simulate_path_prompt_response(|_| Some(vec![new]));
    desk.act(|_, _| {});
    assert_eq!(desk.markdown(), line);
    assert!(desk.host(|host| host.said.is_empty()));
}

#[gpui_kit::test]
async fn pictures_out_of_view_give_up_their_memory(cx: &mut TestAppContext) {
    let mut desk = open(900., cx).await;
    let one = desk.file("one.png", &png(300, 60, [1, 1, 1, 255]));
    let two = desk.file("two.png", &png(300, 60, [2, 2, 2, 255]));
    desk.add_files(&[one, two]);
    let media = desk.host(|host| host.media.clone());
    let held = |desk: &mut Desk| {
        let media = media.clone();
        desk.cx.update(|cx| {
            media
                .iter()
                .filter(|media| media.read(cx).shown.is_some())
                .count()
        })
    };
    desk.act(|_, cx| picture::keep(&media[0], 150 << 20, cx));
    desk.act(|_, cx| picture::keep(&media[1], 150 << 20, cx));
    assert_eq!(held(&mut desk), 2, "both are on screen");
    let host = desk.host.clone();
    desk.act(|_, cx| {
        host.update(cx, |host, cx| {
            host.shown = false;
            cx.notify();
        })
    });
    desk.act(|_, cx| picture::keep(&media[1], 150 << 20, cx));
    assert_eq!(held(&mut desk), 1);
    desk.act(|_, cx| {
        host.update(cx, |host, cx| {
            host.shown = true;
            cx.notify();
        })
    });
    assert_eq!(held(&mut desk), 2, "it comes back when it is drawn again");
}

#[gpui_kit::test]
async fn it_can_be_left_and_removed_with_the_keyboard(cx: &mut TestAppContext) {
    let mut desk = open(900., cx).await;
    let file = desk.file("a.txt", b"a");
    desk.add_files(&[file]);
    let media = desk.host(|host| host.media[0].clone());
    desk.act(|window, cx| {
        media.update(cx, |media, cx| media.enter(super::Way::Down, window, cx));
    });
    desk.act(|window, cx| window.press("space", cx));
    assert!(
        desk.cx
            .opened_path()
            .is_some_and(|path| path.ends_with("a.txt"))
    );
    desk.act(|window, cx| window.press("enter", cx));
    desk.act(|window, cx| window.press("backspace", cx));
    let said = desk.host(|host| std::mem::take(&mut host.said));
    assert!(matches!(said[..], [PartEvent::Below, PartEvent::Remove]));
    desk.act(|_, cx| media.update(cx, |media, cx| media.set_reading(true, cx)));
    desk.act(|window, cx| window.press("backspace", cx));
    assert!(!desk.shows("remove") && !desk.shows("replace") && desk.shows("save-file"));
    assert!(desk.host(|host| host.said.is_empty()));
}

#[gpui_kit::test]
async fn stopping_one_file_goes_on_with_the_next(cx: &mut TestAppContext) {
    let mut desk = open(900., cx).await;
    let paths = [
        desk.file("large.bin", &vec![7; 3 << 20]),
        desk.file("b.txt", b"b"),
    ];
    let (host, thread) = (desk.host.clone(), desk.thread);
    demo::heard();
    desk.act(|window, cx| {
        let adding = from_files(&paths, thread, cx);
        host.update(cx, |host, cx| host.add(adding.clone(), window, cx));
        adding.update(cx, |adding, cx| {
            adding.go_on(cx);
            adding.remove(0, cx);
        });
    });
    let lines = desk.host(|host| host.lines.clone());
    assert!(
        matches!(&lines[..], [line] if line.starts_with("[b.txt]")),
        "{lines:?}"
    );
    assert!(desk.host(|host| host.adding.is_none()));
    let heard = demo::heard();
    let count = |is: fn(&Request) -> bool| heard.iter().filter(|request| is(request)).count();
    let started = count(|request| matches!(request, Request::StartPageUpload { .. }));
    let stopped = count(|request| matches!(request, Request::CancelPageUpload { .. }));
    assert_eq!(started - stopped, 1);
}

#[derive(Default)]
struct PhoneFiles {
    opened: Vec<std::sync::Arc<std::path::Path>>,
    saved: Vec<std::sync::Arc<std::path::Path>>,
}
impl gpui_kit::Global for PhoneFiles {}

fn install_files(desk: &mut Desk) {
    let root = desk.dir.path().to_owned();
    desk.act(|_, cx| {
        cx.set_global(PhoneFiles::default());
        crate::ui::Touch::page_files(
            root,
            |path, cx| {
                cx.global_mut::<PhoneFiles>().opened.push(path);
                gpui_kit::Task::ready(Ok(false))
            },
            |path, cx| {
                cx.global_mut::<PhoneFiles>().saved.push(path);
                gpui_kit::Task::ready(Ok(false))
            },
            cx,
        );
    });
}

#[gpui_kit::test]
async fn a_phone_opens_only_the_chosen_cached_file(cx: &mut TestAppContext) {
    let mut desk = open(360., cx).await;
    install_files(&mut desk);
    let bytes = b"\0\0\0\x1cftypmp42\0\0\0\x01";
    let video = desk.file("clip.mp4", bytes);
    desk.add_files(&[video]);
    assert!(
        desk.cx
            .update(|cx| cx.global::<PhoneFiles>().opened.is_empty())
    );
    desk.click("main");
    let path = desk
        .cx
        .update(|cx| cx.global::<PhoneFiles>().opened[0].clone());
    assert_eq!(path.parent().unwrap().parent(), Some(desk.dir.path()));
    assert!(path.ends_with("clip.mp4"));
    assert_eq!(fs::read(&path).unwrap(), bytes);
    desk.click("save-file");
    desk.cx.update(|cx| {
        let files = cx.global::<PhoneFiles>();
        assert_eq!(files.opened, files.saved);
        assert!(
            crate::toast::toasts(cx)
                .update(cx, |t, _| t.take())
                .is_empty()
        );
    });
    assert!(desk.cx.opened_path().is_none());
}

#[gpui_kit::test]
async fn a_phone_keeps_html_local_and_exports_it_only_on_request(cx: &mut TestAppContext) {
    use std::rc::Rc;

    cx.update(|cx| {
        cx.set_global(crate::ui::Touch {
            open_url: Rc::new(|_| {}),
            text_scale: 1.,
            notifications: Rc::new(|_| gpui_kit::Empty.into_any_element()),
        });
    });
    let mut desk = open(320., cx).await;
    install_files(&mut desk);
    let bytes = b"<html><HEAD><title>Signal log</title><script>alert(1)</script></HEAD>\n<body><h1>Signal log</h1><p>Plan</p></body></html>";
    let page = desk.file("Plan.HTML", bytes);
    desk.add_files(&[page]);
    assert!(!desk.shows("open"));
    desk.click("main");
    assert!(desk.shows("page-words"));
    desk.act(|window, _| {
        let words = gpui_kit::base::test_support::texts(window)
            .into_iter()
            .map(|item| item.text().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(
            words.iter().filter(|s| s.contains("Signal log")).count(),
            1,
            "{words:?}"
        );
    });
    for id in ["page-words", "page-source"] {
        desk.act(|window, _| {
            let page = window.find(id).bounds();
            let notice = window.find("page-notice").bounds();
            let toggle = window.find("source").bounds();
            assert!(notice.size.height > window.line_height(), "{notice:?}");
            for bounds in [notice, toggle] {
                assert!(
                    bounds.left() >= page.left() && bounds.right() <= page.right(),
                    "{bounds:?} outside {page:?}"
                );
            }
        });
        desk.click("source");
    }
    assert!(desk.shows("page-words"));
    desk.cx.update(|cx| {
        let files = cx.global::<PhoneFiles>();
        assert!(files.opened.is_empty() && files.saved.is_empty());
    });
    desk.click("save-file");
    desk.cx.update(|cx| {
        let files = cx.global::<PhoneFiles>();
        assert_eq!(fs::read(&files.saved[0]).unwrap(), bytes);
        assert!(files.opened.is_empty());
    });
}

#[gpui_kit::test]
async fn only_picker_copies_are_removed_after_adding_or_dismissing(cx: &mut TestAppContext) {
    let mut desk = open(360., cx).await;
    install_files(&mut desk);
    let copied = desk.dir.path().join("gpui-import-picture");
    let empty = desk.dir.path().join("gpui-import-empty");
    fs::create_dir(&copied).unwrap();
    fs::create_dir(&empty).unwrap();
    let one = desk.file("gpui-import-picture/one.txt", b"one");
    let two = desk.file("gpui-import-empty/two.txt", b"");
    let original = desk.file("original.txt", b"original");
    let (host, thread) = (desk.host.clone(), desk.thread);
    desk.act(|window, cx| {
        let adding = choose(None, thread, window, cx);
        host.update(cx, |host, cx| host.add(adding, window, cx));
    });
    desk.cx
        .simulate_path_prompt_response(|_| Some(vec![one, two, original.clone()]));
    desk.act(|_, _| {});
    assert!(!copied.exists() && empty.exists() && original.exists());
    desk.click(("stop", 1usize));
    assert!(!empty.exists() && original.exists());
}
