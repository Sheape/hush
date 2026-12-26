//! Prompt text shared by adapters.

/// Put hush's instructions in front of the first prompt, for harnesses that cannot
/// take extra system instructions.
pub fn with_instructions(instructions: Option<&str>, prompt: &str) -> String {
    match instructions.map(str::trim).filter(|s| !s.is_empty()) {
        Some(text) => format!("<hush_instructions>\n{text}\n</hush_instructions>\n\n{prompt}"),
        None => prompt.to_string(),
    }
}

/// Shorten to one line for a list row.
pub fn one_line(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        return flat;
    }
    let mut cut: String = flat.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}
