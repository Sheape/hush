# hush

hush brings coding agents from your machines into one native workspace. Talk to an agent in **Chat**, follow delegated tasks on the **Map**, and edit a shared Markdown **Page** without leaving the thread.

[Downloads](https://github.com/Sheape/hush/releases/latest) · [Builds](https://github.com/Sheape/hush/actions/workflows/ci.yml) · [Architecture](docs/architecture.md)

![A shared Markdown page in hush, with a project sidebar, editable table, task list and the agents working on the thread](docs/design/workspace.png)

Open a project or try an experiment in its own folder. The Inbox collects requests for your attention. Watchlists run recurring checks. Fleet shows machine load, running jobs and the changes a configuration sync would make.

hush runs the official CLIs for Claude Code, Codex, Antigravity, Freehand, OpenCode, pi and DeepSeek. Install and sign in to the ones you use. The [harness notes](docs/research) cover capabilities and plan restrictions.

## Get started

| Download | What to do |
|---|---|
| macOS 13+, Apple silicon | Unzip and move `hush.app` to Applications. It includes the daemon and CLI. The app is ad hoc signed and has no Apple notarization. See [Apple’s guidance](https://support.apple.com/en-us/102445) if macOS blocks the first launch. |
| Linux, x86-64 or arm64 | Extract the archive and place `hush` on your PATH. The CLI and daemon are built on Ubuntu 24.04. Service installation requires a systemd user session. |
| Android 8+, arm64 | Sign the unsigned APK with the Android SDK's [apksigner](https://developer.android.com/tools/apksigner) before installing. Keep your signing key for updates. |

Check downloads against `SHA256SUMS` in the release. To explore the desktop app with fictional data, run `/Applications/hush.app/Contents/MacOS/hush-app --demo`.

For a remote machine, run `hush service install` to start the daemon at login. Connect both devices to your tailnet and run `hush pair` on the host. Enter the code in the app. Use `hush devices` to review access and `hush devices --revoke ID` to remove it. A build-only machine can join through SSH in Fleet.

The tailnet provides transport encryption. Keep custom listeners on trusted networks. An agent running unrestricted commands can do anything your account can do, including using the local daemon socket. Isolate untrusted work in a separate account or VM.

### Sign the Android download

Run the first command once to create your own key. For updates, reuse that keystore. Run the last two commands in a folder containing one downloaded APK.

```sh
keytool -genkeypair -keystore hush.keystore -alias hush -keyalg RSA -keysize 3072 -validity 10000
apksigner sign --ks hush.keystore --out hush.apk hush-v*-android-arm64-unsigned.apk
apksigner verify hush.apk
```

## Write with agents

Open **Page** and type `/` to insert a heading, list, code block, quote, table or attachment. Paste images and spreadsheet cells, or drop files onto the page. The macOS app plays video and audio and previews HTML locally with scripts and network access disabled.

Select a passage to ask an agent about it. Review its suggestion before applying it. For direct edits, turn on **Agents** for that thread. Agents with Page tools can then read and edit the shared Markdown. Plan mode is read-only. Turn sharing off to revoke access.

hush saves changes automatically and keeps 50 revisions. Independent edits merge. When edits overlap, both versions stay available for review. A Page holds 256 KiB of Markdown, with separate attachments up to 256 MiB each and 1 GiB per thread.

## Build and test

Use the pinned Rust toolchain. The desktop app uses Ink by default and native Liquid Glass on supported macOS 26 or later systems. Other systems and Reduce Transparency use an in-app material.

```sh
cargo run --locked -p hush-app -- --demo
scripts/macos-app.sh
cargo install --locked --path crates/hush
```

For Android, install a JDK, Android SDK and NDK, plus ImageMagick on Linux. Run `rustup target add aarch64-linux-android` and `scripts/android-apk.sh`. This local build creates a signing key on first use. Set `KEYSTORE` to reuse an existing key.

Run `cargo fetch --locked` once, then `scripts/verify` for formatting, lint, isolation checks and offline tests including the UI. Live tests use real accounts or machines. List them with `scripts/test-live --list` and opt in with `scripts/test-live --confirm EXACT_NAME`.

The CI workflow can build all four packages on demand. A new `vX.Y.Z` tag on main matching the workspace version publishes them with checksums after verification.
