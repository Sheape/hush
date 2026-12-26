use hush_core::ids::AttachmentId;
use hush_protocol::page::{
    attachment_ids, attachment_target,
    markdown::{Kind, take},
};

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
fn a_colon_after_a_quoted_bracket_is_part_of_the_caption() {
    let id = AttachmentId::new();
    for caption in [r"\[draft\]: notes", r"a\]:", "[v1]: release", r"\\\]: v2"] {
        let link = format!("[{caption}](hush-media:{id})");
        assert_eq!(take(&link), (link.len(), Kind::Media, 0), "{link}");
        assert!(attachment_ids(&link).eq([id]), "{link}");
        let definition = format!("[{caption}]: manual.pdf");
        assert_eq!(take(&definition).1, Kind::Raw, "{definition}");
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

#[test]
fn a_fence_in_raw_markdown_does_not_hide_the_next_block() {
    let id = AttachmentId::new();
    for raw in [
        "<pre>\n~~~\n</pre>",
        "  <X-tag class='code'>\n```rust\n</X-tag>",
        "<!-- example\n~~~\n-->",
        "</aside>\n```",
        "[photo]: other.png\n   ```md",
        "\t[photo]: other.png\r\n~~~\r\n",
    ] {
        let page = format!("Intro\n{raw}\n \t\r\n![photo](<hush-media:{id}> \"title\")\n");
        assert!(attachment_ids(&page).eq([id]), "{page}");
    }
}

#[test]
fn a_raw_marker_inside_code_does_not_change_the_closing_fence() {
    let hidden = AttachmentId::new();
    let visible = AttachmentId::new();
    for marker in ["<pre>", "<!--", "[ref]: target", "<span title='test'>"] {
        let page = format!(
            "~~~~\n{marker}\n~~~\n\n[x](hush-media:{hidden})\n~~~~~\n[y](hush-media:{visible})"
        );
        assert!(attachment_ids(&page).eq([visible]), "{page}");
    }
}

#[test]
fn a_table_definition_cannot_hide_the_fence_after_the_table() {
    let hidden = AttachmentId::new();
    let visible = AttachmentId::new();
    for table in [
        "Heading\n| --- |\n[text]: url",
        "[heading]: url\n| --- |\ncell",
        "    first | second\r\n    :- | -:\r\n    [left]: url | right",
        "one \\| two\n| --- |\n[key]: value",
    ] {
        let page =
            format!("{table}\n~~~md\n\n[x](hush-media:{hidden})\n~~~\n![y](hush-media:{visible})");
        assert!(attachment_ids(&page).eq([visible]), "{page}");
    }
}

#[test]
fn table_links_survive_next_to_raw_blocks_and_real_fences() {
    let hidden = AttachmentId::new();
    let visible = AttachmentId::new();
    let page = format!(
        "col\n| --- |\n[cell](hush-media:{visible})\n<pre>\n~~~\n</pre>\n\n```\n[x](hush-media:{hidden})\n```\n[file](hush-media:{visible})"
    );
    assert!(attachment_ids(&page).eq([visible, visible]));
}

#[test]
fn heading_underlines_cannot_become_table_headers_during_retention() {
    let visible = AttachmentId::new();
    for underline in ["==", "--"] {
        let page = format!(
            "Heading\n{underline}\n| --- |\n[ref]: url\n~~~\n\n![photo](hush-media:{visible})"
        );
        let (len, kind, _) = take(&page);
        assert_eq!(&page[..len], format!("Heading\n{underline}"));
        assert_eq!(kind, Kind::Heading(if underline == "==" { 1 } else { 2 }));
        assert!(attachment_ids(&page).eq([visible]), "{page}");
    }
}

#[test]
fn a_standalone_file_cannot_take_the_next_table_header_as_an_underline() {
    let hidden = AttachmentId::new();
    let visible = AttachmentId::new();
    let file = format!(r#"![photo](<hush-media:{visible}> "title")"#);
    let page =
        format!("{file}\n==\n| --- |\n[ref]: url\n~~~\n\n[example](hush-media:{hidden})\n~~~");
    assert_eq!(take(&page), (file.len(), Kind::Media, 0));
    assert_eq!(take(&page[file.len() + 1..]).1, Kind::Table);
    assert!(attachment_ids(&page).eq([visible]));
}
