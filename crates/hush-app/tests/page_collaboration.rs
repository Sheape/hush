#[path = "../src/thread/page/merge.rs"]
mod merge;

use futures_util::FutureExt as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Point, TestAppContext, VisualTestContext,
    Window, WindowBounds, WindowOptions, px, size, test::TestWindowExt as _,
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
        Self::reopen(cx, prefs, later.as_slice()).await
    }

    async fn reopen(cx: &'a mut TestAppContext, prefs: Prefs, history: &[&str]) -> Self {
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
        for (i, text) in history.iter().enumerate() {
            editor.other(i as u64 + 1, text).await;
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
        self.revision(None).await
    }

    async fn revision(&mut self, revision: Option<u64>) -> Page {
        let request = Request::ReadPage {
            thread: self.thread,
            revision,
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
fn offline_work_survives_a_process_lost_without_quitting() {
    for background in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("app.json");
        let mut cx = TestAppContext::single();
        let mut editor = Editor::with(&mut cx, Prefs::load(file.clone()), None)
            .now_or_never()
            .unwrap();
        editor.act(|window, _| window.activate_window());
        editor.wait(10);
        editor.act(|_, cx| demo::lose(DaemonId::LOCAL, Some("offline"), cx));
        editor.act(|window, cx| window.input(" draft", cx));
        if background {
            VisualTestContext::from_window(editor.window, editor.cx).deactivate_window();
            editor.wait(10);
        } else {
            editor.wait(1800);
        }
        let recovered = Prefs::load(file.clone());
        cx.quit();

        let mut cx = TestAppContext::single();
        let mut editor = Editor::with(&mut cx, recovered, Some("FIRST and last"))
            .now_or_never()
            .unwrap();
        editor.wait(2500);
        let page = editor.saved().now_or_never().unwrap();
        assert_eq!(
            page.markdown, "FIRST and last draft",
            "background={background}"
        );
        assert!(
            !std::fs::read_to_string(&file)
                .unwrap()
                .contains("first and last draft")
        );
        cx.quit();
    }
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
    editor.act(|_, cx| demo::lose(DaemonId::LOCAL, Some("offline"), cx));
    editor.act(|window, cx| window.click("theirs", cx));
    editor.wait(2000);
    cx.quit();
    let mut cx = TestAppContext::single();
    let mut editor = Editor::with(
        &mut cx,
        Prefs::load(file.clone()),
        Some("first and last theirs"),
    )
    .now_or_never()
    .unwrap();
    let human = editor.revision(Some(3)).now_or_never().unwrap();
    assert_eq!(human.markdown, "first and last private");
    assert_eq!(human.agent, None);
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

#[gpui_kit::test]
async fn offline_undo_never_publishes_an_unsent_autosave(cx: &mut TestAppContext) {
    let mut editor = Editor::open(cx).await;
    demo::heard();
    editor.act(|_, cx| demo::lose(DaemonId::LOCAL, Some("offline"), cx));
    editor.act(|window, cx| window.input(" discarded", cx));
    editor.wait(1800);
    let draft = |cx: &App| hush_app::prefs::get::<serde_json::Value>("page_drafts", cx);
    let held = editor.act(|_, cx| draft(cx));
    assert!(held.to_string().contains("first and last discarded"));
    editor.act(|window, cx| window.press("secondary-z", cx));
    assert!(
        editor
            .act(|_, cx| draft(cx))
            .as_object()
            .unwrap()
            .is_empty()
    );
    editor.act(|_, cx| demo::lose(DaemonId::LOCAL, None, cx));
    editor.wait(4000);
    assert!(
        !demo::heard()
            .iter()
            .any(|request| matches!(request, Request::SavePage { .. }))
    );
    let page = editor.saved().await;
    assert_eq!(
        (page.revision, page.markdown.as_str()),
        (1, "first and last")
    );
}

fn interrupted_undo(file: &std::path::Path) {
    let mut cx = TestAppContext::single();
    let mut editor = Editor::with(&mut cx, Prefs::load(file.into()), None)
        .now_or_never()
        .unwrap();
    editor.act(|window, cx| window.input("!", cx));
    editor.act(|window, cx| window.press("secondary-s", cx));
    editor.act(|window, cx| window.press("secondary-z", cx));
    cx.quit();
    let data: serde_json::Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    let held = data["page_drafts"]
        .as_object()
        .unwrap()
        .values()
        .next()
        .unwrap();
    assert_eq!(held["text"], "first and last");
    assert_eq!(held["sent"], "first and last!");
}

#[test]
fn a_lost_reply_uses_the_attempted_revision_before_merging_an_agent_edit() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("test.json");
    interrupted_undo(&file);
    let mut cx = TestAppContext::single();
    let mut editor = Editor::reopen(
        &mut cx,
        Prefs::load(file),
        &["first and last!", "FIRST and last!"],
    )
    .now_or_never()
    .unwrap();
    editor.wait(2000);
    let page = editor.saved().now_or_never().unwrap();
    assert_eq!(
        (page.revision, page.markdown.as_str()),
        (4, "FIRST and last")
    );
    cx.quit();
}

#[test]
fn an_expired_attempted_revision_requires_a_choice_even_when_undo_restored_the_base() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("test.json");
    interrupted_undo(&file);
    let mut history = vec!["FIRST and last!"; hush_protocol::page::HISTORY_LIMIT + 1];
    history[0] = "first and last!";
    let mut cx = TestAppContext::single();
    let mut editor = Editor::reopen(&mut cx, Prefs::load(file), &history)
        .now_or_never()
        .unwrap();
    editor.wait(2000);
    assert!(editor.act(|window, _| window.try_find("conflict").is_some()));
    assert_eq!(
        editor.saved().now_or_never().unwrap().revision,
        history.len() as u64 + 1
    );
    editor.act(|window, cx| window.click("mine", cx));
    editor.wait(200);
    assert_eq!(
        editor.saved().now_or_never().unwrap().markdown,
        "first and last"
    );
    cx.quit();
}

fn accept_offline(editor: &mut Editor<'_>) -> hush_core::ids::AgentId {
    use hush_core::{
        event::Event,
        ids::ItemId,
        time::Timestamp,
        transcript::{Item, ItemBody},
    };
    let thread = editor.thread;
    let lead = editor.act(|_, cx| cx.fleet().thread(thread).unwrap().lead);
    for key in ["home", "shift-end", "secondary-enter"] {
        editor.act(|window, cx| window.press(key, cx));
        editor.wait(100);
    }
    editor.act(|window, cx| window.input("Shorter", cx));
    editor.act(|window, cx| window.press("enter", cx));
    editor.wait(200);
    let item = Item {
        id: ItemId::new(),
        agent: lead,
        thread,
        turn: None,
        at: Timestamp::now(),
        started_at: None,
        ended_at: None,
        reply_to: None,
        reactions: Vec::new(),
        streaming: false,
        body: ItemBody::Text {
            text: "```passage\nshorter\n```".into(),
        },
    };
    editor.act(|_, cx| demo::happen(DaemonId::LOCAL, Event::Item { item }, cx));
    editor.wait(200);
    editor.act(|window, cx| window.click("undo", cx));
    editor.act(|window, cx| window.press("secondary-down", cx));
    editor.act(|_, cx| demo::lose(DaemonId::LOCAL, Some("offline"), cx));
    editor.act(|window, cx| window.input(" suffix", cx));
    editor.wait(2000);
    if !editor.act(|window, _| window.try_find("use").is_some()) {
        editor.act(|window, cx| window.click("notes", cx));
        editor.wait(200);
    }
    editor.act(|window, cx| window.click("use", cx));
    editor.wait(100);
    lead
}

#[test]
fn accepting_a_suggestion_offline_keeps_the_human_checkpoint_and_its_author() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("test.json");
    let mut cx = TestAppContext::single();
    let mut editor = Editor::with(&mut cx, Prefs::load(file.clone()), None)
        .now_or_never()
        .unwrap();
    let lead = accept_offline(&mut editor);
    cx.quit();
    let mut cx = TestAppContext::single();
    let mut editor = Editor::with(&mut cx, Prefs::load(file), None)
        .now_or_never()
        .unwrap();
    editor.wait(2000);
    let mine = editor.revision(Some(2)).now_or_never().unwrap();
    assert_eq!(
        (mine.markdown.as_str(), mine.agent),
        ("first and last suffix", None)
    );
    let theirs = editor.saved().now_or_never().unwrap();
    assert_eq!(
        (theirs.revision, theirs.markdown.as_str(), theirs.agent),
        (3, "shorter suffix", Some(lead))
    );
    cx.quit();
}

