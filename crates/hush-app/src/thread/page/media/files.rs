use gpui_kit::SharedString;
use std::{io::Read as _, path::Path};

const MOST_HTML: u64 = 8 << 20;

pub fn opens(name: &str) -> bool {
    const KNOWN: &[&str] = &[
        "avif", "bmp", "gif", "heic", "jpeg", "jpg", "png", "tif", "tiff", "webp", "avi", "m4v",
        "mkv", "mov", "mp4", "webm", "aac", "aif", "aiff", "flac", "m4a", "mp3", "oga", "ogg",
        "opus", "wav", "htm", "html", "svg", "csv", "docx", "json", "key", "log", "md", "numbers",
        "odp", "ods", "odt", "pages", "pdf", "pptx", "rtf", "txt", "xlsx",
    ];
    let end = name
        .rsplit_once('.')
        .map(|(_, end)| end.to_ascii_lowercase());
    end.is_some_and(|end| KNOWN.contains(&end.as_str()))
}

pub fn is_page(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.ends_with(".html") || name.ends_with(".htm")
}

pub fn runs(name: &str) -> bool {
    is_page(name) || name.to_ascii_lowercase().ends_with(".svg")
}

#[cfg(target_os = "macos")]
fn mark(path: &Path) -> std::io::Result<()> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let mark = format!("0081;{:x};hush;", now.unwrap_or_default().as_secs());
    let flags = rustix::fs::XattrFlags::empty();
    Ok(rustix::fs::setxattr(
        path,
        "com.apple.quarantine",
        mark.as_bytes(),
        flags,
    )?)
}

#[cfg(not(target_os = "macos"))]
fn mark(_: &Path) -> std::io::Result<()> {
    Ok(())
}

pub fn prepare(path: &Path) -> Result<(), SharedString> {
    mark(path).map_err(|e| format!("Could not get the file ready: {e}.").into())
}

pub fn save(from: &Path, to: &Path) -> Result<(), SharedString> {
    let failed = |e| format!("Could not save it: {e}. Choose another folder.");
    std::fs::copy(from, to).map_err(failed)?;
    let _ = mark(to);
    Ok(())
}

pub fn read_html(path: &Path) -> Result<String, SharedString> {
    let failed = |e| format!("Could not read the page: {e}.");
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path).map_err(failed)?;
    file.take(MOST_HTML + 1)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    if bytes.len() as u64 > MOST_HTML {
        return Err("This page is too large to show here. Open it instead.".into());
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

pub fn harmless(page: &str) -> String {
    let page = without_hints(page)
        .replace('&', "&amp;")
        .replace('"', "&quot;");
    format!(
        r#"<!doctype html><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:; media-src data:; font-src data:; form-action 'none'; base-uri 'none'"><style>html,body{{margin:0;height:100%}}iframe{{display:block;border:0;width:100%;height:100%;background:#fff}}</style><iframe sandbox="" srcdoc="{page}"></iframe>"#
    )
}

fn without_hints(page: &str) -> String {
    let lower = page.to_ascii_lowercase();
    let mut out = String::with_capacity(page.len());
    let mut from = 0;
    for (at, _) in lower.match_indices('<') {
        if ["link", "meta"]
            .iter()
            .any(|tag| lower[at + 1..].starts_with(tag))
        {
            out.push_str(&page[from..=at]);
            out.push_str("x-");
            from = at + 1;
        }
    }
    out + &page[from..]
}
