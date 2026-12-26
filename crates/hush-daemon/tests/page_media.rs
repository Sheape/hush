mod support;

use base64::{Engine, engine::general_purpose::STANDARD};
use hush_core::{
    ids::{AttachmentId, ThreadId},
    orchestration::Orchestration,
    time::Timestamp,
};
use hush_harness::TurnOutcome::Completed;
use hush_protocol::{
    ErrorCode, Request, Response,
    page::{Attachment, CHUNK_BYTES, HISTORY_LIMIT, MAX_ATTACHMENT_BYTES, MediaKind},
};
use std::{
    io::Write,
    os::unix::fs::{MetadataExt, symlink},
    path::PathBuf,
    time::Duration,
};
use support::{World, claude, fake_ssh, full, script};

async fn setup() -> (World, ThreadId) {
    let world = World::new(script(|_| async { Completed })).await;
    let thread = world
        .thread(Orchestration::Solo { agent: claude() }, "Notes")
        .await;
    world.settled().await;
    (world, thread)
}

fn start(thread: ThreadId, name: &str, len: u64) -> Request {
    Request::StartPageUpload {
        thread,
        name: name.into(),
        len,
    }
}

async fn reserve(world: &World, thread: ThreadId, name: &str, len: u64) -> AttachmentId {
    let Response::PageUpload { id } = world.call(start(thread, name, len)).await.unwrap() else {
        panic!("expected an upload")
    };
    id
}

fn upload(thread: ThreadId, id: AttachmentId, offset: u64, bytes: &[u8]) -> Request {
    Request::UploadPageChunk {
        thread,
        id,
        offset,
        data: STANDARD.encode(bytes),
    }
}

fn save(thread: ThreadId, base: u64, markdown: &str) -> Request {
    Request::SavePage {
        thread,
        base,
        markdown: markdown.into(),
        agent: None,
    }
}

fn path(world: &World, id: AttachmentId) -> PathBuf {
    world
        .dir
        .path()
        .join("data/page-media")
        .join(id.to_string())
}

async fn removed(file: PathBuf) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while file.try_exists().unwrap() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the file should have been removed");
}

