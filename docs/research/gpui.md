# GPUI guide for hush

Checked on 2026-12-25 on an M1 Pro with Rust 1.100.0. The examples refer to the original GPUI prototype as `spike/`.

Contents: [dependencies](#dependencies) · [build times](#toolchain-and-build-times) · [conventions](#conventions) · [app shell](#app-shell) · [theme](#theme) · [capabilities](#capabilities) · [background work](#tokio-and-websocket) · [seeing the UI](#seeing-the-ui) · [tests](#interaction-tests) · [pitfalls](#pitfalls)

## Dependencies

One crate. `gpui-kit` pins and re-exports matching versions of everything else, so do not add `gpui`, `gpui-component` or `gpui_platform` yourself.

| Path | Crate | Version |
|---|---|---|
| `gpui_kit::*` | gpui (Zed's official release) | 0.3.0 |
| `gpui_kit::platform` | gpui_platform (font-kit, x11, wayland, runtime shaders on) | 0.3.0 |
| `gpui_kit::component` | gpui-component | 1.1.0 |
| `gpui_kit::base` | gpui-base | 1.1.0 |
| `gpui_kit::assets` | icons | 1.1.0 |

```toml
[features]
# In-process driver: real window, scripted input + screenshots.
driver = ["gpui-kit/driver"]
# Offscreen screenshots and UI tests.
shots = ["gpui-kit/test-support"]

[dependencies]
gpui-kit = { version = "=1.1.0", features = ["syntect"] }
anyhow = "1"
futures = "0.3"
tokio = { version = "1", features = ["rt-multi-thread", "macros", "net", "sync", "time"] }
tokio-tungstenite = "0.30"
hush-avatar = { path = "vendor/hush-avatar" }

[dev-dependencies]
usvg = { version = "0.49", default-features = false } # avatar_cost only
serde_json = "1"
gpui-kit = { version = "=1.1.0", features = ["test-support"] }

[[example]]
name = "shots"
required-features = ["shots"]

[[example]]
name = "avatar_cost"
required-features = ["shots"]

[[test]]
name = "ui"
required-features = ["shots"]

[profile.dev]
debug = "line-tables-only"
split-debuginfo = "unpacked"

[profile.dev.package."*"]
opt-level = 2
debug = false

[profile.dev.build-override]
opt-level = 0
```

- In the hush workspace, `[profile.*]` belongs in the root `Cargo.toml`, `hush-avatar` is the real crate rather than the spike's `vendor/` copy, and `usvg` and the `avatar_cost` example are not needed.
- `tokio-tungstenite` as written speaks `ws://` only. `wss://` needs one of its TLS features.
- The default feature is called `gpui-pre` but selects the official gpui 0.3.0. `gpui-fast` shows up in `Cargo.lock` as an optional alternative and is not built.
- `syntect` adds highlighting for about 200 languages. Without it (or `tree-sitter-*` features) code blocks are plain.
- `driver` and `test-support` stay out of the default build. They are features so that shipping binaries do not carry them.
- Imports: `use gpui_kit::{prelude::*, *};` in UI modules, component types by name. Never glob-import in a test module (see pitfalls).
- Linux packages (Debian/Ubuntu): `gcc g++ clang make cmake pkg-config libfontconfig-dev libwayland-dev libxkbcommon-x11-dev libx11-xcb-dev libssl-dev libzstd-dev libvulkan1` and a Vulkan driver. Checked in a Debian 13 arm64 container (Rust 1.100.1, software Vulkan from `mesa-vulkan-drivers`): the app builds, all tests pass, and the offscreen screenshots match macOS. A real Wayland or X11 window has not been tried.

## Toolchain and build times

`rust-toolchain.toml` with `channel = "1.100.0"`. That is the minimum: 1.99.1 fails in `gpui-pre-macros` with E0658 (`trim_prefix_suffix`). Nightly is not needed.

| What | Time | Note |
|---|---|---|
| Clean build with tests, Linux container | 7m45s wall | 6 CPUs, dependencies at `opt-level = 0` |
| Clean dev build | 12m42s wall, 1218 s CPU | 6 jobs, on a machine already at load 75 to 150. Expect 4 to 5 min when idle (estimate from CPU time) |
| First `cargo check` | 2m13s | separate artifacts from `build` |
| Touch one app file, `cargo build` | 3.5 s | includes linking; load was about 90 |
| Touch one app file, `cargo check` | 2.5 s | |
| Switching `--features shots` on for the first time | 3m23s | feature changes rebuild gpui once, then both variants stay cached |

`debug = "line-tables-only"` plus `split-debuginfo = "unpacked"` keep linking short, and `opt-level = 2` for dependencies keeps scrolling smooth in dev builds. The `target` dir is about 3.2 GB. The dev binary is 51 MB.

## Conventions

- One module or crate per feature, holding its state and its view together. No global `views/` and `models/` folders.
- Something with state, subscriptions or tasks is an `Entity<T>` implementing `Render`. A pure function of its inputs is a `#[derive(IntoElement)]` struct implementing `RenderOnce`.
- Create entities in constructors, never in `render`.
- Keep every `Subscription` and `Task` in a field. Dropping one cancels it, silently.
- Children report up with `cx.emit` and an `EventEmitter<E>`; parents call down with `entity.update`.
- Element ids come from domain ids (`("session", id)`), never from list position, because they key scroll, hover and animation state.
- Colours come from `cx.theme()` or `cx.hush()`. No hex values in views.
- Sizes use the rem helpers (`gap_2`, `text_sm`, `h_16`); `px(..)` only for fixed chrome.
- Give any element a test or the driver must find an `.id(..)`. Kit controls register themselves; your own elements also need `.test_support()`.
- After changing state call `cx.notify()`. It dirties that view and its ancestors.

## App shell

`main.rs`:

```rust
use gpui_kit::prelude::*;
use gpui_spike::{bridge, shell};

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets) // without it every icon is blank
        .run(|cx| {
            gpui_spike::init(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let url = bridge::spawn_demo_server();
            let options = shell::window_options(cx);
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| shell::Shell::new(Some(url), window, cx))
            })
            .detach_and_log_err(cx); // dropping this task cancels the window
            cx.activate(true);
        });
}
```

`init` is shared by the app, screenshots and tests, so all three see the same thing (`spike/src/lib.rs`):

```rust
actions!(
    hush,
    [NewSession, ToggleTheme, FocusComposer, OpenConfirm, Quit]
);

/// `secondary` is cmd on macOS and ctrl elsewhere. Only `KeyBinding::load`
/// resolves it; `KeyBinding::new("secondary-n", ..)` panics.
fn bind(keys: &str, action: impl Action, context: Option<&str>, cx: &App) -> KeyBinding {
    let context =
        context.map(|c| KeyBindingContextPredicate::parse(c).expect("valid context").into());
    KeyBinding::load(keys, Box::new(action), context, false, None, cx).expect("valid keystroke")
}

/// Everything that must run once, before the first window. Shared by `main`,
/// the screenshot example and the tests so all three see the same app.
pub fn init(cx: &mut App) {
    gpui_kit::init(cx); // first: installs component globals and key bindings
    theme::init(cx);
    let bindings = [
        bind("secondary-n", NewSession, Some("Shell"), cx),
        bind("secondary-shift-l", ToggleTheme, Some("Shell"), cx),
        bind("secondary-l", FocusComposer, Some("Shell"), cx),
        bind("secondary-q", Quit, None, cx),
    ];
    cx.bind_keys(bindings);
    cx.on_action(|_: &Quit, cx| cx.quit());
}
```

An action only reaches handlers on the focus path. Put `.key_context("Shell")` and `.on_action(cx.listener(..))` on the root element, and focus something in the constructor.

### Titlebar and traffic lights

```rust
pub fn window_options(cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(1280.), px(800.)), cx)),
        window_min_size: Some(size(px(900.), px(560.))),
        // Transparent titlebar, positioned traffic lights, app-owned dragging.
        ..TitleBar::window_options()
    }
}
```

`TitleBar::new().child(..)` as the first child of the root draws the bar, leaves room for the traffic lights and handles dragging and double click. On Linux it draws its own window controls.

### Three resizable panes, with cached views

`spike/src/shell.rs`. The `pane` helper is what lets the core grid tick without re-rendering its siblings:

```rust
impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A cached view skips render, layout and paint until it is notified.
        // Without it any dirty view re-renders every view in the window. The
        // cached box must be definite. Screen readers lose replayed nodes.
        let a11y = window.is_a11y_active();
        let pane = |view: AnyView| {
            if a11y {
                view.into_any_element()
            } else {
                view.cached(StyleRefinement::default().size_full()).into_any_element()
            }
        };
        let theme = cx.theme();
        let connected = self.connection.as_ref().is_some_and(|c| c.read(cx).connected);

        v_flex()
            .key_context("Shell")
            .on_action(cx.listener(Self::toggle_theme))
            .on_action(cx.listener(Self::new_session))
            .on_action(cx.listener(Self::focus_composer))
            .on_action(cx.listener(Self::open_confirm))
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                TitleBar::new().child(
                    h_flex()
                        .w_full()
                        .pr_2()
                        .justify_between()
                        .child(format!("hush / session {}", self.session))
                        .child(
                            h_flex()
                                .gap_2()
                                .text_sm()
                                .child(if connected { "connected" } else { "offline" })
                                .child(
                                    Button::new("theme")
                                        .ghost()
                                        .small()
                                        .icon(IconName::Moon)
                                        .tooltip_with_action("Toggle theme", &ToggleTheme, Some("Shell"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.toggle_theme(&ToggleTheme, window, cx)
                                        })),
                                ),
                        ),
                ),
            )
            .child(
                // min_h_0 lets the panes shrink so the lists inside scroll.
                div().flex_1().min_h_0().child(
                    h_resizable("panes")
                        .child(
                            resizable_panel()
                                .size(px(240.))
                                .size_range(px(180.)..px(400.))
                                .fixed() // keeps its width when the window resizes
                                .child(pane(self.sidebar.clone().into())),
                        )
                        .child(
                            resizable_panel().child(
                                v_flex()
                                    .size_full()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_h_0()
                                            .child(pane(self.transcript.clone().into())),
                                    )
                                    // Content-sized (auto-grow), so not cached.
                                    .child(self.composer.clone()),
                            ),
                        )
                        .child(
                            resizable_panel()
                                .size(px(320.))
                                .size_range(px(260.)..px(520.))
                                .fixed()
                                .child(
                                    v_flex()
                                        .size_full()
                                        .child(
                                            TabBar::new("inspector")
                                                .underline()
                                                .px_4()
                                                .selected_index(self.tab)
                                                .on_click(cx.listener(|this, ix, _, cx| {
                                                    this.tab = *ix;
                                                    cx.notify();
                                                }))
                                                .children(
                                                    ["System", "Usage", "Controls"]
                                                        .map(|label| Tab::new().label(label)),
                                                ),
                                        )
                                        .child(div().flex_1().min_h_0().p_4().child(
                                            match self.tab {
                                                0 => pane(self.cores.clone().into()),
                                                1 => self.usage.clone().into_any_element(),
                                                _ => self.controls.clone().into_any_element(),
                                            },
                                        )),
                                ),
                        ),
                ),
            )
    }
}
```

A dirty view re-renders the whole window unless its siblings are `.cached(..)`. Measured in `spike/tests/ui.rs`: over 12 grid ticks the grid rendered 12 times and the cached sidebar 0 times. The same sidebar uncached rendered at least 12 times. A cached view must have a definite size, so content-sized panes like the composer are not cached.

## Theme

Decided: dark by default on Catppuccin Mocha, with Latte as the light mode. Both are in `spike/assets/themes/hush.json`, installed and checked in screenshots.

### Installing it

```rust
pub fn init(cx: &mut App) {
    // The name used in styles is the family stored in the file, not the filename.
    cx.text_system()
        .add_fonts(vec![
            Cow::Borrowed(include_bytes!("../assets/fonts/Inter-Regular.ttf").as_slice()),
            Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf").as_slice()),
        ])
        .expect("embedded fonts load");

    let registry = ThemeRegistry::global_mut(cx);
    registry
        .load_themes_from_str(include_str!("../assets/themes/hush.json"))
        .expect("hush.json parses");
    let light = registry.themes()["Hush Latte"].clone();
    let dark = registry.themes()["Hush Mocha"].clone();

    // Register one theme per mode, then load the default mode's.
    let theme = Theme::global_mut(cx);
    theme.light_theme = light;
    theme.dark_theme = dark;
    Theme::change(ThemeMode::Dark, None, cx); // refreshes every window
}
```

`gpui_kit::init(cx)` must run first. Loading a file into the registry changes nothing on screen: the config has to be put in `light_theme` or `dark_theme`, and `Theme::change` then loads the one for that mode.

### Changing it at runtime

```rust
/// Switch to any other loaded theme by name. It also becomes the theme that
/// `Theme::change` uses for its mode.
pub fn install(name: &str, cx: &mut App) {
    if let Some(config) = ThemeRegistry::global(cx).themes().get(name).cloned() {
        Theme::update(cx, |theme| theme.apply_config(&config));
    }
}

/// For a "match system" setting: apply the system mode now and on every change.
/// Keep the subscription for as long as the setting is on.
pub fn follow_system(window: &mut Window, cx: &mut App) -> Subscription {
    Theme::sync_system_appearance(Some(window), cx);
    window.observe_window_appearance(|window, cx| {
        Theme::sync_system_appearance(Some(window), cx);
    })
}
```

- `Theme::change(mode, None, cx)` switches light and dark. `Theme::update(cx, |t| ..)` edits anything else. Both refresh every window, cached views included.
- Do not write through `Theme::global_mut` once a window is open: the scrollbar and resize handles keep a second copy that only `change` and `update` refresh.
- Views follow by reading `cx.theme()` in `render`. A view that stores a colour in a field goes stale. If you must, `cx.observe_global::<Theme>(..)` and recompute.

### Colours the kit has no name for

```rust
/// Tokens the component theme has no role for. One value per mode.
#[derive(Clone, Copy)]
pub struct HushTokens {
    pub running: Hsla,
    pub waiting: Hsla,
    pub idle: Hsla,
    /// Low, mid and high load.
    pub load: [Hsla; 3],
}

impl HushTokens {
    fn for_mode(mode: ThemeMode) -> Self {
        let c = |hex: u32| Hsla::from(rgb(hex));
        if mode.is_dark() {
            // Catppuccin Mocha: green, yellow, overlay0; surface1 -> green -> red.
            Self {
                running: c(0xa6e3a1),
                waiting: c(0xf9e2af),
                idle: c(0x6c7086),
                load: [c(0x45475a), c(0xa6e3a1), c(0xf38ba8)],
            }
        } else {
            // Catppuccin Latte, same roles.
            Self {
                running: c(0x40a02b),
                waiting: c(0xdf8e1d),
                idle: c(0x9ca0b0),
                load: [c(0xbcc0cc), c(0x40a02b), c(0xd20f39)],
            }
        }
    }
}

/// `cx.hush()` beside the kit's `cx.theme()`. Derived from the current mode
/// rather than stored, so nothing that calls `Theme::change` (the driver's
/// `appearance`, system sync) can leave it on the old mode.
pub trait ActiveHush {
    fn hush(&self) -> HushTokens;
}

impl ActiveHush for App {
    fn hush(&self) -> HushTokens {
        HushTokens::for_mode(self.theme().mode)
    }
}
```

### Tokens to set

The kit knows 141 colour keys. These 13 have no fallback, so leaving one out lets the kit's own dark theme show through: `background`, `foreground`, `border`, `muted.background`, `primary.background`, `secondary.background`, `overlay`, and `base.red`, `.green`, `.blue`, `.magenta`, `.yellow`, `.cyan`.

The file below sets 50 keys: those 13 plus the ones whose derived value is wrong for a pastel dark theme. The worst offenders:

- `primary.foreground` falls back to `foreground`, which is light text on pastel mauve. Set it to crust. The `danger`, `success`, `warning` and `info` foregrounds then follow it.
- `scrollbar.background` falls back to an opaque `background` and paints a 16 px strip over content.
- `popover.background` falls back to `background`, so menus do not stand out.
- `border` must differ from `muted.background`: Markdown tables draw one on the other, and at equal values the rows run together.
- `highlight` has no fallback at all. Without it the previous mode's syntax colours stay.

```json
{
  "name": "Hush Mocha", "mode": "dark", "font.family": "Inter Variable", "font.size": 14,
  "mono_font.family": "JetBrains Mono", "mono_font.size": 12, "radius": 6, "radius.lg": 10,
  "shadow": true,
  "colors": {
    "background": "#1e1e2e", "foreground": "#cdd6f4", "border": "#45475a",
    "muted.background": "#313244", "primary.background": "#cba6f7", "secondary.background": "#313244",
    "overlay": "#11111b99", "base.red": "#f38ba8", "base.green": "#a6e3a1", "base.blue": "#89b4fa",
    "base.magenta": "#cba6f7", "base.yellow": "#f9e2af", "base.cyan": "#89dceb",
    "primary.foreground": "#11111b", "muted.foreground": "#a6adc8", "input.border": "#45475a",
    "ring": "#b4befe", "caret": "#f5e0dc", "link": "#89b4fa", "selection.background": "#9399b240",
    "accent.background": "#45475a", "popover.background": "#313244", "sidebar.background": "#181825",
    "sidebar.border": "#313244", "title_bar.background": "#181825", "title_bar.border": "#313244",
    "list.active.background": "#cba6f729", "list.active.border": "#cba6f7",
    "list.hover.background": "#31324480", "list.highlight.foreground": "#89b4fa",
    "tab.foreground": "#a6adc8", "tab_bar.segmented.background": "#181825",
    "table.head.background": "#181825", "scrollbar.background": "#00000000",
    "scrollbar.thumb.background": "#585b70", "scrollbar.thumb.hover.background": "#6c7086",
    "slider.thumb.background": "#cdd6f4", "switch.background": "#45475a",
    "switch.thumb.background": "#cdd6f4", "danger.background": "#f38ba8",
    "warning.background": "#f9e2af", "success.background": "#a6e3a1", "info.background": "#74c7ec",
    "chart.1": "#cba6f7", "chart.2": "#89b4fa", "chart.3": "#94e2d5", "chart.4": "#fab387",
    "chart.5": "#f5c2e7", "drag.border": "#cba6f7", "window.border": "#313244"
  },
  "highlight": {
    "editor.background": "#181825", "editor.foreground": "#cdd6f4",
    "editor.active_line.background": "#31324480", "editor.line_number": "#6c7086",
    "editor.active_line_number": "#b4befe", "editor.invisible": "#585b70",
    "syntax": {
      "attribute": {"color": "#f9e2af"}, "boolean": {"color": "#fab387"},
      "comment": {"color": "#9399b2", "font_style": "italic"},
      "comment_doc": {"color": "#9399b2", "font_style": "italic"}, "constant": {"color": "#fab387"},
      "constructor": {"color": "#74c7ec"}, "embedded": {"color": "#cdd6f4"},
      "emphasis": {"font_style": "italic"}, "emphasis.strong": {"font_weight": 700},
      "enum": {"color": "#94e2d5"}, "function": {"color": "#89b4fa"}, "keyword": {"color": "#cba6f7"},
      "label": {"color": "#74c7ec"}, "link_text": {"color": "#89b4fa"},
      "link_uri": {"color": "#f5e0dc", "font_style": "italic"}, "number": {"color": "#fab387"},
      "operator": {"color": "#89dceb"}, "preproc": {"color": "#f5c2e7"}, "property": {"color": "#b4befe"},
      "punctuation": {"color": "#9399b2"}, "punctuation.bracket": {"color": "#9399b2"},
      "punctuation.delimiter": {"color": "#9399b2"}, "punctuation.list_marker": {"color": "#94e2d5"},
      "punctuation.special": {"color": "#f5c2e7"}, "string": {"color": "#a6e3a1"},
      "string.escape": {"color": "#f5c2e7"}, "string.regex": {"color": "#f5c2e7"},
      "string.special": {"color": "#f2cdcd"}, "string.special.symbol": {"color": "#f2cdcd"},
      "tag": {"color": "#89b4fa"}, "tag.doctype": {"color": "#cba6f7"},
      "text.code.span": {"color": "#a6e3a1"}, "text.literal": {"color": "#a6e3a1"},
      "title": {"color": "#cba6f7", "font_weight": 600}, "type": {"color": "#f9e2af"},
      "variable": {"color": "#cdd6f4"}, "variable.special": {"color": "#f38ba8"},
      "variant": {"color": "#94e2d5"}
    }
  }
}
```

Wrap it as `{"name": "Hush", "themes": [ .. ]}`. Latte has the same keys:

<details><summary>Hush Latte</summary>

```json
{
  "name": "Hush Latte", "mode": "light", "font.family": "Inter Variable", "font.size": 14,
  "mono_font.family": "JetBrains Mono", "mono_font.size": 12, "radius": 6, "radius.lg": 10,
  "shadow": true,
  "colors": {
    "background": "#eff1f5", "foreground": "#4c4f69", "border": "#ccd0da",
    "muted.background": "#e6e9ef", "primary.background": "#8839ef", "secondary.background": "#ccd0da",
    "overlay": "#4c4f6966", "base.red": "#d20f39", "base.green": "#40a02b", "base.blue": "#1e66f5",
    "base.magenta": "#8839ef", "base.yellow": "#df8e1d", "base.cyan": "#04a5e5",
    "primary.foreground": "#eff1f5", "muted.foreground": "#6c6f85", "input.border": "#bcc0cc",
    "ring": "#7287fd", "caret": "#dc8a78", "link": "#1e66f5", "selection.background": "#7c7f9340",
    "accent.background": "#ccd0da", "popover.background": "#eff1f5", "sidebar.background": "#e6e9ef",
    "sidebar.border": "#ccd0da", "title_bar.background": "#e6e9ef", "title_bar.border": "#ccd0da",
    "list.active.background": "#8839ef29", "list.active.border": "#8839ef",
    "list.hover.background": "#ccd0da80", "list.highlight.foreground": "#1e66f5",
    "tab.foreground": "#6c6f85", "tab_bar.segmented.background": "#e6e9ef",
    "table.head.background": "#e6e9ef", "scrollbar.background": "#00000000",
    "scrollbar.thumb.background": "#acb0be", "scrollbar.thumb.hover.background": "#9ca0b0",
    "slider.thumb.background": "#eff1f5", "switch.background": "#acb0be",
    "switch.thumb.background": "#eff1f5", "danger.background": "#d20f39",
    "warning.background": "#fe640b", "success.background": "#40a02b", "info.background": "#209fb5",
    "chart.1": "#8839ef", "chart.2": "#1e66f5", "chart.3": "#179299", "chart.4": "#fe640b",
    "chart.5": "#ea76cb", "drag.border": "#8839ef", "window.border": "#ccd0da"
  },
  "highlight": {
    "editor.background": "#e6e9ef", "editor.foreground": "#4c4f69",
    "editor.active_line.background": "#ccd0da80", "editor.line_number": "#9ca0b0",
    "editor.active_line_number": "#7287fd", "editor.invisible": "#acb0be",
    "syntax": {
      "attribute": {"color": "#df8e1d"}, "boolean": {"color": "#fe640b"},
      "comment": {"color": "#7c7f93", "font_style": "italic"},
      "comment_doc": {"color": "#7c7f93", "font_style": "italic"}, "constant": {"color": "#fe640b"},
      "constructor": {"color": "#209fb5"}, "embedded": {"color": "#4c4f69"},
      "emphasis": {"font_style": "italic"}, "emphasis.strong": {"font_weight": 700},
      "enum": {"color": "#179299"}, "function": {"color": "#1e66f5"}, "keyword": {"color": "#8839ef"},
      "label": {"color": "#209fb5"}, "link_text": {"color": "#1e66f5"},
      "link_uri": {"color": "#dc8a78", "font_style": "italic"}, "number": {"color": "#fe640b"},
      "operator": {"color": "#04a5e5"}, "preproc": {"color": "#ea76cb"}, "property": {"color": "#7287fd"},
      "punctuation": {"color": "#7c7f93"}, "punctuation.bracket": {"color": "#7c7f93"},
      "punctuation.delimiter": {"color": "#7c7f93"}, "punctuation.list_marker": {"color": "#179299"},
      "punctuation.special": {"color": "#ea76cb"}, "string": {"color": "#40a02b"},
      "string.escape": {"color": "#ea76cb"}, "string.regex": {"color": "#ea76cb"},
      "string.special": {"color": "#dd7878"}, "string.special.symbol": {"color": "#dd7878"},
      "tag": {"color": "#1e66f5"}, "tag.doctype": {"color": "#8839ef"},
      "text.code.span": {"color": "#40a02b"}, "text.literal": {"color": "#40a02b"},
      "title": {"color": "#8839ef", "font_weight": 600}, "type": {"color": "#df8e1d"},
      "variable": {"color": "#4c4f69"}, "variable.special": {"color": "#d20f39"},
      "variant": {"color": "#179299"}
    }
  }
}
```

</details>

Keys left to their derived values (the spike does not show every one of them): `accent.foreground`, `accordion.background`, `button.background`, `button.active.background`, `button.foreground`, `button.hover.background`, `button.danger.background`, `button.danger.active.background`, `button.danger.foreground`, `button.danger.hover.background`, `button.info.background`, `button.info.active.background`, `button.info.foreground`, `button.info.hover.background`, `button.primary.background`, `button.primary.active.background`, `button.primary.foreground`, `button.primary.hover.background`, `button.secondary.background`, `button.secondary.active.background`, `button.secondary.foreground`, `button.secondary.hover.background`, `button.success.background`, `button.success.active.background`, `button.success.foreground`, `button.success.hover.background`, `button.warning.background`, `button.warning.active.background`, `button.warning.foreground`, `button.warning.hover.background`, `group_box.background`, `group_box.foreground`, `group_box.title.foreground`, `chart.bullish`, `chart.bearish`, `chart.grid`, `danger.active.background`, `danger.foreground`, `danger.hover.background`, `description_list.label.background`, `description_list.label.foreground`, `drop_target.background`, `info.active.background`, `info.foreground`, `info.hover.background`, `link.active`, `link.hover`, `list.background`, `list.even.background`, `list.head.background`, `popover.foreground`, `primary.active.background`, `primary.hover.background`, `progress.bar.background`, `secondary.active.background`, `secondary.foreground`, `secondary.hover.background`, `sidebar.accent.background`, `sidebar.accent.foreground`, `sidebar.foreground`, `sidebar.primary.background`, `sidebar.primary.foreground`, `skeleton.background`, `slider.background`, `success.foreground`, `success.hover.background`, `success.active.background`, `tab.background`, `tab.active.background`, `tab.active.foreground`, `tab_bar.background`, `table.background`, `table.active.background`, `table.active.border`, `table.even.background`, `table.head.foreground`, `table.foot.background`, `table.foot.foreground`, `table.hover.background`, `table.row.border`, `status_bar.background`, `status_bar.border`, `warning.active.background`, `warning.hover.background`, `warning.foreground`, `base.blue.light`, `base.cyan.light`, `base.green.light`, `base.magenta.light`, `base.red.light`, `base.yellow.light`.

Colours take `#rrggbb` or `#rrggbbaa`. `list.active.background` and `table.active.background` are capped at 20% opacity.

**Unknown keys and bad colours are ignored silently.** Two found this way: the key is `comment_doc`, not the `comment.doc` that the kit's own theme uses, and the `highlight` status keys (`error`, `warning`, ..) do nothing with only the `syntect` feature on. Keep this test next to the theme file (needs `serde_json`):

```rust
/// Unknown keys and unparsable colours are ignored without a word, so a
/// typo shows up as a wrong colour. Round-trip the file to catch both.
#[test]
fn theme_file_has_no_unknown_keys() {
    fn missing(want: &Value, got: &Value, path: &str, out: &mut Vec<String>) {
        if let Value::Object(want) = want {
            for (key, value) in want {
                match got.get(key) {
                    Some(got) if !got.is_null() => {
                        missing(value, got, &format!("{path}/{key}"), out)
                    }
                    _ => out.push(format!("{path}/{key}")),
                }
            }
        } else if let Value::Array(want) = want {
            for (ix, value) in want.iter().enumerate() {
                missing(value, &got[ix], &format!("{path}/{ix}"), out);
            }
        }
    }
    let file = include_str!("../assets/themes/hush.json");
    let want: Value = serde_json::from_str(file).unwrap();
    let parsed: ThemeSet = serde_json::from_str(file).unwrap();
    let got = serde_json::to_value(&parsed).unwrap();
    let mut unknown = Vec::new();
    missing(&want, &got, "", &mut unknown);
    assert!(unknown.is_empty(), "unknown theme keys: {unknown:#?}");
}
```

## Capabilities

### Session list with selection

`List` is virtualised, keyboard-navigable, and every row must have the same height (`spike/src/sidebar.rs`).

```rust
impl ListDelegate for SessionList {
    type Item = ListItem;

    fn items_count(&self, _section: usize, _: &App) -> usize {
        self.sessions.len()
    }

    // Every row must have the same height.
    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let session = self.sessions.get(ix.row)?;
        let hush = cx.hush();
        let badge = match session.status {
            Status::Running => hush.running,
            Status::Waiting => hush.waiting,
            Status::Idle => hush.idle,
        };
        Some(
            ListItem::new(("session", session.id))
                .selected(self.selected == Some(ix))
                .child(
                    h_flex()
                        .gap_3()
                        .py_1()
                        .child(AgentAvatar {
                            image: session.avatar.clone(),
                            size: px(28.),
                            badge,
                        })
                        .child(
                            v_flex().min_w_0().child(session.title.clone()).child(
                                div()
                                    .text_xs()
                                    .truncate()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("~/code/hush"),
                            ),
                        ),
                ),
        )
    }

    fn set_selected_index(
        &mut self,
        ix: Option<IndexPath>,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) {
        self.selected = ix;
        cx.notify();
    }
}

impl Sidebar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let delegate = SessionList {
            sessions: (0..40).map(Session::new).collect(),
            selected: None,
        };
        let list = cx.new(|cx| {
            let mut list = ListState::new(delegate, window, cx);
            list.set_selected_index(Some(IndexPath::new(0)), window, cx);
            list
        });
        // Select: arrow keys moved. Confirm: click or Enter.
        let _subscription = cx.subscribe(&list, |_, list, event, cx| {
            if let ListEvent::Confirm(ix) | ListEvent::Select(ix) = event
                && let Some(session) = list.read(cx).delegate().sessions.get(ix.row)
            {
                cx.emit(Selected(session.id));
            }
        });
        Self { list, renders: 0, _subscription }
    }
}
```

Render it with `List::new(&self.list)` inside a sized box.

### Transcript: virtualised, variable height, anchored to the bottom, streaming

`MessageScroller` measures only visible rows and follows the tail until the reader scrolls up. Tested with 5,000 rows (`spike/src/transcript.rs`).

```rust
/// The one row still growing. It owns a parser so appends are incremental.
struct Streaming {
    text: Entity<TextViewState>,
    _observe: Subscription,
}

pub struct Transcript {
    items: Vec<Item>,
    streaming: Option<Streaming>,
    pub scroller: Entity<MessageScrollerState>,
    pub renders: usize,
    _observe: Subscription,
}

impl Transcript {
    pub fn new(count: u64, cx: &mut Context<Self>) -> Self {
        let items: Vec<_> = (0..count).map(sample).collect();
        // New states follow the tail; Bottom also anchors short transcripts.
        let scroller = cx.new(|cx| {
            MessageScrollerState::new(items.len(), cx)
                .with_alignment(ListAlignment::Bottom)
                .with_uniform_item_height(px(120.)) // scrollbar estimate for unmeasured rows
        });
        let _observe = cx.observe(&scroller, |_, _, cx| cx.notify());
        Self {
            items,
            streaming: None,
            scroller,
            renders: 0,
            _observe,
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn last_text(&self) -> SharedString {
        self.items.last().map(|i| i.body.clone()).unwrap_or_default()
    }

    pub fn push(&mut self, role: Role, body: impl Into<SharedString>, cx: &mut Context<Self>) {
        let id = self.items.len() as u64;
        self.items.push(Item { id, role, body: body.into() });
        // Data and list count must change together.
        self.scroller.update(cx, |s, cx| s.append(1, cx));
        cx.notify();
    }

    pub fn start_stream(&mut self, cx: &mut Context<Self>) {
        self.finish_stream(cx);
        let text = cx.new(|cx| TextViewState::markdown("", cx));
        // Appends parse in the background; the state notifies when the new
        // layout is ready, and only then has the row's height changed.
        let _observe = cx.observe(&text, |this, _, cx| this.remeasure_last(cx));
        self.push(Role::Agent, "", cx);
        self.streaming = Some(Streaming { text, _observe });
    }

    pub fn push_delta(&mut self, delta: &str, cx: &mut Context<Self>) {
        if self.streaming.is_none() {
            self.start_stream(cx);
        }
        let Some(streaming) = &self.streaming else { return };
        streaming.text.update(cx, |text, cx| text.push_str(delta, cx));
        if let Some(last) = self.items.last_mut() {
            last.body = format!("{}{delta}", last.body).into();
        }
    }

    /// Hand the finished text back to the plain, virtualised row path.
    pub fn finish_stream(&mut self, cx: &mut Context<Self>) {
        if self.streaming.take().is_some() {
            self.remeasure_last(cx);
        }
    }

    fn remeasure_last(&mut self, cx: &mut Context<Self>) {
        let n = self.items.len();
        self.scroller
            .update(cx, |s, cx| s.remeasure_items(n - 1..n, cx));
        cx.notify();
    }

    fn render_row(&self, ix: usize, cx: &App) -> AnyElement {
        let Some(item) = self.items.get(ix) else {
            return div().into_any_element();
        };
        let live = self.streaming.as_ref().filter(|_| ix + 1 == self.items.len());
        let body = match live {
            Some(streaming) => TextView::new(&streaming.text).stream_fade(true),
            None => TextView::markdown(("body", item.id), item.body.clone()),
        };
        let theme = cx.theme();
        let (name, color) = match item.role {
            Role::User => ("You", theme.muted_foreground),
            Role::Agent => ("Agent", cx.hush().running),
        };
        v_flex()
            .id(("row", item.id))
            .w_full()
            .min_w_0() // lets long code lines shrink instead of widening the row
            .gap_1()
            .child(
                h_flex()
                    .gap_2()
                    .text_xs()
                    .text_color(color)
                    .child(name)
                    .child(format!("#{}", item.id)),
            )
            .child(body.selectable(true))
            .into_any_element()
    }
}

impl Render for Transcript {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        // Rows run during layout, after this entity's lease ends, so reading
        // the entity back is fine and avoids cloning 5,000 items per frame.
        let this = cx.entity();
        // Kit controls register themselves for tests; your own elements opt in.
        div().id("transcript-pane").test_support().size_full().min_h_0().child(
            MessageScroller::new("transcript", self.scroller.clone(), move |ix, _, cx| {
                this.read(cx).render_row(ix, cx)
            })
            .size_full()
            .with_row_style(StyleRefinement::default().pb_5()),
        )
    }
}
```

### Markdown and code blocks

`TextView::markdown(id, text)` renders headings, lists, tables, links and highlighted code. It parses in the background and caches by id. For text that grows, use a `TextViewState` with `push_str` as above instead of handing over the whole string each time. `.selectable(true)` turns on selection.

### Composer: Enter sends, Shift+Enter breaks the line

```rust
impl Composer {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 8)
                .submit_on_enter(true) // Shift+Enter still inserts a newline
                .placeholder("Message the agent")
        });
        let _subscription = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            match event {
                // Emitted for Shift+Enter too, after the newline went in.
                InputEvent::PressEnter { shift: false, .. } => this.submit(window, cx),
                InputEvent::Change => cx.notify(), // refresh the button state
                _ => {}
            }
        });
        Self { input, _subscription }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value();
        if text.trim().is_empty() {
            return;
        }
        self.input.update(cx, |input, cx| input.set_value("", window, cx));
        cx.emit(Submit(text));
    }
}
```

Render with `Textarea::new(&self.input)`. `auto_grow(1, 8)` grows from one to eight lines, then scrolls.

### Select, popover, menu, tooltip, dialog, toast

`gpui_kit::open_window` mounts the layer that draws these. A window opened another way shows no dialogs or toasts. Full view in `spike/src/overlays.rs`.

```rust
let model = cx.new(|cx| {
    SelectState::new(
        vec!["opus", "sonnet", "haiku"],
        Some(IndexPath::new(0)),
        window,
        cx,
    )
});
let _subscription = cx.subscribe(&model, |this, _, event, cx| {
    let SelectEvent::Confirm(value) = event;
    this.chosen = value.unwrap_or("none").into();
    cx.notify();
});

pub fn toast(window: &mut Window, cx: &mut App) {
    window.push_notification(
        Notification::success("Session archived.")
            .title("Done")
            .autohide(true), // 5 s; errors should use autohide(false)
        cx,
    );
}

/// The builder can run many times while open: no `cx.new` inside it.
pub fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let this = cx.weak_entity();
    window.open_alert_dialog(cx, move |alert, _, _| {
        let this = this.clone();
        alert
            .title("Stop this agent?")
            .description("Its worktree stays on disk.")
            .confirm() // adds the cancel button
            .ok_text("Stop")
            .ok_variant(ButtonVariant::Danger)
            .on_ok(move |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.confirmed += 1;
                    cx.notify();
                });
                Controls::toast(window, cx);
                true // close the dialog
            })
    });
}

impl Render for Controls {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let this = cx.entity();
        v_flex()
            .size_full()
            .gap_4()
            // Select fills its parent: give it a content-sized box in a column.
            .child(div().w_full().child(Select::new(&self.model).placeholder("Model")))
            .child(div().text_color(muted).child(format!("model: {}", self.chosen)))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Popover::new("details")
                            .anchor(Anchor::TopLeft) // the popover's corner: opens below
                            .trigger(Button::new("details-trigger").outline().label("Popover"))
                            .content(|_, _, _| {
                                v_flex().w_56().gap_1().child("Branch").child("main, 3 ahead")
                            }),
                    )
                    .child(
                        Button::new("more")
                            .outline()
                            .icon(IconName::Ellipsis)
                            .tooltip("More actions")
                            .dropdown_menu(move |menu, window, _| {
                                menu.menu("New session", Box::new(NewSession)) // shows its key
                                    .menu("Toggle theme", Box::new(ToggleTheme))
                                    .separator()
                                    .item(PopupMenuItem::new("Stop agent").danger().on_click(
                                        window.listener_for(&this, |this, _, window, cx| {
                                            this.confirm(window, cx)
                                        }),
                                    ))
                            }),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("open-dialog")
                            .danger()
                            .label("Dialog")
                            .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx))),
                    )
                    .child(
                        Button::new("open-toast")
                            .label("Toast")
                            .on_click(|_, window, cx| Controls::toast(window, cx)),
                    ),
            )
            .child(
                div()
                    .id("hover-target") // .tooltip and .context_menu need an id
                    .p_3()
                    .rounded(cx.theme().radius)
                    .bg(cx.theme().muted)
                    .child("Hover or right-click me")
                    .tooltip(|window, cx| Tooltip::new("Plain element tooltip").build(window, cx))
                    .context_menu(|menu, _, _| menu.menu("Stop agent", Box::new(OpenConfirm))),
            )
            .child(h_flex().gap_3().children(
                self.mascots.iter().map(|m| img(m.clone()).size(px(72.)).rounded_full()),
            ))
    }
}
```

### Tabs

See `TabBar::new("inspector")` in the shell above. The bar holds no state: you own the selected index and match on it for the content.

### Core grid: 200 cells, twice a second

One entity, one `canvas`, one `paint_quad` per cell, so layout sees a single element (`spike/src/cores.rs`).

```rust
pub fn new(cx: &mut Context<Self>) -> Self {
    // Dropping the entity drops the Task, which stops the loop.
    let _ticker = cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            if this.update(cx, |this, cx| this.sample(cx)).is_err() {
                break;
            }
        }
    });
    let mut this = Self {
        load: vec![0.; CORES],
        history: Vec::new(),
        tick: 0,
        renders: 0,
        _ticker,
    };
    for _ in 0..60 {
        this.advance();
    }
    this
}

fn sample(&mut self, cx: &mut Context<Self>) {
    self.advance();
    cx.notify(); // dirties this view and its ancestors only
}

fn ramp(stops: [Hsla; 3], v: f32) -> Hsla {
    let (a, b, t) = if v < 0.5 {
        (stops[0], stops[1], v * 2.)
    } else {
        (stops[1], stops[2], v * 2. - 1.)
    };
    let (a, b) = (Rgba::from(a), Rgba::from(b)); // mix in RGB: hue lerp goes the long way round
    Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: 1.,
    }
    .into()
}

canvas(
    |_, _, _| (),
    move |bounds, _, window, _| {
        let gap = px(2.);
        let pitch = (bounds.size.width + gap) / COLUMNS as f32;
        let side = pitch - gap;
        for (i, color) in cells.iter().enumerate() {
            let cell = point(
                pitch * (i % COLUMNS) as f32,
                pitch * (i / COLUMNS) as f32,
            );
            window.paint_quad(
                fill(Bounds::new(bounds.origin + cell, size(side, side)), *color)
                    .corner_radii(px(2.)),
            );
        }
    },
)
.w_full()
.h(px(100.)),
```

### Sparkline

```rust
//! A canvas-drawn line chart.
use gpui_kit::*;

/// `values` in 0..=1, oldest first.
pub fn sparkline(values: Vec<f32>, stroke: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (), // prepaint: measure or insert hitboxes here
        move |bounds, _, window, _| {
            if values.len() < 2 {
                return;
            }
            let step = bounds.size.width / (values.len() - 1) as f32;
            let at = |i: usize| {
                let v = values[i].clamp(0., 1.);
                // Paint coordinates are window-relative: start from bounds.origin.
                bounds.origin + point(step * i as f32, bounds.size.height * (1. - v))
            };

            let mut area = PathBuilder::fill();
            area.move_to(bounds.bottom_left());
            for i in 0..values.len() {
                area.line_to(at(i));
            }
            area.line_to(bounds.bottom_right());
            area.close();
            if let Ok(path) = area.build() {
                window.paint_path(path, stroke.opacity(0.15));
            }

            let mut line = PathBuilder::stroke(px(1.5));
            line.move_to(at(0));
            for i in 1..values.len() {
                line.line_to(at(i));
            }
            if let Ok(path) = line.build() {
                window.paint_path(path, stroke);
            }
        },
    )
    .size_full() // a canvas has no intrinsic size
}
```

### Avatars and badges

Use a cached image. Do not paint avatars with `paint_path`. `svg()` is wrong too: it is a one-colour mask.

```rust
/// `svg()` is a monochrome alpha mask; `img()` keeps the colours.
///
/// gpui rasterises an SVG `Image` once, at twice the size the file states, and
/// never at the size it is shown. hush-avatar states only `viewBox="0 0 2400
/// 2400"`, so used as it is each avatar becomes a 4800 px, 90 MB bitmap.
/// State the largest size it is shown at.
///
/// Build the `Arc<Image>` once and store it: hashing the bytes makes its id,
/// and the id keys the bitmap cache.
pub fn svg_image(svg: &str, points: u32) -> Arc<Image> {
    let sized = svg.replacen(
        "<svg ",
        &format!(r#"<svg width="{points}" height="{points}" "#),
        1,
    );
    Arc::new(Image::from_bytes(ImageFormat::Svg, sized.into_bytes()))
}

#[derive(IntoElement)]
pub struct AgentAvatar {
    pub image: Arc<Image>,
    pub size: Pixels,
    pub badge: Hsla,
}

impl RenderOnce for AgentAvatar {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let dot = self.size * 0.34;
        div()
            .relative() // anchors the absolute badge
            .flex_none()
            .size(self.size)
            .child(
                img(self.image)
                    .size_full()
                    .rounded_full() // on the img itself: a parent's radius does not clip it
                    .object_fit(ObjectFit::Cover),
            )
            .child(
                div()
                    .absolute()
                    .right(px(-2.))
                    .bottom(px(-2.))
                    .size(dot)
                    .rounded_full()
                    .border_2()
                    .border_color(cx.theme().sidebar) // ring in the surface colour
                    .bg(self.badge),
            )
    }
}
```

Built once per session with `svg_image(&hush_avatar::svg(id), 28)`, mascots with `svg_image(&hush_avatar::mascot(Mascot::Ferris, Mood::Happy), 72)`. Both render correctly in `spike/shots/`.

Measured with `spike/examples/avatar_cost.rs` on hush-avatar's real output (39 KB of SVG, 56 paths each), 40 avatars at 28 pt, median of 200 forced frames, dev profile, on a busy machine:

| Approach | Layout and paint per frame | GPU and readback | Correct picture |
|---|---|---|---|
| nothing drawn | 0.09 ms | 1.2 to 1.4 ms | |
| `img(Arc<Image>)`, cached | 0.2 ms | 1.9 to 2.7 ms | yes |
| `paint_path`, prebuilt `Path`s | 4.7 to 5.6 ms | 5.6 to 7.7 ms | no: no clipping |
| `paint_path`, rebuilt each frame | 13 to 14 ms | 6.3 to 6.6 ms | no: no clipping |

One-off cost per avatar, on a background thread: 0.7 to 1.1 ms and 12 KB at 28 pt, 1.6 ms and 81 KB at 72 pt. **Without the `points` argument it is 145 to 200 ms and 90 MB**, because hush-avatar's viewBox is 2400 units wide.

- `paint_path` cannot clip one path by another, and hush-avatar uses `clipPath`, so beards spill out of faces.
- Show the same avatar at two sizes: build two images, or one at the larger size.
- The bitmap cache keeps every image until `image.remove_asset(cx)`. Call it when a session is deleted.
- `rounded_full()` goes on the `img`. A parent's radius does not clip it.

### Usage meters

Label, percent used, reset countdown, hatched bar, warning colours from 75% and 90% (`spike/src/usage.rs`). The kit's `Progress` accepts only a flat colour, so the bar is two `div`s and gpui's `pattern_slash` brush. The brush counts device pixels, so scale it or the stripes double in size on a 1x display.

```rust
#[derive(Clone)]
pub struct Limit {
    pub id: SharedString, // stable: identifies the meter to tests and screen readers
    pub label: SharedString,
    pub used_percent: f32,
    pub resets_at: Option<SystemTime>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Level {
    Normal,
    Warning,
    Critical,
}

pub fn level(used_percent: f32) -> Level {
    match used_percent {
        p if p >= 90. => Level::Critical,
        p if p >= 75. => Level::Warning,
        _ => Level::Normal,
    }
}

/// Two largest units, rounded up to the minute so it never reads "0m" early.
pub fn countdown(left: Duration) -> String {
    let minutes = left.as_secs().div_ceil(60);
    let (d, h, m) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
    match (d, h, m) {
        (0, 0, 0) => "resetting now".into(),
        (0, 0, m) => format!("resets in {m}m"),
        (0, h, m) => format!("resets in {h}h {m}m"),
        (d, h, _) => format!("resets in {d}d {h}h"),
    }
}

/// A meter whose filled part is hatched. The kit's `Progress` takes one flat
/// colour, so this is two `div`s and gpui's built-in `pattern_slash` brush.
#[derive(IntoElement)]
pub struct HatchedBar {
    pub id: SharedString,
    pub label: SharedString,
    pub percent: f32,
    pub color: Hsla,
}

impl RenderOnce for HatchedBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scale = window.scale_factor(); // pattern_slash counts device pixels
        let percent = self.percent.clamp(0., 100.);
        div()
            .id(self.id)
            .role(Role::ProgressIndicator)
            .aria_label(self.label)
            .aria_min_numeric_value(0.)
            .aria_max_numeric_value(100.)
            .aria_numeric_value(percent as f64)
            .test_support()
            .w_full()
            .h_2()
            .rounded_full()
            .bg(cx.theme().muted)
            .child(
                div()
                    .h_full()
                    .w(relative(percent / 100.))
                    .rounded_full()
                    .bg(self.color.opacity(0.35)) // flat tint under the stripes
                    .child(
                        div()
                            .size_full()
                            .rounded_full() // the brush follows the corner radius
                            // stripe width and gap at 45 degrees
                            .bg(pattern_slash(self.color, 1.5 * scale, 2. * scale)),
                    ),
            )
    }
}

#[derive(IntoElement)]
pub struct UsageMeter {
    limit: Limit,
    now: SystemTime,
}

impl RenderOnce for UsageMeter {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let used = self.limit.used_percent;
        let color = match level(used) {
            Level::Normal => theme.primary,
            Level::Warning => theme.warning,
            Level::Critical => theme.danger,
        };
        let reset = self.limit.resets_at.map(|at| {
            countdown(at.duration_since(self.now).unwrap_or_default()) // past -> zero
        });

        v_flex()
            .w_full()
            .gap_1()
            .child(
                h_flex()
                    .justify_between()
                    .text_sm()
                    .child(self.limit.label.clone())
                    .child(
                        div()
                            .when(level(used) != Level::Normal, |d| d.text_color(color))
                            .child(format!("{used:.0}% used")),
                    ),
            )
            .child(
                HatchedBar {
                    id: self.limit.id,
                    label: self.limit.label,
                    percent: used,
                    color,
                },
            )
            .children(reset.map(|text| {
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(text)
            }))
    }
}

