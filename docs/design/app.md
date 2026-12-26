# Native workspace

The desktop app uses the Logbook layout. The project rail, conversation and people pane share one window. Narrow windows move the rails into drawers. Assistant and Projects share navigation history. Inbox, Watchlists and Experiments open directly from the title bar.

Ink uses IBM Plex Sans and JetBrains Mono. `theme.rs` maps status and appearance to colors. `shell/chrome.rs` draws the tinted controls. On macOS 26 or newer, `composer/glass.rs` places system glass between the transcript and message field. Reduced Transparency, unsupported surfaces and native media use the in-app material.

- **Chat** keeps its scroll position, selected agent, replies, message drafts and approvals. Selecting an agent also changes who receives the next prompt.
- **Map** follows delegation. Opening a node takes you to that agent in Chat.
- **Page** stores Markdown. The editor renders blocks, keeps unedited source intact and saves against a revision. Sharing starts off. A direct edit requires the thread's permission. A response to a quoted passage stays a suggestion until accepted.

## Verification

```sh
cargo run --locked -p hush-app -- --demo-still
out=$(mktemp -d)
cargo run --locked -p hush-app --features shots --example shots -- page 1440x920 "$out/page.png"
cargo run --locked -p hush-app --features shots --example frames -- busy many
```

The demo uses fictional data and in-memory preferences. The `shots` feature enables the headless renderer and UI tests. For a native window, the debug-only `driver` feature accepts GPUI Kit commands on stdin with `GPUI_KIT_DRIVER=stdin`. Keep the driver out of release builds.
