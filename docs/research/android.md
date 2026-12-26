# Android client: can it be GPUI?

Checked on 2026-12-25 with the GPUI Android prototype.

**The app exists now:** `crates/hush-android`, built with `scripts/android-apk.sh`. It uses `hush-app` as a library, so the crate was not split. [What the app showed](#what-the-app-showed) has what was measured with it. The rest is the spike's record, corrected where the app proved it wrong.

How each claim is known:

- **[ran]** seen in the spike, on an Android 15 arm64 emulator (1080x2400, density 2.625).
- **[app]** seen with the app itself, on the same emulator, against a daemon with pretend agents.
- **[source]** read in code, commits, issues or official docs, not run here.
- **[inferred]** a conclusion, not tested.

## Verdict

**Yes, build it in GPUI**, on `gpui-mobile`, sharing views with the desktop app. Make it conditional on one check that was not possible here: a day on a real phone, to measure scrolling and use the composer.

- A GPUI 0.3.0 + gpui-component 1.1.0 app builds into an APK, draws correctly, takes text from the stock keyboard, survives backgrounding and rotation, and delivers approval notifications in Doze. [ran]
- It is not finished. The port is a young community project, not part of Zed's GPUI. There are nine known defects: eight have a workaround that was run and one is unexplained. See [defects](#defects-found).
- **Smoothness is unproven.** The emulator says nothing about it, and the only phone numbers available are other people's.
- Fallback: Kotlin Compose over the same Rust client through UniFFI. Keep it cheap by keeping GPUI out of the client crates.

## State of GPUI on Android

| Project | State | Use it? |
|---|---|---|
| `zed-industries/gpui` 0.3.0 | No Android crate. iOS "experimental". Has hooks a port can use: `WindowInsets` with an `ime` inset, `show_soft_keyboard`, back handler, touch events, Android scroll physics. Three open Android PRs without review: #330, #581, #861. The earlier request was closed as not planned (discussion #488). [source] | Not yet |
| `itsbalamurali/gpui-mobile` (git `a6d4262`, 2026-12-22) | Works with official `gpui =0.3.0` since 12-18. Vulkan, GLES 3 as second choice. Mostly one maintainer, active. Can be used under Apache-2.0. The crates.io release 0.1.0 dates from March and is stale. [source, ran] | **Yes, pinned by git rev** |
| gpui PR #861 | Adapted from gpui-mobile. Better text input (cursor and selection synced with the keyboard), animated keyboard inset, 117 tests, tried on a Galaxy A50. No accessibility, one window. [source] | Take fixes from it; switch if it merges |
| GPUI CE | No Android. [source] | No |
| `longbridge/gpui-kit` 1.1.0 | The components compile and run on Android. Has touch code: long-press selection, handles, edit menu, sheets that avoid the keyboard. Pins the same `gpui =0.3.0`. Its launcher (`gpui_platform`) is excluded on Android, so the port must start the app. [source, ran] | Yes |
| `gpui-fast` | Its maintainer says it does not aim to support mobile. [source] | No |

A very similar product exists: `herdr-gpui-android`, a remote client for coding agents, runs on a Pixel 9 Pro Fold. It uses native Android views for host lists and sheets, and GPUI for the terminal. [source]

## What the spike showed

One screen with 96 coloured cells, a 2000-row list with hush avatars, a markdown thread, and a composer; a WebSocket on tokio; a small Java shell for the service and notifications. It links `hush-core`, `hush-protocol` and `hush-avatar`.

| Area | Result |
|---|---|
| Rendering | Pass. Vulkan; rounded cells, avatars, icons and code highlighting all correct. [ran] |
| gpui-component | Pass: `Button`, `Input`, `TextView::markdown`, `Root`, theme. Others not tried. [ran] |
| Touch, fling | Works, with momentum. Under heavy load slow swipes sometimes did not fling, or counted as a tap on a row. [ran] Probably late touch timestamps; recheck on a phone. [inferred] |
| Soft keyboard | AOSP keyboard: composing text, suggestions, autocorrect, backspace into committed text, send. [ran] Gboard, voice, swipe typing and CJK input not tried. |
| Keyboard context | The keyboard cannot see text around the cursor, because the port clears its hidden field after each commit. Expect weaker suggestions and trouble with cursor gestures. [source] |
| Keyboard inset | Fails at `targetSdk 35`: the keyboard covers the composer. Passes at 34. [ran] |
| Fonts | Latin, Greek, Cyrillic, Japanese, Korean, Hebrew, Thai pass. Emoji and monospace pass after a fix. **Arabic and Hindi show boxes.** [ran] |
| Density, insets | Pass, including status bar and navigation bar. In landscape the navigation bar covers the right edge unless the app uses the side insets too. [ran] |
| Home and return | Pass: surface replaced, state kept. [ran] |
| Rotation | Pass: same process, new layout. [ran] |
| Back | Hides the keyboard, then leaves the app. **Reopening crashed** until worked around. [ran] The port does not offer Back to GPUI, so in-app Back needs a small bridge. [source] |
| Clipboard | Copy reaches the system clipboard. [ran] Long-press selected "mig" of "migration". Paste not tried. |
| Accessibility | Roles, labels and the editable field reach the system tree; tapping a row through it works. [ran] TalkBack itself not tried. |
| Size, memory, idle | APK 13 MB, or 24 MB with the emoji font. 76-78 MB PSS. No CPU use when idle. [ran] |
| Build | About 9 min clean release build, 3 jobs, on a machine at load 100. [ran] |

### What the app showed

All [app].

| Area | Result |
|---|---|
| Pairing | By link: it fills in the form and waits for "Pair". The token is in the app's folder only as Keystore ciphertext, and not in the log. Removing the machine revokes the phone there, deletes the token and ends the service. |
| Restart | Reconnects by itself after an update of the app, a restart of the daemon, `kill -9` and a swipe out of the recent apps. After `kill -9` Android starts the service again in 1 to 4 s. |
| Doze | Forced deep Doze, screen off, no battery exemption: a request was announced within 1 s, 25 s and about 3 min into Doze, with a ping every 60 s. |
| Notification | Allow reaches the agent without opening the app, also when the process had just been killed. Answered elsewhere, it is withdrawn. |
| Lock screen | Allow asks for the PIN first, and only then answers. With sensitive content hidden, the lock screen says only "An agent needs you". |
| Width of a notification | 278 of 411 dp are left for text. `Fits.java` measures the text with that to decide whether all of it can be seen. If not, only "Open" is offered. |
| Rotation, light mode, larger system font | Pass. A new font size applies the next time the app starts. |
| Scripts | Arabic, Hindi and emoji pass. |
| Size and memory | APK 28.5 MB, 10 MB of it the emoji font. 75 MB PSS with the window, 19 MB with only the service. |

Not tried: Tailscale itself, hours of Doze, Gboard, TalkBack, and how smooth it is. All need a phone.

Two traps in the service:

- It ends itself when there is no machine to listen to. After a restart it asked before the tokens had been read, stopped, and Android did not let it start again from the background. So `Link::start` names its machines before it returns.
- The buttons of Android's lower bar ignored the colour asked for and followed the night mode. Android had noted the right one, so this is probably the emulator image.

### Performance: not settled

- On the emulator a GPUI frame cost about 93-122 ms of CPU against 17-20 ms for the system Settings app. 82% of it was the emulator's GPU pipe and kernel, 11% our library. This cannot be carried over to a phone. [ran]
- Published in gpui-fast PRs #211 and #215 (closed, not merged), for a gpui-fast build and not this port: [source]

| Phone | Long list | Heavy list |
|---|---|---|
| Galaxy S24 | - | 2.6% of refreshes missed while dragging |
| Galaxy A50 (2019) | 12.5% dragging, 5.6% in a fling | 25% dragging |
| Huawei Y7 2019, GLES | 39-50 fps | 15 fps |

So a current phone is probably smooth and an old one is not. [inferred]

### Defects found

Numbers 1 and 3 to 7 were seen in the spike, 8 and 9 in the app.

| # | Defect | What to do |
|---|---|---|
| 1 | **Back, then reopen, crashes**: `must construct App on main thread`. Android made a new activity in the old process. gpui-mobile #121, fix in PR #127. | Override `onBackPressed` with `moveTaskToBack(true)`. Reopened twice without a crash. [ran] |
| 2 | The same crash is reported for a font size or language change (#121). [source] | Add `fontScale\|locale\|layoutDirection\|fontWeightAdjustment` to `configChanges`. A font size change then passed. [ran, app] |
| 3 | The keyboard covers the composer at `targetSdk 35`: the port never fills the `ime` inset. | `targetSdk 34`. [ran] That is fine for a sideloaded app, but Play wants newer targets, so port the inset code from PR #861. |
| 4 | After Back hides the keyboard, tapping the focused field does not show it again. [ran] | Take the focus from the field when the keyboard goes, which shows in the bottom inset. The next tap then brings both back. [app] |
| 5 | Most emoji are boxes: the system font uses a format the text engine cannot draw. | Ship the older bitmap `NotoColorEmoji.ttf` (10 MB). The port's repository has it and loads it from the assets. [ran, app] |
| 6 | Code is drawn in a proportional font. | Set `mono_font_family` to `"Droid Sans Mono"`, or ship hush's own font on all platforms, as the app does. [ran, app] |
| 7 | **Once, the app stopped receiving input for good** ("isn't responding") on a first start after install. Both threads were idle, so it was not just slow. Not seen in 10 further starts that were checked for it, 3 of them after a fresh install. Cause unknown. [ran] Not seen with the app, whose starts were not counted. | Watch for it on a phone. |
| 8 | A Back that closes the keyboard also arrives as Escape, so it left the page too. [app] | Ignore Escape as "back" while the keyboard is up. [app] |
| 9 | A new window reports light whatever Android says, and `cx.window_appearance()` always says dark. [app] | Set the window's appearance when it opens, and ask the window, not the app. Changes arrive correctly after that. [app] |

Arabic and Hindi need their fonts loaded by the app, because the port looks for file names that Android 15 does not have: `NotoNaskhArabicUI-Regular.ttf` and `NotoSansDevanagariUI-VF.ttf` from `/system/fonts`, with the port's `map_system_font`. [app]

In gpui-mobile `open_url` just logs, and the credential store lives in memory. So links and tokens go through our own few lines of JNI, with tokens in the Android Keystore. [source, app]

## Alternatives

| | Compose + UniFFI | Slint 1.19 | egui 0.38 | GPUI |
|---|---|---|---|---|
| Text input | Best: the platform's own | Best of the Rust toolkits: composition, native handles, menu | Weak; keyboard bugs open | Good enough, gaps above |
| Accessibility | Best | TalkBack merged Nov 2026, after 1.19.0 | Partial | Works, young |
| Smoothness | Known good | Good [inferred] | Redraws everything | Unproven |
| Second UI to write | All, in Kotlin | All, in its own language | All | Phone layouts only |
| Who has shipped it | Element X, Firefox (UniFFI) | Some | Few | Few |
| Main cost for one developer | Two UIs forever, Gradle, Kotlin | Two UIs forever; licence needs attribution | Poor typing | Fixing the port yourself |

All from source, docs and issue trackers; none of these were built here. Not considered further: Makepad and Xilem (Android text input still experimental), Dioxus native (experimental), Tauri (a WebView).

Compose is the safer choice for Android alone. GPUI wins here because hush's hard parts are the thread view, markdown, diffs and avatars, which already exist in GPUI and would otherwise be written and kept in step twice. A viewer also types less than a chat app does.

Switch to Compose if, on the real phone, any of these holds and a week of work does not fix it:

- Scrolling a long thread visibly stutters.
- Gboard loses or duplicates text.
- Defect 7 comes back.

## Network and Tailscale

- Tailscale on Android is a VPN service. Other apps use it without code. Android allows one VPN at a time, and the user can exclude apps from it. [source]
- tokio + tokio-tungstenite ran unchanged in the app, on its own thread, over plain `ws://`. [ran] It used the emulator's host address; Tailscale itself was not tested.
- Use the system resolver (`tokio::net`), which should honour MagicDNS. Resolvers that read `/etc/resolv.conf` will not work on Android. [inferred]
- hush uses plain `ws://` inside the tailnet. The spike set `usesCleartextTraffic="true"` in its manifest and it worked. [ran] Whether Rust sockets need that flag was not tested; keep it.
- **In the background the connection is lost.** Without a foreground service the socket closed within 20 s of pressing Home, and an approval sent then never arrived. So reconnect and resume by sequence number is the normal case. `hush-net` does this; call `Connection::wake()` when the app returns or the network changes. [ran]

## Approval notifications

| Sent while the app was | Without service | With foreground service |
|---|---|---|
| In the background | Not delivered | Delivered |
| In forced deep Doze, screen off | Not delivered | Delivered |

One valid run each, under a minute of Doze, app not on the battery allowlist, emulator. [ran] Hours on a phone, and makers that kill background apps, are untested.

What was needed, all of it built:

- A foreground service, started while the app is visible, that keeps the process and its Rust connection alive. Use the `specialUse` or `remoteMessaging` type; `dataSync` is limited to 6 hours a day. [source]
- `POST_NOTIFICATIONS` permission (Android 13+), and two channels: silent for "connected", high for approvals. [ran]
- Allow and Deny buttons that go to the service, which sends the answer through Rust without opening the app. [app]
- Offer the "ignore battery optimisation" setting. Play restricts asking for it; a sideloaded app can.
- Withdraw the notification when another device has answered.

Push through Google (FCM) would save battery but needs a Google project and sends data through Google. A self-hosted ntfy/UnifiedPush server on the tailnet is the middle way. Neither is needed at first. Either would only have to say "wake up", never carry the content. [inferred]

**Battery:** `hush-net` pings every 5 s and gives up after 15 s, on both ends. With the service running all day that keeps the phone's radio awake. [inferred] The client can change its own interval, but the daemon's is one setting for every client. The app therefore asks for one every 60 s, and checks the connection every 10 s only while it is on screen.

## Rules for the shared crates

Checked with `cargo check --target aarch64-linux-android` on a copy of today's repo: `hush-core`, `hush-protocol` and `hush-net` compile, the last also with `--no-default-features`, which is how the viewer should use it. `hush-core`, `hush-protocol` and `hush-avatar` also ran. [ran] `hush-app` compiles for Android too. [app]

Client crates (`hush-core`, `hush-protocol`, `hush-net`, `hush-avatar`):

1. **Never depend on** `hush-daemon`, `hush-harness`, `hush-store`, `hush-fleet` or `hush-sync`. They start processes, use Unix paths or bundle SQLite. If the phone needs a type from one, move the type to `hush-core`.
2. **No GPUI.** That is what keeps the Compose fallback open.
3. **No** `tokio` `process` or `signal`, OpenSSL/native-tls, `keyring`, `dirs`, `notify`, or resolvers other than the system's. If TLS is needed, use rustls with bundled roots.
4. **Take folders, tokens and names as arguments.** `hush_net::local` reads `HOME` and is for the desktop only. `HOME` is not useful on Android.
5. Do not own `main`, a global runtime or a logger. The host gives the tokio runtime. UI and network talk through channels or the `View` lock, as now.
6. Assume the process can vanish at any moment and that clocks jump. Keep "resume by sequence number" and unknown messages being ignored: phones update later than daemons.

UI code meant for both:

7. Put shared views (thread, markdown, diffs, avatars, fleet rows, theme) in a library crate, separate from the desktop shell. That library is `hush-app` itself: what only a Mac has is behind `cfg`, and `ui/touch.rs` says what differs under a finger. No split was needed.
8. Shared views use `gpui_kit::*` types, never `gpui_kit::application`, `gpui_kit::platform` or `open_window`. The phone cannot open a second window.
9. Nothing may be reachable only by hover, right click or shortcut. Touch targets at least 44 px. Layouts must work at 411 px wide.
10. Read safe-area insets from the window. Name fonts in one place and ship them.
11. Give every SVG a size. `hush-avatar` states only a `viewBox`, and GPUI then draws each avatar 4800 px wide: 24 of them took 0.8 to 2.2 GB. [ran] `hush-app` already handles this in `ui/avatar.rs`; the Android client must use that code.
12. Move `gpui`, `gpui-kit` and `gpui-mobile` together. All are pinned to exact versions, so the port sets the pace for desktop upgrades too.

## Risks

| Risk | Weight | Answer |
|---|---|---|
| Not smooth on the user's phone | High, untested | Measure on the phone |
| The port is abandoned, or lags behind gpui | Medium | Pin a rev; keep patches small; PR #861 could replace it |
| Typing is worse than native | Medium | Test Gboard first; the composer alone could be a native `EditText` |
| Phone maker kills the service | Medium | Battery setting; ntfy later |
| Defect 7 | Unknown | Watch on the phone |

## Next steps

1. Install the app on the real phone. Measure list and thread scrolling, type a long message with Gboard, and leave the service on overnight over Tailscale.
2. Before raising `targetSdk`, bring in the inset and keyboard code from PR #861 (defect 3 and keyboard context).

Recipe that worked: Rust 1.100.0 with `aarch64-linux-android`; NDK 29.0.14206865; `cargo ndk -t arm64-v8a -P 26 build --release`; a `cdylib` whose `android_main` calls `Application::with_platform(shared_platform)`; an activity extending the port's `GpuiInputActivity`; `gpui-kit` with `default-features = false, features = ["gpui-pre", "component", "assets", "syntect"]`; `gpui-mobile` with `features = ["clipboard"]`. Gradle is not needed: `javac`, `d8`, `aapt2`, `zipalign -P 16` and `apksigner` are enough. `scripts/android-apk.sh` does all of it, without `cargo ndk`.
