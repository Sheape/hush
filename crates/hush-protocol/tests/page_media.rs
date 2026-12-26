use hush_core::ids::AttachmentId;
use hush_protocol::page::{attachment_ids, attachment_target};

#[test]
fn every_editor_target_is_retained_in_pictures_and_links() {
    let id = AttachmentId::new();
    for uuid in [
        id.to_string(),
        id.to_string().to_uppercase(),
        id.as_uuid().simple().to_string(),
        id.as_uuid().braced().to_string(),
        id.as_uuid().urn().to_string(),
    ] {
        for target in [
            format!("hush-media:{uuid}"),
            format!("<hush-media:{uuid}>"),
            format!("  hush-media:{uuid}\t'title (a)'  "),
            format!(" <hush-media:{uuid}> \"movie 🎬\" "),
            format!("<hush-media:{uuid}>'title'"),
        ] {
            let tail = format!("]({target})");
            assert_eq!(attachment_target(&tail), Some((id, "")), "{tail}");
            let page = format!(" ![photo [a] \\] b{tail}\r\nSee [video{tail} and ![{tail}.");
            assert!(attachment_ids(&page).eq([id, id, id]), "{page}");
        }
    }
}

#[test]
fn unrelated_text_bad_destinations_and_code_are_not_attachments() {
    let id = AttachmentId::new();
    let url = format!("hush-media:{id}");
    for text in [
        url.clone(),
        format!("]({url})"),
        format!("\\[file]({url})"),
        format!("[file](https://example.com/{url})"),
        format!("[file]({url}extra)"),
        format!("[file]({url} extra)"),
        format!("[file]({url} 'unfinished)"),
        format!("[file]({url} \"title\" more)"),
        format!("[file](<{url})"),
        format!("[file]({url}>)"),
        format!("[file](<{url}>"),
        format!("`[file]({url})`"),
        format!("~~~markdown\n[file]({url})\n~~~"),
    ] {
        assert_eq!(attachment_ids(&text).next(), None, "{text}");
    }
    let page = format!("```\n[file]({url})\n```\n[file]({url})");
    assert!(attachment_ids(&page).eq([id]));
}

#[test]
fn unfinished_targets_do_not_swallow_later_links() {
    let id = AttachmentId::new();
    let malformed = "[x](<hush-media:".repeat(12_000);
    let page = format!("{malformed}[file](hush-media:{id})");
    assert!(attachment_ids(&page).eq([id]));
}
