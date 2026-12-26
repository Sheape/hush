#[path = "../src/thread/page/merge.rs"]
mod merge;

use futures_util::FutureExt as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Point, TestAppContext, Window, WindowBounds,
    WindowOptions, px, size, test::TestWindowExt as _,
};
use hush_app::{
    demo,
    fleet::{DaemonId, FleetExt as _},
    nav::{self, Route},
    prefs::Prefs,
    shell::Shell,
};
use hush_core::ids::ThreadId;
use hush_protocol::{Request, Response, page::Page};
use merge::{Clash, merge};
use proptest::prelude::*;
use std::time::Duration;

#[test]
fn independent_markdown_passages_keep_their_exact_bytes() {
    let base = "# Plan\r\n\r\n- [ ] café, then tea.\r\n\r\n```rs\r\nx();\r\n```";
    let mine = base.replace("[ ]", "[x]").replace("tea", "🍵");
    let theirs = base.replace("café", "coffee").replace("x();", "y();");
    let both = mine.replace("café", "coffee").replace("x();", "y();");
    assert_eq!(merge(base, &mine, &theirs), Ok(both.clone()));
    assert_eq!(merge(&mine, base, &both), Ok(theirs));
}

#[test]
fn edits_around_an_unspaced_passage_do_not_replace_it() {
    let base = "こんにちは世界";
    let mine = "「こんにちは世界」";
    let theirs = "こんにちは地球";
    assert_eq!(merge(base, mine, theirs), Ok("「こんにちは地球」".into()));
}

#[test]
fn conflicting_passages_and_insertions_do_not_choose_a_winner() {
    for (base, mine, theirs) in [
        ("a\nb\nc", "a\nc", "a\nB\nc"),
        ("a\nb", "a\nx\nb", "a\ny\nb"),
        ("red apple", "red pear", "red orange"),
        ("one", "one mine", "one theirs"),
        ("", "🌌", "👋"),
    ] {
        assert_eq!(merge(base, mine, theirs), Err(Clash));
        assert_eq!(merge(base, theirs, mine), Err(Clash));
    }
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn merging_is_symmetric_and_idempotent(
        base in "[a-zé 🍵\\n]{0,40}", mine in "[a-zé 🍵\\n]{0,40}", theirs in "[a-zé 🍵\\n]{0,40}",
    ) {
        prop_assert_eq!(merge(&base, &mine, &theirs), merge(&base, &theirs, &mine));
        prop_assert_eq!(merge(&base, &mine, &mine), Ok(mine.clone()));
        prop_assert_eq!(merge(&base, &base, &mine), Ok(mine));
    }

    #[test]
    fn edits_to_separate_lines_survive_undo(
        first in "[a-zé 🫖]{1,20}", last in "[a-zé 🫖]{1,20}",
    ) {
        let base = "1. old\n\n2. middle\n\n3. old\n";
        let mine = base.replace("1. old", &format!("1. {first}"));
        let theirs = base.replace("3. old", &format!("3. {last}"));
        let both = mine.replace("3. old", &format!("3. {last}"));
        prop_assert_eq!(merge(base, &mine, &theirs), Ok(both.clone()));
        prop_assert_eq!(merge(&mine, base, &both), Ok(theirs));
    }
}

struct Editor<'a> {
    thread: ThreadId,
    window: AnyWindowHandle,
    cx: &'a mut TestAppContext,
}

impl<'a> Editor<'a> {
    async fn open(cx: &'a mut TestAppContext) -> Self {
        Self::with(cx, Prefs::default(), None).await
    }

