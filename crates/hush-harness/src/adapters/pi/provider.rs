pub enum Risk {
    Prohibited(&'static str),
    Unendorsed(&'static str),
}

impl Risk {
    pub fn text(&self) -> &'static str {
        match self {
            Self::Prohibited(text) | Self::Unendorsed(text) => text,
        }
    }
}

pub fn risk(provider: &str, oauth: Option<bool>) -> Option<Risk> {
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

pub fn on_plan(provider: &str, oauth: Option<bool>) -> Option<bool> {
    oauth.filter(|_| provider != "anthropic" || oauth == Some(false))
}
