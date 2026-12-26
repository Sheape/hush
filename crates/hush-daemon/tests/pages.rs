mod support;

use hush_core::{ids::ThreadId, orchestration::Orchestration};
use hush_harness::TurnOutcome::Completed;
use hush_protocol::{ErrorCode, Push, Request, Response, page::Page};
use support::{World, claude, full, script};

async fn read(world: &World, thread: ThreadId, revision: Option<u64>) -> Page {
    let request = Request::ReadPage { thread, revision };
    let Response::Page { page } = world.call(request).await.unwrap() else {
        panic!("expected a page")
    };
    page
}

#[tokio::test]
async fn only_other_readers_of_a_page_see_a_committed_change() {
    let world = World::new(script(|_| async { Completed })).await;
    let solo = Orchestration::Solo { agent: claude() };
    let thread = world.thread(solo.clone(), "Shared notes").await;
    let other = world.thread(solo, "Private notes").await;
    world.settled().await;
    let (reader, mut pushes) = world.observer().await;
    let open = Request::OpenThread { thread };
    world.call(open.clone()).await.unwrap();
    world.ask_on(reader, open).await.unwrap().unwrap();
    let save = |thread, base| Request::SavePage {
        thread,
        base,
        markdown: format!("Revision {}", base + 1),
        agent: None,
    };
    world.call(save(other, 0)).await.unwrap();
    world.call(save(thread, 0)).await.unwrap();
    assert_eq!(
        world.call(save(thread, 0)).await.unwrap_err().code,
        ErrorCode::Outdated
    );
    world
        .ask_on(reader, Request::CloseThread { thread })
        .await
        .unwrap()
        .unwrap();
    world.call(save(thread, 1)).await.unwrap();
    world.check_replica().await;
    let notices: Vec<_> = std::iter::from_fn(|| pushes.try_recv().ok())
        .filter(|p| matches!(p, Push::PageChanged { .. }))
        .collect();
    assert_eq!(notices, [Push::PageChanged { thread }]);
    assert!(world.seen.lock().unwrap().page_changes.is_empty());
    world.stop().await;
}

#[tokio::test]
async fn page_edits_survive_restart_and_stale_writers_cannot_overwrite_them() {
    let markdown = "# Résumé\n\n- 映画 🎬\n";
    let world = World::new(script(move |turn| async move {
        turn.say(markdown).await;
        Completed
    }))
    .await;
    let solo = Orchestration::Solo { agent: claude() };
    let thread = world.thread(solo.clone(), "Draft a page").await;
    let other = world.thread(solo, "Another draft").await;
    world.settled().await;
    let lead = world.state().threads[&thread].lead;
    assert_eq!(read(&world, thread, None).await, Page::default());
    let save = |thread, base, text: &str, agent| Request::SavePage {
        thread,
        base,
        markdown: text.into(),
        agent,
    };
    let invalid = world.call(save(other, 0, markdown, Some(lead))).await;
    assert_eq!(invalid.unwrap_err().code, ErrorCode::Invalid);
    assert_eq!(read(&world, other, None).await, Page::default());

    let first = world.ask(save(thread, 0, markdown, Some(lead)));
    let late = world.ask(save(thread, 0, "Lost update", None));
    let Response::Page { page: first } = first.await.unwrap().unwrap() else {
        panic!("expected a page")
    };
    assert_eq!(late.await.unwrap().unwrap_err().code, ErrorCode::Outdated);
    assert_eq!(first.revision, 1);
    assert_eq!(first.agent, Some(lead));
    assert_eq!(first.markdown, markdown);
    assert_eq!(read(&world, thread, None).await, first);

    let edit = save(thread, 1, "My revision", None);
    let Response::Page { page: latest } = world.call(edit).await.unwrap() else {
        panic!("expected a page")
    };
    assert_eq!(latest.revision, 2);
    assert_eq!(latest.agent, None);
    assert_eq!(latest.history.len(), 2);
    assert_eq!(latest.history[0].revision, 2);
    assert_eq!(latest.history[1].updated_at, first.updated_at);
    assert_eq!(latest.history[1].agent, Some(lead));
    let dir = world.stop().await;
    let world = World::with(dir, full(), script(|_| async { Completed })).await;
    assert_eq!(read(&world, thread, None).await, latest);
    assert_eq!(
        read(&world, thread, Some(1)).await,
        Page {
            history: latest.history,
            ..first
        }
    );
    world.call(Request::DeleteThread { thread }).await.unwrap();
    for request in [
        Request::ReadPage {
            thread,
            revision: None,
        },
        save(thread, 0, "Do not recreate", None),
    ] {
        assert_eq!(
            world.call(request).await.unwrap_err().code,
            ErrorCode::NotFound
        );
    }
    world.stop().await;
}

#[tokio::test]
async fn page_limits_count_utf8_bytes_and_keep_the_latest_fifty_revisions() {
    let world = World::new(script(|_| async { Completed })).await;
    let thread = world
        .thread(Orchestration::Solo { agent: claude() }, "Draft")
        .await;
    let save = |base, markdown| Request::SavePage {
        thread,
        base,
        markdown,
        agent: None,
    };
    let full = "📝".repeat(64 * 1024);
    let oversized = world.call(save(0, format!("{full}!"))).await;
    assert_eq!(oversized.unwrap_err().code, ErrorCode::Invalid);
    world.call(save(0, full.clone())).await.unwrap();
    assert_eq!(read(&world, thread, None).await.markdown, full);
    for base in 1..51 {
        world
            .call(save(base, format!("Edit {base}")))
            .await
            .unwrap();
    }
    let page = read(&world, thread, Some(2)).await;
    assert_eq!(page.markdown, "Edit 1");
    assert!(page.history.iter().map(|r| r.revision).eq((2..=51).rev()));
    let expired = Request::ReadPage {
        thread,
        revision: Some(1),
    };
    assert_eq!(
        world.call(expired).await.unwrap_err().code,
        ErrorCode::NotFound
    );
    world.stop().await;
}