    async fn with(cx: &'a mut TestAppContext, prefs: Prefs, later: Option<&str>) -> Self {
        let thread = cx.update(|cx| {
            hush_app::init(prefs, cx);
            demo::install(cx);
            cx.set_reduce_motion(true);
            let route = demo::route("solo", cx).unwrap();
            nav::go(route, cx);
            let Route::Thread(thread) = route else {
                unreachable!()
            };
            thread
        });
        let window = cx.update(|cx| {
            let bounds = Bounds::new(Point::default(), size(px(1320.), px(860.)));
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| Shell::new(window, cx))
            })
        });
        cx.run_until_parked();
        let window = window.await.unwrap().0;
        let mut editor = Self { thread, window, cx };
        editor.other(0, "first and last").await;
        if let Some(text) = later {
            editor.other(1, text).await;
        }
        editor.wait(200);
        editor.act(|window, cx| window.click("view-page", cx));
        editor.wait(200);
        editor.act(|window, cx| window.click("undo", cx));
        editor.wait(100);
        editor.act(|window, cx| window.press("secondary-down", cx));
        editor
    }

    fn act<R>(&mut self, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        self.cx
            .update_window(self.window, |_, window, cx| f(window, cx))
            .unwrap()
    }

    fn wait(&mut self, ms: u64) {
        self.cx.run_until_parked();
        self.cx.executor().advance_clock(Duration::from_millis(ms));
        self.cx.run_until_parked();
        self.act(|window, cx| window.render_frame(cx));
        self.cx.run_until_parked();
    }

    async fn other(&mut self, base: u64, markdown: &str) {
        let thread = self.thread;
        let reply = self.cx.update(|cx| {
            let agent = Some(cx.fleet().thread(thread).unwrap().lead);
            cx.call(
                DaemonId::LOCAL,
                Request::SavePage {
                    thread,
                    base,
                    markdown: markdown.into(),
                    agent,
                },
            )
        });
        reply.await.unwrap();
    }

    async fn saved(&mut self) -> Page {
        let request = Request::ReadPage {
            thread: self.thread,
            revision: None,
        };
        let reply = self.cx.update(|cx| cx.call(DaemonId::LOCAL, request)).await;
        let Ok(Response::Page { page }) = reply else {
            panic!("{reply:?}")
        };
        page
    }
}

#[gpui_kit::test]
async fn autosave_merges_a_second_writer_after_the_last_keystroke(cx: &mut TestAppContext) {
    let mut editor = Editor::open(cx).await;
    editor.act(|window, cx| window.input(" part", cx));
    editor.wait(900);
    editor.act(|window, cx| window.input(" 🍵", cx));
    editor.wait(800);
    assert_eq!(editor.saved().await.revision, 1);
    editor.other(1, "FIRST and last").await;
    editor.wait(2000);
    let page = editor.saved().await;
    assert_eq!(page.markdown, "FIRST and last part 🍵");
    assert_eq!(page.revision, 3);
    editor.wait(2000);
    assert_eq!(editor.saved().await.revision, 3);
}

#[gpui_kit::test]
async fn a_save_reply_cannot_swallow_an_edit_or_a_later_notification(cx: &mut TestAppContext) {
    let mut editor = Editor::open(cx).await;
    editor.act(|window, cx| window.input(" part", cx));
    editor.act(|window, cx| window.press("secondary-s", cx));
    editor.other(2, "FIRST and last part").await;
    editor.act(|window, cx| window.input("!", cx));
    editor.wait(2000);
    assert_eq!(editor.saved().await.markdown, "FIRST and last part!");
}

#[gpui_kit::test]
async fn overlapping_autosaves_wait_for_an_explicit_choice(cx: &mut TestAppContext) {
    let mut editor = Editor::open(cx).await;
    editor.act(|window, cx| window.input(" mine", cx));
    editor.other(1, "first and last theirs").await;
    editor.wait(3000);
    editor.act(|window, cx| {
        assert!(window.try_find("conflict").is_some());
        window.click("compare", cx);
    });
    editor.wait(200);
    assert_eq!(editor.saved().await.revision, 2);
    editor.act(|window, cx| {
        assert!(window.try_find("difference").is_some());
        window.click("mine", cx);
    });
    editor.wait(200);
    assert_eq!(editor.saved().await.markdown, "first and last mine");
}

#[gpui_kit::test]
async fn undo_before_the_save_reply_is_itself_saved(cx: &mut TestAppContext) {
    let mut editor = Editor::open(cx).await;
    editor.act(|window, cx| window.input("!", cx));
    editor.act(|window, cx| window.press("secondary-s", cx));
    editor.act(|window, cx| window.press("backspace", cx));
    editor.wait(2000);
    let page = editor.saved().await;
    assert_eq!(page.markdown, "first and last");
    assert_eq!(page.revision, 3);
}

