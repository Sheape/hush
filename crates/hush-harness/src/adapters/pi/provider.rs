//! Which of pi's provider logins may be used. The sources are in
//! `docs/research/pi.md`, section 1.

pub enum Risk {
    /// Forbidden by the provider's terms. hush sends no prompt through it.
    Prohibited(&'static str),
    /// Works, but the provider has not agreed to it.
    Unendorsed(&'static str),
}

impl Risk {
    pub fn text(&self) -> &'static str {
        match self {
            Self::Prohibited(text) | Self::Unendorsed(text) => text,
        }
    }
}

/// `oauth` says whether the login is an account rather than an API key, if known.
pub fn risk(provider: &str, oauth: Option<bool>) -> Option<Risk> {
    // Only extensions add these, some with a suffix per account.
    let id = provider.to_lowercase();
    if ["antigravity", "gemini-cli", "pi-agy"]
        .iter()
        .any(|p| id.contains(p))
    {
        return Some(Risk::Prohibited(
            "hush sends nothing through this login: Google's terms forbid using an Antigravity \
             or Gemini CLI login in other programs and may suspend the account, so choose \
             another model or use hush's Antigravity harness.",
        ));
    }
    match provider {
        "anthropic" if oauth == Some(true) => Some(Risk::Unendorsed(
            "pi is using a Claude subscription login, which Anthropic does not permit in \
             third-party programs and may act against; use hush's Claude Code harness or an API \
             key instead.",
        )),
        "github-copilot" => Some(Risk::Unendorsed(
            "pi is using a GitHub Copilot login by presenting itself as VS Code, which GitHub has \
             not endorsed and could restrict your account for.",
        )),
        _ => None,
    }
}

/// Whether a subscription covers the tokens. pi's Claude login is billed per token
/// on top of the plan, so there it is not known.
pub fn on_plan(provider: &str, oauth: Option<bool>) -> Option<bool> {
    oauth.filter(|_| provider != "anthropic" || oauth == Some(false))
}