#[test]
fn rejected_checkpoint_does_not_block_a_valid_suggestion_or_a_correction() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("test.json");
    let pad = "a short paragraph\n\n".repeat(40);
    let mut large = format!("{pad}```\n\n```\n\n{pad}first and last");
    let size = hush_protocol::page::MAX_BYTES - 1;
    large.insert_str(pad.len() + 4, &"x".repeat(size - large.len()));
    let mut cx = TestAppContext::single();
    let mut editor = Editor::with(&mut cx, Prefs::load(file.clone()), Some(&large))
        .now_or_never()
        .unwrap();
    let lead = accept_offline(&mut editor);
    demo::heard();
    editor.act(|_, cx| demo::lose(DaemonId::LOCAL, None, cx));
    editor.wait(200);
    let accepted = editor.saved().now_or_never().unwrap();
    assert_eq!((accepted.revision, accepted.agent), (3, Some(lead)));
    assert!(accepted.markdown.ends_with("shorter suffix"));
    editor.act(|window, cx| window.press("secondary-down", cx));
    editor.act(|window, cx| window.press("backspace", cx));
    editor.wait(2000);
    let page = editor.saved().now_or_never().unwrap();
    assert_eq!(page.revision, 4);
    assert!(page.markdown.ends_with("shorter suffi"));
    let oversized = demo::heard().into_iter().filter(|request| {
        matches!(request, Request::SavePage { markdown, .. } if markdown.len() > hush_protocol::page::MAX_BYTES)
    }).count();
    assert_eq!(oversized, 1);
    cx.quit();
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("first and last suffix")
    );
    let mut cx = TestAppContext::single();
    let mut editor = Editor::reopen(
        &mut cx,
        Prefs::load(file.clone()),
        &[&large, &accepted.markdown, &page.markdown],
    )
    .now_or_never()
    .unwrap();
    demo::heard();
    editor.wait(2000);
    assert!(
        !demo::heard()
            .iter()
            .any(|r| matches!(r, Request::SavePage { .. }))
    );
    for _ in 0..6 {
        editor.act(|window, cx| window.press("backspace", cx));
    }
    editor.wait(2000);
    let corrected = editor.saved().now_or_never().unwrap();
    assert_eq!(corrected.revision, 5);
    assert_eq!(corrected.markdown, large);
    cx.quit();
    assert!(
        !std::fs::read_to_string(file)
            .unwrap()
            .contains("first and last suffix")
    );
}