#[gpui_kit::test]
async fn a_notice_during_a_read_causes_another_read(cx: &mut TestAppContext) {
    let mut editor = Editor::open(cx).await;
    demo::heard();
    editor.other(1, "first version").await;
    editor.other(2, "next version").await;
    editor.wait(200);
    let reads = demo::heard()
        .into_iter()
        .filter(|r| matches!(r, Request::ReadPage { revision: None, .. }))
        .count();
    assert!(reads >= 2);
    editor.act(|window, cx| {
        window.press("secondary-down", cx);
        window.input("!", cx);
    });
    editor.wait(2000);
    assert_eq!(editor.saved().await.markdown, "next version!");
}

fn offline_draft(file: &std::path::Path) {
    let mut cx = TestAppContext::single();
    let mut editor = Editor::with(&mut cx, Prefs::load(file.into()), None)
        .now_or_never()
        .unwrap();
    editor.act(|_, cx| demo::lose(DaemonId::LOCAL, Some("offline"), cx));
    editor.act(|window, cx| window.input(" private", cx));
    editor.wait(50);
    cx.quit();
    assert!(
        std::fs::read_to_string(file)
            .unwrap()
            .contains("first and last private")
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            std::fs::metadata(file).unwrap().permissions().mode() & 0o077,
            0
        );
    }
}

#[test]
fn a_dirty_draft_survives_quit_and_rebases_on_the_new_remote_text() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("test.json");
    offline_draft(&file);
    let mut cx = TestAppContext::single();
    let mut editor = Editor::with(&mut cx, Prefs::load(file.clone()), Some("FIRST and last"))
        .now_or_never()
        .unwrap();
    editor.wait(2000);
    let page = editor.saved().now_or_never().unwrap();
    assert_eq!(page.markdown, "FIRST and last private");
    cx.quit();
    assert!(!std::fs::read_to_string(file).unwrap().contains("private"));
}

#[test]
fn a_recovered_conflict_survives_quit_but_not_confirmed_deletion() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("test.json");
    offline_draft(&file);
    for delete in [false, true] {
        let mut cx = TestAppContext::single();
        let mut editor = Editor::with(
            &mut cx,
            Prefs::load(file.clone()),
            Some("first and last theirs"),
        )
        .now_or_never()
        .unwrap();
        editor.wait(2000);
        assert!(editor.act(|window, _| window.try_find("conflict").is_some()));
        assert_eq!(editor.saved().now_or_never().unwrap().revision, 2);
        if delete {
            let thread = editor.thread;
            editor.act(|_, cx| {
                demo::happen(
                    DaemonId::LOCAL,
                    hush_core::event::Event::ThreadDeleted { thread },
                    cx,
                )
            });
            editor.wait(200);
        }
        cx.quit();
        assert_eq!(
            std::fs::read_to_string(&file).unwrap().contains("private"),
            !delete
        );
    }
}

#[test]
fn choosing_the_remote_revision_clears_the_recovered_draft() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("test.json");
    offline_draft(&file);
    let mut cx = TestAppContext::single();
    let mut editor = Editor::with(
        &mut cx,
        Prefs::load(file.clone()),
        Some("first and last theirs"),
    )
    .now_or_never()
    .unwrap();
    editor.wait(200);
    editor.act(|window, cx| window.click("theirs", cx));
    editor.wait(2000);
    let page = editor.saved().now_or_never().unwrap();
    assert_eq!(page.markdown, "first and last theirs");
    assert_eq!(page.revision, 4);
    cx.quit();
    assert!(!std::fs::read_to_string(file).unwrap().contains("private"));
}

#[gpui_kit::test]
async fn undo_and_redo_keep_agent_edits_across_many_revisions(cx: &mut TestAppContext) {
    let mut editor = Editor::open(cx).await;
    editor.act(|window, cx| window.input(" left", cx));
    editor.wait(1700);
    editor.act(|window, cx| window.input(" right", cx));
    editor.wait(1700);
    for i in 1..=55 {
        editor
            .other(i + 2, &format!("{i} and last left right"))
            .await;
        editor.wait(10);
    }
    for expected in ["55 and last left", "55 and last"] {
        editor.act(|window, cx| window.press("secondary-z", cx));
        editor.wait(1700);
        assert_eq!(editor.saved().await.markdown, expected);
    }
    let base = editor.saved().await.revision;
    editor.other(base, "new and last").await;
    editor.wait(100);
    for expected in ["new and last left", "new and last left right"] {
        editor.act(|window, cx| window.press("secondary-shift-z", cx));
        editor.wait(1700);
        assert_eq!(editor.saved().await.markdown, expected);
    }
}

