mod support;

use hush_core::{harness::Permission, ids::*, orchestration::Orchestration};
use hush_daemon::hub::{Caller, Msg};
use hush_protocol::{
    AgentTool, EditPage, ErrorCode, Failure, ReadPage, Request, Response, ToolSpec, page::Page,
};
use serde_json::{Value, json};
use support::{PATIENCE, Turn, World, claude, script};
use tokio::sync::{mpsc, oneshot};

async fn running(permission: Permission) -> (World, ThreadId, Turn) {
    let (send, mut turns) = mpsc::unbounded_channel();
    let world = World::new(script(move |turn| {
        let _ = send.send(turn);
        std::future::pending()
    }))
    .await;
    let mut agent = claude();
    agent.permission = permission;
    let thread = world.thread(Orchestration::Solo { agent }, "Draft").await;
    let turn = tokio::time::timeout(PATIENCE, turns.recv())
        .await
        .unwrap()
        .unwrap();
    world
        .until("the new thread", |s| s.threads.get(&thread).map(|_| ()))
        .await;
    (world, thread, turn)
}

async fn as_agent(world: &World, agent: AgentId, request: Request) -> Result<Response, Failure> {
    let (reply, result) = oneshot::channel();
    world
        .inbox
        .send(Msg::Call {
            conn: 0,
            caller: Caller::Agent(agent),
            request,
            reply,
        })
        .unwrap();
    result.await.unwrap()
}

async fn offered(world: &World, agent: AgentId) -> Vec<ToolSpec> {
    let call = Request::Tool(AgentTool::Offered);
    let Response::Tools { tools, .. } = as_agent(world, agent, call).await.unwrap() else {
        panic!("expected tool definitions")
    };
    tools
}

async fn share(world: &World, thread: ThreadId, enabled: bool) {
    let call = Request::SetPageSharing { thread, enabled };
    assert_eq!(world.call(call).await.unwrap(), Response::Done);
}

async fn page(world: &World, thread: ThreadId) -> Page {
    let call = Request::ReadPage {
        thread,
        revision: None,
    };
    let Response::Page { page } = world.call(call).await.unwrap() else {
        panic!("expected a Page")
    };
    page
}

fn save(thread: ThreadId, base: u64, markdown: &str) -> Request {
    Request::SavePage {
        thread,
        base,
        markdown: markdown.into(),
        agent: None,
    }
}

fn read(offset: usize) -> AgentTool {
    AgentTool::ReadPage(ReadPage { offset })
}

fn edit(base: u64, passage: &str, replacement: &str) -> AgentTool {
    AgentTool::EditPage(EditPage {
        base,
        passage: passage.into(),
        replacement: replacement.into(),
    })
}

async fn result(turn: &Turn, tool: AgentTool) -> Value {
    let text = turn.tool(tool).await.unwrap();
    serde_json::from_str(&text).unwrap()
}

#[tokio::test]
async fn discovery_before_sharing_and_revocation_in_the_same_turn() {
    let (world, thread, turn) = running(Permission::Ask).await;
    let tools = offered(&world, turn.agent()).await;
    for name in ["read_page", "edit_page", "fleet_status", "run_job"] {
        assert!(tools.iter().any(|t| t.name == name));
    }
    assert!(turn.tool(AgentTool::FleetStatus).await.is_ok());
    let project = world.state().threads[&thread].project;
    let other = world
        .thread_in(project, Orchestration::Solo { agent: claude() }, "Other")
        .await;
    world.call(save(other, 0, "Private")).await.unwrap();
    share(&world, other, true).await;
    let enable = Request::SetPageSharing {
        thread,
        enabled: true,
    };
    for call in [
        enable,
        Request::ReadPage {
            thread: other,
            revision: None,
        },
        save(other, 1, "Overwrite"),
    ] {
        assert_eq!(
            as_agent(&world, turn.agent(), call).await.unwrap_err().code,
            ErrorCode::Forbidden
        );
    }
    world.check_replica().await;
    assert!(!world.state().threads[&thread].page_shared);
    assert!(world.state().threads[&other].page_shared);
    let mut old = serde_json::to_value(&world.state().threads[&other]).unwrap();
    old.as_object_mut().unwrap().remove("page_shared");
    let restored: hush_core::project::Thread = serde_json::from_value(old).unwrap();
    assert!(!restored.page_shared);
    for tool in [read(0), edit(0, "", "Before sharing")] {
        assert!(turn.tool(tool).await.unwrap_err().contains("shared"));
    }
    share(&world, thread, true).await;
    let first: AgentTool = serde_json::from_value(json!({"tool": "read_page"})).unwrap();
    assert_eq!(
        result(&turn, first).await,
        json!({"revision": 0, "offset": 0, "markdown": "", "next_offset": null})
    );
    for args in [
        json!({"tool": "read_page", "thread": other}),
        json!({"tool": "read_page", "revision": 1}),
        json!({"tool": "edit_page", "thread": other, "base": 1, "passage": "", "replacement": "x"}),
        json!({"tool": "edit_page", "agent": AgentId::new(), "base": 0, "passage": "", "replacement": "x"}),
    ] {
        assert!(serde_json::from_value::<AgentTool>(args).is_err());
    }
    let call: Request = serde_json::from_value(json!({
        "do": "tool", "tool": "edit_page", "base": 0, "passage": "", "replacement": "# Draft"
    }))
    .unwrap();
    assert_eq!(
        as_agent(&world, turn.agent(), call).await.unwrap(),
        Response::Tool {
            text: json!({"revision": 1}).to_string(),
            is_error: false,
        }
    );
    assert_eq!(result(&turn, read(0)).await["markdown"], "# Draft");
    share(&world, thread, false).await;
    assert!(turn.tool(read(0)).await.is_err());
    assert!(turn.tool(edit(1, "", "Revoked")).await.is_err());
    assert_eq!(page(&world, thread).await.markdown, "# Draft");
    assert_eq!(page(&world, other).await.markdown, "Private");
    world.check_replica().await;
    drop(turn);
    world.stop().await;
}