#[gpui_kit::test]
async fn an_offline_restore_keeps_both_revisions_across_editor_eviction(cx: &mut TestAppContext) {
    let mut editor = Editor::with(cx, Prefs::default(), Some("a second revision")).await;
    editor.act(|window, cx| window.input(" mine", cx));
    editor.act(|window, cx| window.click("history", cx));
    editor.wait(100);
    editor.act(|window, cx| window.click(("revision", 1usize), cx));
    editor.wait(100);
    editor.act(|_, cx| demo::lose(DaemonId::LOCAL, Some("offline"), cx));
    editor.act(|window, cx| window.click("restore", cx));
    editor.wait(2000);
    let thread = editor.thread;
    let others = editor.act(|_, cx| {
        cx.fleet()
            .threads()
            .map(|t| t.id)
            .filter(|&t| t != thread)
            .take(9)
            .collect::<Vec<_>>()
    });
    assert_eq!(others.len(), 9);
    for id in others {
        editor.act(|_, cx| nav::go(Route::Thread(id), cx));
        editor.wait(100);
    }
    let held: serde_json::Value = editor.act(|_, cx| hush_app::prefs::get("page_drafts", cx));
    assert!(held.to_string().contains("a second revision mine"));
    editor.act(|_, cx| nav::go(Route::Thread(thread), cx));
    editor.wait(200);
    editor.act(|window, cx| window.click("view-page", cx));
    editor.act(|_, cx| demo::lose(DaemonId::LOCAL, None, cx));
    editor.wait(2000);
    let page = editor.saved().await;
    assert_eq!(
        (page.revision, page.markdown.as_str()),
        (4, "first and last")
    );
    assert_eq!(
        editor.revision(Some(3)).await.markdown,
        "a second revision mine"
    );
}