/// Owns the limits and a once-a-minute tick so countdowns stay honest.
pub struct UsagePanel {
    pub limits: Vec<Limit>,
    now: SystemTime,
    _tick: Task<()>,
}

impl UsagePanel {
    pub fn new(limits: Vec<Limit>, now: SystemTime, cx: &mut Context<Self>) -> Self {
        let _tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(60)).await;
                let ticked = this.update(cx, |this, cx| {
                    this.now = SystemTime::now();
                    cx.notify();
                });
                if ticked.is_err() {
                    break;
                }
            }
        });
        Self { limits, now, _tick }
    }
}
```

`warning` and `danger` come from the theme, so on Mocha they are its yellow and red.

## tokio and WebSocket

GPUI's executors are not tokio. The app owns a tokio runtime, a channel is the only thing that crosses, and one foreground task drains it into the entity. `tokio::sync::mpsc` is safe to await on GPUI's side; sockets and `tokio::time` are not. `spike/src/bridge.rs`:

```rust
/// Entity-side handle. Drop it to cancel the task and shut the runtime down.
pub struct Connection {
    pub connected: bool,
    commands: mpsc::UnboundedSender<Command>,
    _pump: Task<()>,
    runtime: Option<tokio::runtime::Runtime>,
}

impl EventEmitter<Event> for Connection {}