#[tokio::test]
async fn exact_edits_protect_intervening_user_changes_and_preserve_authors() {
    let (world, thread, turn) = running(Permission::Full).await;
    share(&world, thread, true).await;
    world.transcript(thread).await;
    let draft = "# 文\n\nbanana\n\nold\n";
    world.call(save(thread, 0, draft)).await.unwrap();
    assert_eq!(result(&turn, read(0)).await["revision"], 1);
    let revised = format!("{draft}\nMy notes");
    world.call(save(thread, 1, &revised)).await.unwrap();
    for base in [0, 1, 3] {
        assert!(
            turn.tool(edit(base, "old", "new"))
                .await
                .unwrap_err()
                .contains("changed")
        );
    }
    assert!(turn.tool(edit(2, "", &"x".repeat(65_536))).await.is_err());
    for passage in ["ana", "\n", "Old", " old", "unknown"] {
        assert!(turn.tool(edit(2, passage, "new")).await.is_err());
    }
    assert_eq!(page(&world, thread).await.markdown, revised);
    assert_eq!(
        result(&turn, edit(2, "old", "new")).await,
        json!({"revision": 3})
    );
    let stale = world.call(save(thread, 2, "Overwrite")).await.unwrap_err();
    assert_eq!(stale.code, ErrorCode::Outdated);
    result(&turn, edit(3, "", "!\n")).await;
    result(&turn, edit(4, "banana\n\n", "")).await;
    let latest = page(&world, thread).await;
    assert_eq!(latest.markdown, "# 文\n\nnew\n\nMy notes!\n");
    assert_eq!(latest.revision, 5);
    assert_eq!(latest.agent, Some(turn.agent()));
    assert!(
        latest
            .history
            .iter()
            .map(|r| r.agent)
            .eq([Some(turn.agent()); 3].into_iter().chain([None; 2]))
    );
    world.check_replica().await;
    assert_eq!(world.seen.lock().unwrap().page_changes, [thread; 3]);
    drop(turn);
    world.stop().await;
}

#[tokio::test]
async fn plan_reads_bounded_markdown_on_utf8_boundaries_without_history() {
    let (world, thread, turn) = running(Permission::Plan).await;
    let tools = offered(&world, turn.agent()).await;
    assert!(tools.iter().any(|t| t.name == "read_page"));
    assert!(
        !tools
            .iter()
            .any(|t| t.name == "edit_page" || t.name == "run_job")
    );
    world.call(save(thread, 0, "Previous draft")).await.unwrap();
    let start = "a".repeat(8191);
    let rest = "📝\nMore";
    let markdown = format!("{start}{rest}");
    world.call(save(thread, 1, &markdown)).await.unwrap();
    share(&world, thread, true).await;
    assert_eq!(
        result(&turn, read(0)).await,
        json!({"revision": 2, "offset": 0, "markdown": start, "next_offset": 8191})
    );
    assert_eq!(
        result(&turn, read(start.len())).await,
        json!({"revision": 2, "offset": 8191, "markdown": rest, "next_offset": null})
    );
    for offset in [8192, markdown.len() + 1, usize::MAX] {
        assert!(turn.tool(read(offset)).await.is_err());
    }
    assert!(
        turn.tool(edit(2, "", "Plan"))
            .await
            .unwrap_err()
            .contains("Plan")
    );
    assert_eq!(page(&world, thread).await.markdown, markdown);
    drop(turn);
    world.stop().await;
}

#[tokio::test]
async fn archiving_or_removing_trust_blocks_sharing_but_not_revocation() {
    let (world, thread, turn) = running(Permission::AcceptEdits).await;
    let project = world.state().threads[&thread].project;
    let archive = |archived| Request::UpdateThread {
        thread,
        title: None,
        archived: Some(archived),
        links: None,
    };
    let update = |trusted, archived| Request::UpdateProject {
        project,
        name: None,
        trusted: Some(trusted),
        archived: Some(archived),
    };
    for change in [archive(true), update(true, true), update(false, false)] {
        share(&world, thread, true).await;
        world.call(change).await.unwrap();
        assert!(turn.tool(read(0)).await.is_err());
        assert!(turn.tool(edit(0, "", "Blocked")).await.is_err());
        share(&world, thread, false).await;
        let enable = Request::SetPageSharing {
            thread,
            enabled: true,
        };
        assert_eq!(
            world.call(enable).await.unwrap_err().code,
            ErrorCode::Conflict
        );
        world.call(archive(false)).await.unwrap();
        world.call(update(true, false)).await.unwrap();
    }
    assert_eq!(page(&world, thread).await, Page::default());
    drop(turn);
    world.stop().await;
}
