//! One module per harness.

mod antigravity;
mod claude;
mod codex;
mod deepseek;
mod freehand;
mod opencode;
mod pi;

use crate::{Harness, ModelChoice};

pub fn all() -> Vec<Box<dyn Harness>> {
    vec![
        Box::new(claude::ClaudeCode),
        Box::new(codex::Codex::default()),
        Box::new(antigravity::Antigravity::default()),
        Box::new(freehand::Freehand::default()),
        Box::new(opencode::OpenCode::default()),
        Box::new(pi::Pi),
        Box::new(deepseek::DeepSeek::default()),
    ]
}

/// What to tell the user when a harness has no way back to its defaults.
fn kept(harness: &str, asked: &ModelChoice, using: &ModelChoice) -> Option<String> {
    let model = asked.model.is_none() && using.model.is_some();
    let effort = asked.effort.is_none() && using.effort.is_some();
    let what = match (model, effort) {
        (true, true) => "model and effort until others are",
        (true, false) => "model until another one is",
        (false, true) => "effort until another one is",
        (false, false) => return None,
    };
    Some(format!("{harness} keeps this {what} chosen."))
}