impl Connection {
    pub fn new(url: String, cx: &mut Context<Self>) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("hush-net")
            .enable_all()
            .build()
            .expect("tokio runtime");
        let (event_tx, mut event_rx) = mpsc::channel::<Event>(1024); // bounded: backpressure
        let (commands, command_rx) = mpsc::unbounded_channel();
        runtime.spawn(client(url, event_tx, command_rx));

        let _pump = cx.spawn(async move |this, cx| {
            let mut batch = Vec::new();
            // recv_many coalesces a burst into one entity update, so one frame.
            while event_rx.recv_many(&mut batch, 256).await > 0 {
                let updated = this.update(cx, |this, cx| {
                    for event in batch.drain(..) {
                        match event {
                            Event::Connected => this.connected = true,
                            Event::Closed(_) => this.connected = false,
                            Event::Delta(_) => {}
                        }
                        cx.emit(event);
                    }
                    cx.notify();
                });
                if updated.is_err() {
                    break; // entity gone
                }
            }
        });

        Self {
            connected: false,
            commands,
            _pump,
            runtime: Some(runtime),
        }
    }

    /// Callable from any UI handler: never blocks, never needs `.await`.
    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        // A plain drop blocks the UI thread until blocking tasks finish.
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}
```

The tokio side (`client`) is ordinary `tokio-tungstenite`: `select!` over `commands.recv()` and `stream.next()`, reconnect with backoff, return when either channel closes. The parent subscribes:

```rust
if let Some(connection) = &connection {
    _subscriptions.push(cx.subscribe(connection, |this, _, event, cx| {
        if let Event::Delta(delta) = event {
            this.transcript.update(cx, |t, cx| t.push_delta(delta, cx));
        }
    }));
}
```

For CPU work with no tokio dependency use `cx.background_spawn(async move { .. })` and await it inside `cx.spawn`.

## Seeing the UI

Two methods, both run here with the PNGs inspected. Neither needs a human, moves the pointer or takes focus.

### 1. Offscreen render to PNG (use this first)

No window, no screen-recording permission. Real fonts, real Metal (WGPU on Linux), 2x scale. `spike/src/shot.rs`, copy it as it is:

```rust
//! Offscreen render-to-PNG: no window, no screen-recording permission, no
//! main-thread requirement. Real text shaping and real Metal (WGPU on Linux).
use gpui_kit::component::ThemeMode;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::*;
use std::{path::Path, sync::Arc, time::Duration};

