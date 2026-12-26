//! The process on Android: what Java calls, what is asked of Java, and the window.

mod java;

use crate::{
    link::{Device, Link, Notice},
    phone::Phone,
};
use futures_channel::mpsc;
use futures_util::StreamExt as _;
use gpui_kit::{
    component::{ActiveTheme as _, button::Button, v_flex},
    prelude::*,
    *,
};
use hush_app::{
    Assets, fleet, fleet_view,
    nav::{self, Route, Spot},
    prefs::Prefs,
    settings::setting,
    ui::{ForFingers as _, Touch},
};
use hush_core::ids::{MachineId, RequestId, ThreadId};
use hush_net::PairingUrl;
use java::{call, tell};
use jni::{
    EnvUnowned,
    errors::{Error, ThrowRuntimeExAndDefault},
    objects::{JClass, JString},
    sys::{jboolean, jfloat},
};
use std::{
    path::PathBuf,
    rc::Rc,
    str::FromStr,
    sync::{Arc, Mutex, OnceLock},
};

/// Lives as long as the process, which may have a service and no window.
struct Process {
    link: Arc<Link>,
    prefs: PathBuf,
    cache: PathBuf,
    text_scale: f32,
    /// For the window, which may come later.
    calls: mpsc::UnboundedSender<Call>,
    waiting: Mutex<Option<mpsc::UnboundedReceiver<Call>>>,
}

/// What an Android intent asks the window for.
enum Call {
    Open(ThreadId, Option<RequestId>),
    Pair(PairingUrl),
}

static PROCESS: OnceLock<Process> = OnceLock::new();

// From Java -----------------------------------------------------------------------------

