use super::{Source, attachment, download, upload};
use crate::{demo, nav::Route};
use futures_util::FutureExt as _;
use gpui_kit::{App, TestAppContext};
use hush_core::ids::ThreadId;
use hush_protocol::{
    Request,
    page::{CHUNK_BYTES, MediaKind},
};
use std::{cell::RefCell, fs, os::unix::fs::PermissionsExt as _, rc::Rc, sync::Arc};

fn install(cx: &mut App) -> ThreadId {
    demo::install(cx);
    let _ = demo::heard();
    let Some(Route::Thread(thread)) = demo::route("solo", cx) else {
        panic!("a demo thread")
    };
    thread
}

#[gpui_kit::test]
async fn a_file_round_trips_in_chunks_and_stays_private(cx: &mut TestAppContext) {
    let thread = cx.update(install);
    let bytes = [b"ID3".as_slice(), &vec![7; CHUNK_BYTES * 2]].concat();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("music.mp3");
    fs::write(&file, &bytes).unwrap();
    let progress = Rc::new(RefCell::new(Vec::new()));
    let report = || {
        let progress = progress.clone();
        move |n, _: &mut App| progress.borrow_mut().push(n)
    };
    let sent = cx
        .update(|cx| upload(thread, "music.mp3".into(), Source::File(file), report(), cx))
        .await
        .unwrap();
    let chunk = CHUNK_BYTES as u64;
    let expected = [chunk, 2 * chunk, bytes.len() as u64];
    assert_eq!(progress.take(), expected);
    assert_eq!(sent.kind, MediaKind::Audio);
    let info = cx
        .update(|cx| attachment(thread, sent.id, cx))
        .await
        .unwrap();
    assert_eq!(info, sent);
    let path = cx
        .update(|cx| download(thread, &info, report(), cx))
        .await
        .unwrap();
    assert_eq!(progress.take(), expected);
    assert_eq!(path.file_name().unwrap(), "music.mp3");
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(
        path.parent()
            .unwrap()
            .metadata()
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    let _ = demo::heard();
    let cached = cx
        .update(|cx| download(thread, &info, report(), cx))
        .now_or_never()
        .unwrap()
        .unwrap();
    assert_eq!(cached, path);
    assert!(demo::heard().is_empty());
}

#[gpui_kit::test]
async fn dropping_a_partial_upload_cancels_its_reservation(cx: &mut TestAppContext) {
    let thread = cx.update(install);
    let task = Rc::new(RefCell::new(None));
    let cancel = task.clone();
    let source = Source::Bytes(Arc::from(vec![8; CHUNK_BYTES * 3]));
    *task.borrow_mut() = Some(cx.update(|cx| {
        upload(
            thread,
            "sample.bin".into(),
            source,
            move |_, _| {
                drop(cancel.take());
            },
            cx,
        )
    }));
    cx.run_until_parked();
    assert!(task.borrow().is_none());
    let calls = demo::heard();
    assert!(
        matches!(calls.as_slice(), [Request::StartPageUpload { .. }, Request::CancelPageUpload { thread: id, .. }] if *id == thread)
    );
}

#[gpui_kit::test]
async fn bad_names_and_inconsistent_sizes_are_not_cached(cx: &mut TestAppContext) {
    let thread = cx.update(install);
    let source = Source::Bytes(Arc::from(&b"hello"[..]));
    let info = cx
        .update(|cx| upload(thread, "note.txt".into(), source, |_, _| {}, cx))
        .await
        .unwrap();
    let mut changed = info.clone();
    changed.name = "../note.txt".into();
    assert!(
        cx.update(|cx| download(thread, &changed, |_, _| {}, cx))
            .await
            .is_err()
    );
    for len in [info.len - 1, info.len + 1] {
        let mut changed = info.clone();
        changed.len = len;
        assert!(
            cx.update(|cx| download(thread, &changed, |_, _| {}, cx))
                .await
                .is_err()
        );
    }
    let path = cx
        .update(|cx| download(thread, &info, |_, _| {}, cx))
        .await
        .unwrap();
    assert_eq!(fs::read(path).unwrap(), b"hello");
}

#[gpui_kit::test]
async fn dropping_a_download_never_publishes_the_partial_file(cx: &mut TestAppContext) {
    let thread = cx.update(install);
    let bytes: Arc<[u8]> = Arc::from(vec![4; CHUNK_BYTES * 3]);
    let source = Source::Bytes(bytes.clone());
    let info = cx
        .update(|cx| upload(thread, "sample.bin".into(), source, |_, _| {}, cx))
        .await
        .unwrap();
    let task = Rc::new(RefCell::new(None));
    let cancel = task.clone();
    *task.borrow_mut() =
        Some(cx.update(|cx| download(thread, &info, move |_, _| drop(cancel.take()), cx)));
    cx.run_until_parked();
    assert!(task.borrow().is_none());
    let _ = demo::heard();
    let path = cx
        .update(|cx| download(thread, &info, |_, _| {}, cx))
        .await
        .unwrap();
    assert!(matches!(
        demo::heard().first(),
        Some(Request::ReadPageChunk { offset: 0, .. })
    ));
    assert_eq!(fs::read(path).unwrap(), bytes.as_ref());
}