#[gpui_kit::test]
async fn a_conflicting_undo_leaves_the_earlier_independent_edit_available(cx: &mut TestAppContext) {
    let mut editor = Editor::open(cx).await;
    editor.act(|window, cx| window.press("secondary-up", cx));
    editor.act(|window, cx| window.input("my ", cx));
    editor.wait(1700);
    editor.act(|window, cx| window.press("secondary-down", cx));
    editor.act(|window, cx| window.input("!", cx));
    editor.wait(1700);
    editor.other(3, "my first and last?").await;
    editor.wait(100);
    editor.act(|window, cx| window.press("secondary-z", cx));
    editor.wait(1700);
    assert_eq!(editor.saved().await.markdown, "my first and last?");
    editor.act(|window, cx| window.press("secondary-z", cx));
    editor.wait(1700);
    assert_eq!(editor.saved().await.markdown, "first and last?");
}

#[gpui_kit::test]
async fn typing_before_the_undo_merge_finishes_cancels_it(cx: &mut TestAppContext) {
    let mut editor = Editor::open(cx).await;
    editor.act(|window, cx| window.input(" mine", cx));
    editor.wait(1700);
    editor.other(2, "FIRST and last mine").await;
    editor.wait(100);
    editor.act(|window, cx| window.press("secondary-down", cx));
    editor.act(|window, cx| window.press("secondary-z", cx));
    editor.act(|window, cx| window.input("!", cx));
    editor.wait(1700);
    assert_eq!(editor.saved().await.markdown, "FIRST and last mine!");
    editor.act(|window, cx| window.press("secondary-z", cx));
    editor.wait(1700);
    assert_eq!(editor.saved().await.markdown, "FIRST and last mine");
}

#[gpui_kit::test]
async fn large_pages_lose_only_the_most_distant_undo_steps(cx: &mut TestAppContext) {
    let pad = "a short paragraph\n\n".repeat(40);
    let large = format!("{pad}```\n{}\n```\n\n{pad}end", "x".repeat(220 * 1024));
    let mut editor = Editor::with(cx, Prefs::default(), Some(&large)).await;
    for _ in 0..24 {
        editor.act(|window, cx| window.input("x", cx));
        editor.wait(950);
    }
    for _ in 0..24 {
        editor.act(|window, cx| window.press("secondary-z", cx));
    }
    editor.wait(1700);
    let page = editor.saved().await;
    let remaining = page.markdown.strip_prefix(&large).unwrap();
    assert!((1..24).contains(&remaining.len()), "{remaining}");
    for _ in 0..24 {
        editor.act(|window, cx| window.press("secondary-shift-z", cx));
    }
    editor.wait(1700);
    let page = editor.saved().await;
    assert_eq!(
        page.markdown.strip_prefix(&large),
        Some("x".repeat(24).as_str())
    );
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 8, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn short_typing_bursts_undo_together_and_new_typing_replaces_redo(
        burst in "[abcé😺]{2,6}", delay in 10u64..700,
    ) {
        let mut cx = TestAppContext::single();
        let mut editor = Editor::open(&mut cx).now_or_never().unwrap();
        for ch in burst.chars() {
            editor.act(|window, cx| window.input(&ch.to_string(), cx));
            editor.wait(delay);
        }
        editor.wait(1700);
        let written = editor.saved().now_or_never().unwrap().markdown;
        editor.act(|window, cx| window.press("secondary-z", cx));
        editor.wait(1700);
        let undone = editor.saved().now_or_never().unwrap().markdown;
        editor.act(|window, cx| window.input("!", cx));
        editor.act(|window, cx| window.press("secondary-shift-z", cx));
        editor.wait(1700);
        let latest = editor.saved().now_or_never().unwrap().markdown;
        cx.quit();
        prop_assert_eq!(written, format!("first and last{burst}"));
        prop_assert_eq!(undone, "first and last");
        prop_assert_eq!(latest, "first and last!");
    }
}
