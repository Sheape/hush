# Working on the desktop app

`crates/hush-app` is a GPUI client for hush daemons. Look and behaviour are in [app.md](app.md), GPUI itself in [../research/gpui.md](../research/gpui.md). Your feature is one folder; its constructor and `init(cx)` are all that others call, so keep both as they are and change everything else in it.

| Folder | Entry point |
|---|---|
| `sidebar/` | `Sidebar::new(window, cx)` |
| `shell/title_bar.rs` | `TitleBarView::new(cx)` |
| `thread/` | `ThreadView::new(thread, focused, composer, window, cx)`, `SidePanel::new(thread, focused, window, cx)`, `Transcript::new(thread, cx)` |
| `composer/` | `Composer::new(thread, focused, window, cx)`, requests included |
| `new_thread/` | `NewThreadView::new(Option<ProjectId>, window, cx)` |
| `fleet_view/`, `usage/`, `config/`, `settings/` | `FleetView`, `UsageView`, `ConfigView`, `SettingsView`: `new(window, cx)` |

`Focused` is the agent of a thread the user looks at (`None` is everyone). View, composer and side panel share one: observe it, change it with `select`.

## Read, repaint, change

```rust
use crate::fleet::{self, FleetExt as _, Topic};

// In the constructor. Name every topic you show and no other; keep the subscription.
_subscription: fleet::repaint_on([Topic::Agents, Topic::Leases], cx),

// In render. All daemons merged, borrowed, nothing cloned.
let fleet = cx.fleet();
let agents = fleet.thread_agents(self.thread);

// In a handler. A failure becomes a toast. Every entity knows its daemon.
let (daemon, id) = { let a = fleet.agent(id)?; (a.daemon, a.id) };
cx.send(daemon, Request::Interrupt { agent: id });
```

- Need the answer? `cx.call(daemon, request)` returns a task; keep it in a field. Need to compute on a change? `fleet::on_change(topics, cx, |this, changed, cx| ..)`.
- `fleet` holds a lock on live states: use it within a frame or handler, end the borrow before `cx.send`, never keep it across `await`.
- Transcripts, samples and job output come only while you hold `cx.watch_thread(id)`, `cx.watch_fleet()` or `cx.follow_job(daemon, job)`. They survive reconnects and daemons paired later.
- `Topic::Samples` arrives every second and `Topic::Transcript` many times a second. Put what shows them in the smallest possible view of its own and embed it with `shell::cached(view, window)`, in a box of definite size. Otherwise the whole page redraws with it.
- Do not nest `cached`. When a cached view redraws, GPUI redraws every view inside it, cached or not, so one cache around a page makes those of its parts useless. And a view that notifies also redraws the cached view around it. Cache the parts that change apart from each other, and leave the page that holds them uncached, as the shell does for threads and Config.

## The rest of the app

- **Go somewhere**: `nav::go(Route::Fleet, cx)`; `nav::replace` when there should be no way back.
- **Commands**: in your `init`, `palette::register(cx, |cx| vec![Command::action("Title", IconName::Cpu, MyAction)])` and `bind("secondary-x", MyAction, Some("MyContext"), cx)`. `secondary` is cmd or ctrl.
- **Say something**: `toast::done("Copied", cx)`, `toast::failed(..)`. Not for what the page shows anyway.
- **Remember something**: `prefs::get::<T>("key", cx)`, `prefs::set("key", &value, cx)`.
- **Components** (`ui::`): `AgentAvatar`, `AvatarStack`, `Mascot`, `HarnessGlyph`, `Meter` (0 to 100), `Chip`, `SectionHeader`, `Empty`, `Markdown`, `CodeBlock`, `DiffView`, `Ago`, `Elapsed` (both tick by themselves), `hairline`. Numbers go through `ui::fmt`, status words and colours through `ui::status`, colours through `cx.theme()` and `cx.hush()`; no colour literals. Buttons, inputs, menus and lists come from `gpui_kit::component`. See them all with `shots sheet`.
- **Links** from agents open only through `ui::open_link`, which allows http and https.
- **The phone** shows these views too. Open no extra windows, and make anything shown on hover reachable without it. Give what can be pressed `.for_fingers(cx)`, use `menu_item`, `switch`, `copy_button` and `AlertDialog::answers` from `ui::`, and ask `is_touch(cx)` where a phone has to differ. `cargo test -p hush-android --features shots` finds what is too small or off the screen.
- **A daemon to try things against**, without a harness or an account: `cargo run -p hush-android --example daemon <folder> <port>`. Type `run rm -rf target` to have an agent ask for that, `ask Which one?` or `talk`.

## Try it

```sh
export CARGO_TARGET_DIR=$PWD/target/agents/<you>
cargo run -p hush-app -- --demo         # a made-up fleet at work; --demo-still stops time
cargo run -p hush-app --features shots --example shots -- fleet 1320x860 [light] out.png
cargo run -p hush-app --features shots --example frames -- busy    # cost of a frame
cargo test -p hush-app --features shots
```

Shots open no window. Pages are `thread`, `busy`, `lanes`, `team`, `pipeline`, `review`, `solo`, `new-thread`, `fleet`, `usage`, `config`, `settings`, plus `palette` and `sheet`. Look at both themes, and at 820x520, the smallest window.

The demo answers requests (`src/demo/calls.rs`) and holds its people and threads in `src/demo/state.rs`. Add what your feature needs there, invented like the rest. For the real thing, run `hush daemon --local` with `HUSH_DATA_DIR` and `HUSH_CONFIG_DIR` in a temporary folder and start the app with the same.

## Test

No trivial unit tests. `tests/ui.rs` drives the whole shell on demo data (click, type, assert on `cx.fleet()`): add yours in a file of your own beside it, listed in `Cargo.toml` with `required-features = ["shots"]`. Elements a test must find need `.id("..")` and, unless they are the kit's, `.test_support()`. If your view must not be woken by something, call `probe::rendered("name", cx)` in `render` and assert on `probe::renders`. `tests/merge.rs` and `tests/daemon.rs` cover the merged reads and real servers.

Frames should stay below 8 ms, and an idle window should use no CPU: no timers or endless animations except while an agent works.

## The running app

`--features hush-app/driver` lets a script use the real app, against a real daemon, without taking the screen or the
keyboard: clicks, typing and screenshots, one command a line. Keep it away from your own threads:

```sh
export HUSH_DATA_DIR=/tmp/try/data HUSH_CONFIG_DIR=/tmp/try/config
hush daemon --local &
printf 'click label:Allow\nscreenshot /tmp/try/shot.png\n' |
    GPUI_KIT_DRIVER=stdin cargo run -p hush-app --features hush-app/driver
```

The commands are in `gpui-kit`'s `driver` module. The harnesses are the real ones, with your accounts.
