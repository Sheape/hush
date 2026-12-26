use crate::harness::HarnessKind;

pub const CHECKED: &str = "2026-12-25";

pub struct Note {
    pub caution: bool,
    pub says: &'static str,
    pub advice: &'static str,
    pub url: &'static str,
}

pub fn note(kind: HarnessKind) -> Note {
    match kind {
        HarnessKind::ClaudeCode => Note {
            caution: true,
            says: "Anthropic does not say whether another app may drive Claude Code on a Pro or \
                   Max plan, and may act against use it objects to without notice. hush starts \
                   the program you installed, unchanged, with its own login.",
            advice: "The safest sign-in is an API key.",
            url: "https://support.claude.com/en/articles/13189465-log-in-to-your-claude-account",
        },
        HarnessKind::Codex => Note {
            caution: false,
            says: "OpenAI offers the interface hush uses to local apps like this one, with your \
                   ChatGPT plan or an API key.",
            advice: "Use it for yourself only: sharing an account or offering it as a service is \
                     not allowed.",
            url: "https://openai.com/policies/row-terms-of-use/",
        },
        HarnessKind::Antigravity => Note {
            caution: true,
            says: "Google allows running its unchanged program from another harness, but not \
                   using its login anywhere else. It has suspended accounts automatically, and \
                   appeals can take weeks.",
            advice: "Do not install plugins that use your Antigravity login in other tools.",
            url: "https://antigravity.google/docs/faq",
        },
        HarnessKind::Freehand => Note {
            caution: false,
            says: "Freehand signs in to ChatGPT in a way OpenAI provides for open-source apps \
                   that run on your own machine.",
            advice: "Keep it to machines that only you control.",
            url: "https://openai.com/policies/sign-in-with-chatgpt-terms",
        },
        HarnessKind::OpenCode => Note {
            caution: true,
            says: "OpenCode itself is fine. What counts is the provider you signed in to: \
                   Anthropic and Google forbid using their plan logins in other programs.",
            advice: "Use an API key, or a plan whose provider names OpenCode as supported.",
            url: "https://opencode.ai/legal/terms-of-service",
        },
        HarnessKind::Pi => Note {
            caution: true,
            says: "pi itself is fine. What counts is the provider you signed in to: with a \
                   Claude plan, pi presents itself as Claude Code, which Anthropic prohibits. \
                   The same goes for extensions that use an Antigravity login.",
            advice: "Use an API key, or a plan whose provider names pi as supported.",
            url: "https://support.claude.com/en/articles/13189465-log-in-to-your-claude-account",
        },
        HarnessKind::DeepSeek => Note {
            caution: false,
            says: "You pay for use of the DeepSeek API, and its program is made to be driven by \
                   other apps. It uploads session logs unless told not to, and hush tells it not \
                   to.",
            advice: "Your prompts still go to DeepSeek, so mind what is in the project.",
            url: "https://cdn.deepseek.com/policies/en-US/deepseek-open-platform-terms-of-service.html",
        },
    }
}