#[unsafe(no_mangle)]
extern "system" fn Java_dev_hush_Phone_start<'a>(
    mut env: EnvUnowned<'a>,
    class: JClass<'a>,
    files: JString<'a>,
    cache: JString<'a>,
    text_scale: jfloat,
) {
    env.with_env(|env| -> Result<(), Error> {
        android_logger::init_once(
            android_logger::Config::default()
                .with_max_level(log::LevelFilter::Info)
                .with_tag("hush"),
        );
        java::remember(env, &class)?;
        let prefs = PathBuf::from(files.try_to_string(env)?).join("app.json");
        let cache = PathBuf::from(cache.try_to_string(env)?);
        PROCESS.get_or_init(|| {
            let (calls, waiting) = mpsc::unbounded();
            Process {
                link: Link::start(
                    Arc::new(Android),
                    fleet::paired(&Prefs::load(prefs.clone())),
                ),
                prefs,
                cache,
                text_scale,
                calls,
                waiting: Mutex::new(Some(waiting)),
            }
        });
        Ok(())
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_hush_Phone_front(_: EnvUnowned, _: JClass, yes: jboolean) {
    if let Some(process) = PROCESS.get() {
        process.link.in_front(yes);
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_hush_Phone_wake(_: EnvUnowned, _: JClass) {
    if let Some(process) = PROCESS.get() {
        process.link.wake();
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_hush_Phone_answer<'a>(
    mut env: EnvUnowned<'a>,
    _: JClass<'a>,
    machine: JString<'a>,
    request: JString<'a>,
    allow: jboolean,
) {
    env.with_env(|env| -> Result<(), Error> {
        let machine = MachineId::from_str(&machine.try_to_string(env)?);
        let request = RequestId::from_str(&request.try_to_string(env)?);
        if let (Some(process), Ok(machine), Ok(request)) = (PROCESS.get(), machine, request) {
            process.link.answer(machine, request, allow);
        }
        Ok(())
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_hush_Phone_open<'a>(
    mut env: EnvUnowned<'a>,
    _: JClass<'a>,
    thread: JString<'a>,
    request: JString<'a>,
) {
    env.with_env(|env| -> Result<(), Error> {
        if let Ok(thread) = ThreadId::from_str(&thread.try_to_string(env)?) {
            let request = RequestId::from_str(&request.try_to_string(env)?).ok();
            ask_window(Call::Open(thread, request));
        }
        Ok(())
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_hush_Phone_link<'a>(
    mut env: EnvUnowned<'a>,
    _: JClass<'a>,
    url: JString<'a>,
) {
    env.with_env(|env| -> Result<(), Error> {
        if let Ok(link) = url.try_to_string(env)?.parse() {
            ask_window(Call::Pair(link));
        }
        Ok(())
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

fn ask_window(call: Call) {
    if let Some(process) = PROCESS.get() {
        let _ = process.calls.unbounded_send(call);
    }
}

// To Java -------------------------------------------------------------------------------

#[derive(Debug)]
struct Android;

impl Device for Android {
    fn name(&self) -> String {
        tell("name", &[]).unwrap_or_else(|| "a phone".into())
    }

    fn token(&self, machine: MachineId) -> Result<String, String> {
        call("token", &[&machine.to_string()])?
            .ok_or_else(|| "This phone has no key for it.".into())
    }

    fn keep(&self, machine: MachineId, token: &str) -> Result<(), String> {
        call("keep", &[&machine.to_string(), token]).map(|_| ())
    }

    fn forget(&self, machine: MachineId) -> Result<(), String> {
        call("forget", &[&machine.to_string()]).map(|_| ())
    }

    fn show(&self, notice: &Notice) {
        let answerable = if notice.answerable { "yes" } else { "no" };
        let ids = [
            notice.machine.to_string(),
            notice.request.to_string(),
            notice.thread.to_string(),
        ];
        let [machine, request, thread] = ids.each_ref().map(String::as_str);
        let words = [
            machine,
            request,
            thread,
            &notice.title,
            &notice.place,
            &notice.text,
            answerable,
        ];
        tell("show", &words);
    }

    fn shown(&self, machine: MachineId) -> Vec<RequestId> {
        let shown = tell("shown", &[&machine.to_string()]).unwrap_or_default();
        shown.lines().filter_map(|id| id.parse().ok()).collect()
    }

    fn withdraw(&self, machine: MachineId, request: RequestId) {
        tell("withdraw", &[&machine.to_string(), &request.to_string()]);
    }

    fn failed(&self, machine: MachineId, request: RequestId, why: &str) {
        tell("failed", &[&machine.to_string(), &request.to_string(), why]);
    }

    fn say(&self, words: Option<&str>) {
        tell("say", &[words.unwrap_or_default()]);
    }
}

// The window ----------------------------------------------------------------------------

#[unsafe(no_mangle)]
fn android_main(app: android_activity::AndroidApp) {
    use gpui_mobile::android::jni as port;
    let process = PROCESS.get().expect("the activity has called Phone.start");
    port::install_panic_hook();
    port::init_platform(&app);
    let platform = port::shared_platform().expect("the platform was just made");
    Application::with_platform(platform.into_rc())
        .with_assets(Assets)
        .run(move |cx| open(process, cx));
}

fn open(process: &'static Process, cx: &mut App) {
    cx.set_global(Touch {
        open_url: Rc::new(|url| {
            tell("openUrl", &[url]);
        }),
        text_scale: process.text_scale,
        notifications: Rc::new(|cx| notifications(cx).into_any_element()),
    });
    Touch::page_files(
        process.cache.clone(),
        |path, cx| java::page_file(path, "open", cx),
        |path, cx| java::page_file(path, "save", cx),
        cx,
    );
    hush_app::init(Prefs::load(process.prefs.clone()), cx);
    more_fonts(cx);
    fleet::connect_paired(process.link.clone(), cx);
    let options = WindowOptions::default();
    let opened = gpui_kit::open_window(options, cx, |window, cx| {
        night();
        bars(cx);
        cx.new(|cx| Phone::new(window, cx))
    });
    let calls = process
        .waiting
        .lock()
        .ok()
        .and_then(|mut calls| calls.take());
    cx.spawn(async move |cx| {
        let (window, _) = match opened.await {
            Ok(opened) => opened,
            Err(error) => return tracing::error!("no window: {error:#}"),
        };
        let Some(mut calls) = calls else { return };
        while let Some(call) = calls.next().await {
            let done = window.update(cx, |_, window, cx| match call {
                Call::Open(thread, Some(request)) => nav::go_to(thread, Spot::Request(request), cx),
                Call::Open(thread, None) => nav::go(Route::Thread(thread), cx),
                Call::Pair(link) => fleet_view::follow_link(link, window, cx),
            });
            if done.is_err() {
                return;
            }
        }
    })
    .detach();
}

/// Scripts whose fonts the port looks for under names that newer Androids do not have.
fn more_fonts(cx: &App) {
    let fonts = ["NotoNaskhArabicUI-Regular", "NotoSansDevanagariUI-VF"].iter();
    let fonts = fonts.filter_map(|name| {
        let file = format!("/system/fonts/{name}.ttf");
        Some(
            gpui_mobile::android::platform::map_system_font(file)
                .ok()?
                .into(),
        )
    });
    if let Err(error) = cx.text_system().add_fonts(fonts.collect()) {
        tracing::warn!("fonts: {error:#}");
    }
}

/// The port's new windows take Android to be light until that changes.
fn night() {
    use gpui_mobile::android::{jni as port, window::WindowAppearance};
    if port::query_night_mode_via_jni()
        && let Some(window) = port::platform().and_then(|platform| platform.primary_window())
    {
        window.set_appearance(WindowAppearance::Dark);
    }
}

/// Android draws its own bars above and below. They take the theme's colours.
fn bars(cx: &mut App) {
    use gpui_mobile::{StatusBarContentStyle, SystemChromeStyle, android::jni as port};
    let paint = |cx: &App| {
        let color = Rgba::from(cx.theme().sidebar);
        let [r, g, b] = [color.r, color.g, color.b].map(|part| (part * 255.).round() as u8);
        let color = Some(u32::from_be_bytes([0, r, g, b]));
        let content = match cx.theme().is_dark() {
            true => StatusBarContentStyle::Light,
            false => StatusBarContentStyle::Dark,
        };
        let style = SystemChromeStyle {
            status_bar_color: color,
            status_bar_style: content,
            navigation_bar_color: color,
        };
        port::set_system_chrome_with_navigation_bar_style(&style, Some(content));
    };
    paint(cx);
    cx.observe_global::<gpui_kit::component::Theme>(move |cx| paint(cx))
        .detach();
}

/// What the settings say of notifications.
fn notifications(cx: &App) -> impl IntoElement + use<> {
    let button = |id: &'static str, label: &'static str, method: &'static str| {
        let button = Button::new(id).outline().label(label).for_fingers(cx);
        button.on_click(move |_, _, _| {
            tell(method, &[]);
        })
    };
    let free = tell("unrestricted", &[]).as_deref() == Some("yes");
    v_flex()
        .child(setting(
            "When an agent needs you",
            "This phone tells you while hush is not on screen. Sound and lock screen are up to \
             Android's settings.",
            button("notices", "Open settings", "notificationSettings"),
            cx,
        ))
        .child(setting(
            "While the phone sleeps",
            match free {
                true => "Android lets hush stay connected.",
                false => {
                    "Android may cut the connection to save power. Then you hear of agents late."
                }
            },
            match free {
                true => Empty.into_any_element(),
                false => button("battery", "Stay connected", "batterySettings").into_any_element(),
            },
            cx,
        ))
}