#[tokio::test]
async fn only_readers_of_this_thread_can_fetch_completed_bytes_and_history_keeps_them() {
    let (world, thread) = setup().await;
    let other = world
        .thread(Orchestration::Solo { agent: claude() }, "Other")
        .await;
    world.settled().await;
    let (reader, _pushes) = world.observer().await;
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.resize(CHUNK_BYTES + 3, 17);
    let id = reserve(&world, thread, "映画.PNG", bytes.len() as u64).await;
    let first = upload(thread, id, 0, &bytes[..3]);
    assert_eq!(
        world
            .ask_on(reader, first.clone())
            .await
            .unwrap()
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    assert_eq!(world.call(first).await.unwrap(), Response::Done);
    let info = Request::ReadPageAttachment { thread, id };
    assert_eq!(
        world.call(info.clone()).await.unwrap_err().code,
        ErrorCode::NotFound
    );
    let finished = world
        .call(upload(thread, id, 3, &bytes[3..]))
        .await
        .unwrap();
    let Response::PageAttachment { attachment } = &finished else {
        panic!("expected attachment metadata")
    };
    assert_eq!(attachment.kind, MediaKind::Image);
    assert_eq!(attachment.name, "映画.PNG");
    assert_eq!(attachment.id, id);
    assert_eq!(attachment.len, bytes.len() as u64);
    let file = path(&world, id);
    assert_eq!(file.metadata().unwrap().mode() & 0o777, 0o600);
    assert_eq!(
        file.parent().unwrap().metadata().unwrap().mode() & 0o777,
        0o700
    );
    let link = format!("![still](hush-media:{id})");
    for request in [
        Request::ReadPageAttachment { thread: other, id },
        Request::ReadPageChunk {
            thread: other,
            id,
            offset: 0,
        },
        save(other, 0, &link),
    ] {
        assert_eq!(
            world.call(request).await.unwrap_err().code,
            ErrorCode::NotFound
        );
    }
    let mut actual = Vec::new();
    while actual.len() < bytes.len() {
        let request = Request::ReadPageChunk {
            thread,
            id,
            offset: actual.len() as u64,
        };
        let Response::PageChunk { data } = world.ask_on(reader, request).await.unwrap().unwrap()
        else {
            panic!("expected data")
        };
        let chunk = STANDARD.decode(data).unwrap();
        assert!(!chunk.is_empty() && chunk.len() <= CHUNK_BYTES);
        actual.extend(chunk);
    }
    assert_eq!(actual, bytes);
    world.call(save(thread, 0, &link)).await.unwrap();
    world.call(save(thread, 1, "No image")).await.unwrap();
    let dir = world.stop().await;
    let world = World::with(dir, full(), script(|_| async { Completed })).await;
    assert_eq!(world.call(info.clone()).await.unwrap(), finished);
    let mut revision = 2;
    for markdown in [
        format!(r#"![still](hush-media:{id} "title")"#),
        format!("![still](<hush-media:{id}>)"),
    ] {
        for _ in 0..HISTORY_LIMIT {
            world.call(save(thread, revision, &markdown)).await.unwrap();
            revision += 1;
        }
        let read = Request::ReadPageChunk {
            thread,
            id,
            offset: 0,
        };
        let Response::PageChunk { data } = world.call(read).await.unwrap() else {
            panic!("expected data")
        };
        assert_eq!(STANDARD.decode(data).unwrap(), bytes[..CHUNK_BYTES]);
    }
    for _ in 1..HISTORY_LIMIT {
        world
            .call(save(thread, revision, "No image"))
            .await
            .unwrap();
        revision += 1;
    }
    assert_eq!(world.call(info.clone()).await.unwrap(), finished);
    world
        .call(save(thread, revision, "No image"))
        .await
        .unwrap();
    assert_eq!(
        world.call(info).await.unwrap_err().code,
        ErrorCode::NotFound
    );
    removed(file).await;
    world.stop().await;
}

#[tokio::test]
async fn bad_names_sizes_and_chunks_are_refused() {
    let (world, thread) = setup().await;
    for (name, len) in [
        ("../escape", 1),
        ("/private/a", 1),
        ("..\\escape", 1),
        ("a\0b", 1),
        ("", 1),
        ("file", 0),
        ("file", MAX_ATTACHMENT_BYTES + 1),
    ] {
        assert_eq!(
            world.call(start(thread, name, len)).await.unwrap_err().code,
            ErrorCode::Invalid
        );
    }
    for (offset, data) in [
        (1, "!".into()),
        (0, STANDARD.encode([0])),
        (1, STANDARD.encode([0, 1])),
        (1, String::new()),
        (1, STANDARD.encode(vec![0; CHUNK_BYTES + 1])),
    ] {
        let id = reserve(&world, thread, "f", 2).await;
        world.call(upload(thread, id, 0, b"a")).await.unwrap();
        let invalid = Request::UploadPageChunk {
            thread,
            id,
            offset,
            data,
        };
        assert_eq!(
            world.call(invalid).await.unwrap_err().code,
            ErrorCode::Invalid
        );
        assert_eq!(
            world
                .call(upload(thread, id, 1, b"b"))
                .await
                .unwrap_err()
                .code,
            ErrorCode::NotFound
        );
        removed(path(&world, id)).await;
    }
    world.stop().await;
}

#[tokio::test]
async fn unfinished_uploads_count_against_the_thread_quota() {
    let (world, thread) = setup().await;
    for _ in 0..4 {
        reserve(&world, thread, "large", MAX_ATTACHMENT_BYTES).await;
    }
    assert_eq!(
        world
            .call(start(thread, "too much", 1))
            .await
            .unwrap_err()
            .code,
        ErrorCode::Invalid
    );
    world.stop().await;
}

#[tokio::test]
async fn cancel_restart_and_thread_deletion_clean_up_staging_and_final_files() {
    let (world, thread) = setup().await;
    let id = reserve(&world, thread, "file", 2).await;
    world.call(upload(thread, id, 0, b"a")).await.unwrap();
    world
        .call(Request::CancelPageUpload { thread, id })
        .await
        .unwrap();
    removed(path(&world, id)).await;
    let id = reserve(&world, thread, "partial", 2).await;
    world.call(upload(thread, id, 0, b"a")).await.unwrap();
    let partial = path(&world, id);
    let dir = world.stop().await;
    let world = World::with(dir, full(), script(|_| async { Completed })).await;
    removed(partial).await;
    let id = reserve(&world, thread, "fake.jpg", 4).await;
    let result = world.call(upload(thread, id, 0, b"text")).await.unwrap();
    assert!(
        matches!(result, Response::PageAttachment { attachment } if attachment.kind == MediaKind::File)
    );
    world
        .call(save(thread, 0, &format!("[file](hush-media:{id})")))
        .await
        .unwrap();
    let staging = reserve(&world, thread, "draft", 10).await;
    world.call(upload(thread, staging, 0, b"a")).await.unwrap();
    world.call(Request::DeleteThread { thread }).await.unwrap();
    removed(path(&world, id)).await;
    removed(path(&world, staging)).await;
    world.stop().await;
}

#[tokio::test]
async fn cancellation_during_a_write_cannot_bring_the_upload_back() {
    let (world, thread) = setup().await;
    let id = reserve(&world, thread, "file", CHUNK_BYTES as u64 + 1).await;
    let writing = world.ask(upload(thread, id, 0, &vec![3; CHUNK_BYTES]));
    world
        .call(Request::CancelPageUpload { thread, id })
        .await
        .unwrap();
    let _ = writing.await.unwrap();
    removed(path(&world, id)).await;
    assert_eq!(
        world
            .call(upload(thread, id, CHUNK_BYTES as u64, b"x"))
            .await
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    world.stop().await;
}

#[tokio::test]
async fn a_completed_upload_never_saved_to_a_page_expires_while_offline() {
    let (world, thread) = setup().await;
    let id = reserve(&world, thread, "sample", 2).await;
    world.call(upload(thread, id, 0, b"a")).await.unwrap();
    let path = path(&world, id);
    let dir = world.stop().await;
    // Simulate the end of the upload with a deadline in the past.
    fake_ssh::assert_fixture(&path);
    std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"b")
        .unwrap();
    let attachment = Attachment {
        id,
        name: "sample".into(),
        len: 2,
        kind: MediaKind::File,
    };
    let mut store = hush_store::Store::open(dir.path().join("hush.db")).unwrap();
    store
        .finish_attachment(thread, &attachment, Timestamp(1))
        .unwrap();
    drop(store);
    let world = World::with(dir, full(), script(|_| async { Completed })).await;
    removed(path).await;
    assert_eq!(
        world
            .call(Request::ReadPageAttachment { thread, id })
            .await
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    world.stop().await;
}

#[tokio::test]
async fn a_link_substituted_for_an_attachment_cannot_be_read() {
    let (world, thread) = setup().await;
    let id = reserve(&world, thread, "file", 4).await;
    world.call(upload(thread, id, 0, b"text")).await.unwrap();
    let file = path(&world, id);
    let target = world.dir.path().join("another-file");
    fake_ssh::assert_fixture(&file);
    fake_ssh::assert_fixture(&target);
    std::fs::rename(&file, &target).unwrap();
    symlink(&target, &file).unwrap();
    let read = Request::ReadPageChunk {
        thread,
        id,
        offset: 0,
    };
    assert_eq!(world.call(read).await.unwrap_err().code, ErrorCode::Failed);
    world.call(Request::DeleteThread { thread }).await.unwrap();
    removed(file).await;
    assert_eq!(std::fs::read(target).unwrap(), b"text");
    world.stop().await;
}