pub struct Stage {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
}

impl Stage {
    /// `build` returns the view under test, exactly as for `open_window`.
    pub fn open<V: Render>(
        size: Size<Pixels>,
        mode: ThemeMode,
        build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
    ) -> Self {
        let mut cx = HeadlessAppContext::with_platform(
            platform::current_platform(true).text_system(),
            Arc::new(assets::Assets),
            platform::current_headless_renderer,
        );
        let opened = cx.update(|cx| {
            crate::init(cx);
            gpui_kit::component::Theme::change(mode, None, cx);
            // Transitions jump to their final state instead of being captured
            // half way, or never advancing on the fake clock.
            cx.set_reduce_motion(true);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(Point::default(), size))),
                ..Default::default()
            };
            // The handle is stored by the closure: the task needs the executor.
            open_window(options, cx, build)
        });
        cx.run_until_parked();
        let window = futures::FutureExt::now_or_never(opened)
            .expect("window opened")
            .expect("window opened")
            .0;
        let mut stage = Self { cx, window };
        stage.settle();
        stage
    }

    /// Drive the UI: `window.click("send", cx)`, `window.input("hi", cx)`, ...
    pub fn act<R>(&mut self, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let result = self
            .cx
            .update_window(self.window, |_, window, cx| f(window, cx))
            .expect("window is open");
        self.settle();
        result
    }

    /// Run queued work, then draw. Several frames, because images decode in the
    /// background on first use and overlays measure themselves before showing.
    pub fn settle(&mut self) {
        for _ in 0..4 {
            self.cx.run_until_parked();
            let _ = self
                .cx
                .update_window(self.window, |_, window, cx| window.render_frame(cx));
        }
    }

    /// Advance GPUI timers without waiting.
    pub fn advance(&mut self, by: Duration) {
        self.cx.advance_clock(by);
        self.settle();
    }

    /// The PNG is at the test platform's scale factor, 2x.
    pub fn save(&mut self, path: impl AsRef<Path>) -> Result<()> {
        self.cx.capture_screenshot(self.window)?.save(path)?;
        Ok(())
    }
}
```

Use:

```rust
let shell: Rc<RefCell<Option<Entity<Shell>>>> = Rc::default();
let slot = shell.clone();
let mut stage = Stage::open(size(px(1280.), px(800.)), ThemeMode::Dark, move |window, cx| {
    let view = cx.new(|cx| Shell::new(None, window, cx));
    *slot.borrow_mut() = Some(view.clone());
    view
});
let shell = shell.borrow().clone().expect("built");
stage.save(format!("{out}/system-dark.png"))?;
stage.act(|window, cx| window.press("secondary-shift-l", cx));
stage.save(format!("{out}/system-light.png"))?;
```

```sh
cargo run --example shots --features shots -- shots
```

Then open the PNG with the Read tool. `.act(..)` takes `window.click("id", cx)`, `.input("text", cx)`, `.press("shift-enter", cx)`, `.scroll(..)`. The traffic lights are missing because macOS draws them, not gpui.

### 2. Drive the real app

The `driver` feature reads commands from stdin and answers each with one JSON line. The app stays in the background on macOS. Debug builds only.

```sh
cat > check.txt <<'EOF'
type hello from the driver
key enter
wait 2500
move id:theme
wait 900
screenshot shots/tooltip.png
appearance dark
click label:Usage
wait 400
screenshot shots/dark.png
quit
EOF
cargo build --features driver
GPUI_KIT_DRIVER=stdin GPUI_KIT_DRIVER_SIZE=1280x800 target/debug/hush < check.txt
```

- Selectors: `id:x`, `label:x`, `role:x`. `find role:button` lists what is reachable. Other commands: `windows`, `scroll`, `drag`, `resize 1000x700`, `frame`.
- `wait` a few hundred ms before a screenshot, or it catches a transition half way (the tab underline did this).
- End the script with `quit`.

### 3. `screencapture`, only to check window chrome

The one method that shows the traffic lights. It works on a covered window and needs the terminal to have screen-recording permission, which this Mac's has. Get the window id from `CGWindowListCopyWindowInfo` (owner name = binary name), then `screencapture -x -o -l<id> out.png`. Helper: `spike/tools/winid.swift`.

## Interaction tests

```sh
cargo test --features shots
```

`spike/tests/ui.rs` has six, all passing. Setup and one test:

```rust
async fn open(url: Option<String>, cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<Shell>) {
    cx.update(gpui_spike::init);
    let opened = cx.update(|cx| {
        let bounds = Bounds::new(Point::default(), size(px(1280.), px(800.)));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| Shell::new(url, window, cx))
        })
    });
    opened.await.expect("window opens")
}

