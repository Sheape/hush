//! The system's own player and web view, made when the user asks for one. GPUI clips them,
//! hides them and gives them the keyboard.

#[cfg(target_os = "macos")]
pub use mac::{Player, page};
#[cfg(not(target_os = "macos"))]
pub use none::{Player, page};

/// Where GPUI cannot hold the system's views, the file opens in the system's app.
#[cfg(not(target_os = "macos"))]
mod none {
    use gpui_kit::*;
    use std::path::Path;

    pub enum Player {}

    impl Player {
        pub fn new(_: &Path, _: &mut Window, _: &mut App) -> Option<Self> {
            None
        }
        pub fn view(&self) -> NativeView {
            match *self {}
        }
        pub fn pause(&self) {}
        pub fn toggle(&self) {}
        pub fn shape(&self) -> Option<Size<f32>> {
            None
        }
        pub fn failed(&self) -> bool {
            false
        }
    }

    pub fn page(_: &str, _: &mut Window, _: &mut App) -> Option<NativeView> {
        None
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use gpui_kit::*;
    use objc2::{
        MainThreadMarker, msg_send,
        rc::Retained,
        runtime::{AnyClass, AnyObject, Bool},
    };
    use objc2_app_kit::NSView;
    use objc2_foundation::{NSBundle, NSDictionary, NSNumber, NSRect, NSSize, NSString, NSURL};
    use std::{ffi::CStr, path::Path, ptr::NonNull};

    /// A class of a framework that is loaded only now: most windows never need it.
    fn class(framework: &str, name: &CStr) -> Option<&'static AnyClass> {
        MainThreadMarker::new()?;
        let path = format!("/System/Library/Frameworks/{framework}.framework");
        let bundle = NSBundle::bundleWithPath(&NSString::from_str(&path))?;
        // SAFETY: Loading a framework of the system on the main thread.
        let loaded: Bool = unsafe { msg_send![&bundle, load] };
        loaded.as_bool().then(|| AnyClass::get(name))?
    }

    fn show(view: &NSView, window: &mut Window, cx: &mut App) -> Option<NativeView> {
        let view = NonNull::from(view).cast();
        // SAFETY: A live view that is in no window yet. GPUI retains it.
        unsafe { NativeView::new(view, window, cx) }
            .inspect_err(|e| tracing::warn!("no native view on the page: {e:#}"))
            .ok()
    }

    pub struct Player {
        view: NativeView,
        player: Retained<AnyObject>,
    }

    /// `AVAssetReferenceRestrictionForbidAll`: a playlist in the file leads nowhere else.
    const FORBID_ALL: usize = 0xffff;
    const FAILED: isize = 2;

    impl Player {
        /// Starts at once: the user pressed play.
        pub fn new(path: &Path, window: &mut Window, cx: &mut App) -> Option<Self> {
            let views = class("AVKit", c"AVPlayerView")?;
            let assets = class("AVFoundation", c"AVURLAsset")?;
            let items = AnyClass::get(c"AVPlayerItem")?;
            let players = AnyClass::get(c"AVPlayer")?;
            let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str()?));
            let key = NSString::from_str("AVURLAssetReferenceRestrictionsKey");
            let options =
                NSDictionary::from_retained_objects(&[&*key], &[NSNumber::new_usize(FORBID_ALL)]);
            // SAFETY: Documented methods with their documented types, on the main thread.
            let (view, player) = unsafe {
                let asset: Retained<AnyObject> =
                    msg_send![assets, URLAssetWithURL: &*url, options: &*options];
                let item: Retained<AnyObject> = msg_send![items, playerItemWithAsset: &*asset];
                let player: Retained<AnyObject> = msg_send![players, playerWithPlayerItem: &*item];
                let view: Retained<NSView> = msg_send![views, new];
                let _: () = msg_send![&view, setPlayer: &*player];
                (view, player)
            };
            let view = show(&view, window, cx)?;
            view.set_background(black(), cx);
            let this = Self { view, player };
            this.play();
            Some(this)
        }

        pub fn view(&self) -> NativeView {
            self.view.clone()
        }

        fn play(&self) {
            // SAFETY: As above, as for all that follow.
            unsafe { msg_send![&self.player, play] }
        }

        pub fn pause(&self) {
            unsafe { msg_send![&self.player, pause] }
        }

        pub fn toggle(&self) {
            let rate: f32 = unsafe { msg_send![&self.player, rate] };
            match rate == 0. {
                true => self.play(),
                false => self.pause(),
            }
        }

        fn item(&self) -> Option<Retained<AnyObject>> {
            unsafe { msg_send![&self.player, currentItem] }
        }

        /// The size of the video, once the system has read it.
        pub fn shape(&self) -> Option<Size<f32>> {
            let shape: NSSize = unsafe { msg_send![&self.item()?, presentationSize] };
            let known = shape.width > 0. && shape.height > 0.;
            known.then(|| size(shape.width as f32, shape.height as f32))
        }

        pub fn failed(&self) -> bool {
            self.item().is_none_or(|item| {
                let status: isize = unsafe { msg_send![&item, status] };
                status == FAILED
            })
        }
    }

    impl Drop for Player {
        fn drop(&mut self) {
            self.pause();
        }
    }

    /// `html` has to be harmless already.
    pub fn page(html: &str, window: &mut Window, cx: &mut App) -> Option<NativeView> {
        let views = class("WebKit", c"WKWebView")?;
        let settings = AnyClass::get(c"WKWebViewConfiguration")?;
        let stores = AnyClass::get(c"WKWebsiteDataStore")?;
        // SAFETY: Documented methods with their documented types, on the main thread.
        let view = unsafe {
            let settings: Retained<AnyObject> = msg_send![settings, new];
            let store: Retained<AnyObject> = msg_send![stores, nonPersistentDataStore];
            let _: () = msg_send![&settings, setWebsiteDataStore: &*store];
            let view: objc2::rc::Allocated<NSView> = msg_send![views, alloc];
            let view: Retained<NSView> =
                msg_send![view, initWithFrame: NSRect::ZERO, configuration: &*settings];
            let nowhere: Option<&NSURL> = None;
            let _: Option<Retained<AnyObject>> =
                msg_send![&view, loadHTMLString: &*NSString::from_str(html), baseURL: nowhere];
            view
        };
        let view = show(&view, window, cx)?;
        view.set_background(white(), cx);
        Some(view)
    }
}
