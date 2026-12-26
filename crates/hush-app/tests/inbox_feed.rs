use gpui_kit::TestAppContext;
use hush_app::{
    demo,
    fleet::FleetExt as _,
    nav::{self, Route, Scope},
    prefs::Prefs,
    workspace::{InboxKind, inbox_count, inbox_items, mark_read},
};
use hush_core::{
    event::Event,
    time::Timestamp,
    watch::{Outcome, Reading},
};

#[gpui_kit::test]
async fn only_new_results_and_pending_decisions_count(cx: &mut TestAppContext) {
    cx.update(|cx| {
        hush_app::init(Prefs::default(), cx);
        demo::showcase(cx);
        let items = inbox_items(cx);
        let pending = cx.fleet().requests().count();
        assert!(pending > 0);
        assert!(items.windows(2).all(|pair| pair[0].at >= pair[1].at));
        assert_eq!(items.len(), inbox_count(cx));
        assert!(items.iter().any(|i| i.kind == InboxKind::Report));
        assert!(!items.iter().any(|i| i.title == "Nightly builds"));
        let changed = items.iter().find(|i| i.kind == InboxKind::Change).unwrap();
        nav::go(Route::Thread(changed.thread), cx);
        assert_eq!(nav::scope(cx), Scope::Assistant);
        mark_read(cx);
        assert_eq!(inbox_count(cx), pending);
        assert!(
            inbox_items(cx)
                .iter()
                .all(|i| i.unread == matches!(i.kind, InboxKind::Request(_)))
        );
        let (owner, mut thread) = {
            let fleet = cx.fleet();
            let thread = fleet.thread(changed.thread).unwrap();
            (thread.daemon, thread.it.clone())
        };
        for (outcome, count) in [(Outcome::Quiet, pending), (Outcome::Blocked, pending + 1)] {
            let watch = thread.watch.as_mut().unwrap();
            watch.record(Reading {
                at: Timestamp(watch.history[0].at.0 + 1),
                outcome,
                summary: "Result".into(),
            });
            demo::happen(
                owner,
                Event::Thread {
                    thread: thread.clone(),
                },
                cx,
            );
            assert_eq!(inbox_count(cx), count);
        }
        demo::happen(owner, Event::ThreadDeleted { thread: thread.id }, cx);
        assert_eq!(inbox_count(cx), pending);
    });
}