#[gpui_kit::test]
async fn enter_sends_and_shift_enter_breaks_the_line(cx: &mut TestAppContext) {
    let (window, shell) = open(None, cx).await;
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.input("one", cx); // the composer has focus from Shell::new
        window.press("shift-enter", cx);
        window.input("two", cx);
        let composer = shell.read(cx).composer.clone();
        assert_eq!(composer.read(cx).input.read(cx).value(), "one\ntwo");
        assert_eq!(shell.read(cx).transcript.read(cx).len(), 5_000);
        window.press("enter", cx);
    })
    .unwrap();
    // Events and subscriptions run once the window borrow ends.
    cx.run_until_parked();
    cx.update(|cx| {
        let shell = shell.read(cx);
        assert_eq!(shell.composer.read(cx).input.read(cx).value(), "");
        assert_eq!(shell.transcript.read(cx).len(), 5_001);
    });
}
```

- Time is fake. `cx.executor().advance_clock(d)` fires timers; `cx.run_until_parked()` runs queued work.
- Events and subscriptions run after the `update_window` borrow ends, so assert in a later `cx.update`.
- Tests waiting on real threads (tokio) need `cx.executor().allow_parking()` and a loop with a real-time deadline.
- For overlays use `cx.wait_for(window, timeout, |window, _| window.try_find("ok").is_some()).await`.

## Pitfalls

Hit while building the spike, except 2, 3, 11, 12 and 13, which come from the kit's docs and source.

1. `KeyBinding::new("secondary-n", ..)` panics. Only `KeyBinding::load` resolves `secondary` (cmd on macOS, ctrl elsewhere). Use the `bind` helper.
2. Dropping the task from `open_window` cancels the window. Detach it with `detach_and_log_err(cx)`.
3. Icons are blank without `.with_assets(gpui_kit::assets::Assets)`.
4. Theme files fail silently: missing keys, unknown keys and bad colours all just look wrong. See [tokens to set](#tokens-to-set).
5. An SVG `Image` is rasterised at twice its stated size, whatever size it is shown at. Unsized hush-avatar output costs 90 MB each. See [avatars](#avatars-and-badges).
6. App tokens stored in a global go stale when something else calls `Theme::change`. Derive them from `cx.theme().mode`, as `cx.hush()` does.
7. In screenshots and tests, transitions run on the fake clock and never finish: dialogs and toasts are missing and the tab underline stays put. Call `cx.set_reduce_motion(true)`.
8. `Select` stretches to fill a `size_full` column. Wrap it in `div().w_full()`.
9. `use super::*` or `use gpui_kit::*` in a test module shadows `#[test]` and fails with "recursion limit reached". Import by name.
10. A confirm dialog focuses Cancel, so Enter dismisses it.
11. `rounded_full()` on a parent does not clip an `img`. Put it on the `img`.
12. Flex children need `min_h_0()` / `min_w_0()` or lists do not scroll and long code lines widen the row.
13. Appending to the item vector without `scroller.append(1)` in the same update makes the list and data disagree.
14. `WindowBounds::centered` takes a display id first: `centered(None, size, cx)`.
15. In tests, a view with a scrollbar re-renders at a rate that depends on machine load, because the scrollbar's idle timer sleeps on the fake clock and measures the real one. Do not assert exact render counts on such views.
16. `pattern_slash` counts device pixels. Multiply by `window.scale_factor()`.
17. `gpui-kit`'s git docs are ahead of 1.1.0. Check signatures in `~/.cargo/registry/src/*/gpui-component-1.1.0`.
