mod support;

use hush_core::{
    ids::ProjectId,
    orchestration::Orchestration,
    project::WorkspaceKind::{self, Conversation, Experiment},
};
use hush_harness::TurnOutcome::Completed;
use hush_protocol::{ErrorCode, Request, Response};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
};
use support::{World, claude, fake_ssh, full, script};

async fn world() -> World {
    fake_ssh::seal();
    World::new(script(|_| async { Completed })).await
}

async fn create(world: &World, kind: WorkspaceKind) -> ProjectId {
    let request = Request::CreateWorkspace {
        kind,
        name: "  Read / write  ".into(),
    };
    let Response::Project { project } = world.call(request).await.unwrap() else {
        panic!("no project")
    };
    project
}

#[tokio::test]
async fn same_name_gets_private_empty_folders_and_the_thread_runs_in_its_own() {
    let world = world().await;
    let ordinary = world.project().await;
    let (a, b) = tokio::join!(create(&world, Conversation), create(&world, Experiment));
    assert_ne!(a, b);
    world.check_replica().await;
    let before = world.state();
    assert_eq!(before.projects.len(), 3);
    let root = world.dir.path().join("data/workspaces");
    fake_ssh::assert_inside(world.dir.path(), &root);
    assert_eq!(
        fs::metadata(&root).unwrap().permissions().mode() & 0o777,
        0o700
    );
    for (id, kind) in [(a, Conversation), (b, Experiment)] {
        let project = &before.projects[&id];
        assert_eq!(project.name, "Read / write");
        assert_eq!(project.workspace, Some(kind));
        assert!(project.trusted && !project.is_git && !project.archived);
        let path = Path::new(&project.path);
        assert_eq!(path, root.join(id.to_string()));
        fake_ssh::assert_inside(&root, path);
        assert_eq!(
            path.symlink_metadata().unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(path.read_dir().unwrap().count(), 0);
    }
    let thread = world
        .thread_in(a, Orchestration::Solo { agent: claude() }, "Hello")
        .await;
    world.settled().await;
    assert_eq!(
        world.launches.lock().unwrap()[0].cwd,
        Path::new(&before.projects[&a].path)
    );
    let dir = world.stop().await;
    let world = World::with(dir, full(), script(|_| async { Completed })).await;
    let state = world.state();
    assert_eq!(state.projects, before.projects);
    assert_eq!(state.threads[&thread].project, a);
    let lead = &state.agents[&state.threads[&thread].lead];
    assert_eq!(lead.cwd, before.projects[&a].path);
    assert!(lead.checkout.is_none());
    assert_eq!(world.prompts(lead.id).await, ["Hello"]);
    let plain = serde_json::to_value(&state.projects[&ordinary]).unwrap();
    assert!(plain.get("workspace").is_none());
    let scratch = serde_json::to_value(&state.projects[&a]).unwrap();
    assert_eq!(scratch["workspace"], "conversation");
    world.stop().await;
}

#[tokio::test]
async fn promotion_only_changes_kind_even_after_archiving_and_revoking_trust() {
    let world = world().await;
    let id = create(&world, Conversation).await;
    let other = create(&world, Conversation).await;
    world
        .call(Request::UpdateProject {
            project: id,
            name: Some("Draft".into()),
            trusted: Some(false),
            archived: Some(true),
        })
        .await
        .unwrap();
    world.check_replica().await;
    let mut expected = world.state().projects;
    let note = Path::new(&expected[&id].path).join("note.txt");
    fake_ssh::assert_inside(world.dir.path(), &note);
    fs::write(&note, "keep this").unwrap();
    for (project, kind) in [(id, Some(Experiment)), (id, None), (other, None)] {
        let reply = world
            .call(Request::SetWorkspace { project, kind })
            .await
            .unwrap();
        assert_eq!(reply, Response::Done);
        expected.get_mut(&project).unwrap().workspace = kind;
        world.check_replica().await;
        assert_eq!(world.state().projects, expected);
    }
    let wrong = Request::SetWorkspace {
        project: id,
        kind: Some(Experiment),
    };
    assert_eq!(
        world.call(wrong).await.unwrap_err().code,
        ErrorCode::Conflict
    );
    let missing = Request::SetWorkspace {
        project: ProjectId::new(),
        kind: None,
    };
    assert_eq!(
        world.call(missing).await.unwrap_err().code,
        ErrorCode::NotFound
    );
    let dir = world.stop().await;
    let world = World::with(dir, full(), script(|_| async { Completed })).await;
    assert_eq!(world.state().projects, expected);
    assert_eq!(fs::read_to_string(note).unwrap(), "keep this");
    world.stop().await;
}

#[tokio::test]
async fn reject_bad_names_before_making_workspaces() {
    let world = world().await;
    for name in ["  ", "two\nlines", "bad\0name", &"x".repeat(201)] {
        let request = Request::CreateWorkspace {
            kind: Conversation,
            name: name.into(),
        };
        assert_eq!(
            world.call(request).await.unwrap_err().code,
            ErrorCode::Invalid
        );
    }
    assert!(!world.dir.path().join("data/workspaces").exists());
    world.check_replica().await;
    assert!(world.state().projects.is_empty());
    world.stop().await;
}

#[tokio::test]
async fn refuse_a_link_or_file_in_place_of_the_workspace_root() {
    let world = world().await;
    let root = world.dir.path().join("data/workspaces");
    let outside = world.dir.path().join("outside");
    fake_ssh::assert_inside(world.dir.path(), &root);
    fake_ssh::assert_inside(world.dir.path(), &outside);
    fs::create_dir_all(root.parent().unwrap()).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::set_permissions(&outside, fs::Permissions::from_mode(0o700)).unwrap();
    symlink(&outside, &root).unwrap();
    let request = Request::CreateWorkspace {
        kind: Experiment,
        name: "Idea".into(),
    };
    assert!(world.call(request.clone()).await.is_err());
    assert_eq!(outside.read_dir().unwrap().count(), 0);
    assert!(root.is_symlink());
    fs::remove_file(&root).unwrap();
    fs::write(&root, "unchanged").unwrap();
    assert!(world.call(request).await.is_err());
    assert_eq!(fs::read_to_string(root).unwrap(), "unchanged");
    world.check_replica().await;
    assert!(world.state().projects.is_empty());
    world.stop().await;
}

#[tokio::test]
async fn a_workspace_must_not_inherit_a_project_or_repository() {
    let world = world().await;
    let data = world.dir.path().join("data");
    fake_ssh::assert_inside(world.dir.path(), &data);
    fs::create_dir_all(&data).unwrap();
    let request = Request::CreateWorkspace {
        kind: Conversation,
        name: "Draft".into(),
    };
    let git = data.join(".git");
    fs::create_dir(&git).unwrap();
    assert!(world.call(request.clone()).await.is_err());
    fs::remove_dir(&git).unwrap();
    let project = world.project_at(&data).await;
    assert_eq!(
        world.call(request).await.unwrap_err().code,
        ErrorCode::Conflict
    );
    world.check_replica().await;
    let state = world.state();
    assert_eq!(state.projects.len(), 1);
    assert_eq!(state.projects[&project].workspace, None);
    assert_eq!(data.join("workspaces").read_dir().unwrap().count(), 0);
    world.stop().await;
}
