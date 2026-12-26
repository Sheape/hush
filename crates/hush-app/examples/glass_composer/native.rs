//! An AppKit overlay on top of the GPUI Metal view. GPUI NativeView would
//! put the material behind the transcript, where it cannot sample the text.
use gpui_kit::Window;
use objc2::{
    DefinedClass, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{ProtocolObject, Sel},
    sel,
};
use objc2_app_kit::*;
use objc2_foundation::{
    MainThreadMarker, NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize,
    ns_string,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tokio::sync::mpsc::UnboundedSender;

const HEIGHT: f64 = 112.;

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

struct Controls {
    input: Retained<NSTextView>,
    hint: Retained<NSTextField>,
    send: Retained<NSButton>,
    messages: UnboundedSender<String>,
}

define_class!(
    // SAFETY: NSObject has no additional subclass requirements. AppKit
    // dispatches all three selectors on the main thread.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Controls]
    struct Controller;

    unsafe impl NSObjectProtocol for Controller {}
    unsafe impl NSTextDelegate for Controller {
        #[unsafe(method(textDidChange:))]
        fn changed(&self, _notification:&NSNotification) {
            self.refresh();
        }
    }
    unsafe impl NSTextViewDelegate for Controller {
        #[unsafe(method(textView:doCommandBySelector:))]
        unsafe fn command(&self, _view: &NSTextView, command: Sel) -> bool {
            let shift = NSApplication::sharedApplication(self.mtm())
                .currentEvent()
                .is_some_and(|event| event.modifierFlags().contains(NSEventModifierFlags::Shift));
            let submit = command == sel!(insertNewline:) && !shift;
            if submit {
                self.submit();
            }
            submit
        }
    }
    impl Controller {
        #[unsafe(method(sendMessage:))]
        fn send_message(&self, _button: &NSButton) {
            self.submit();
        }
    }
);
impl Controller {
    fn refresh(&self) {
        let c = self.ivars();
        let value = c.input.string().to_string();
        c.hint.setHidden(!value.is_empty());
        c.send.setEnabled(!value.trim().is_empty());
    }
    fn submit(&self) {
        let c = self.ivars();
        let value = c.input.string().to_string();
        let text = value.trim();
        if text.is_empty() || c.messages.send(text.to_owned()).is_err() {
            return;
        }
        c.input.setString(ns_string!(""));
        self.refresh();
        if let Some(window) = c.input.window() {
            window.makeFirstResponder(Some(&c.input));
        }
    }
}

pub struct Composer {
    glass: Retained<NSGlassEffectView>,
    controller: Retained<Controller>,
}

impl Composer {
    pub fn mount(window: &Window, messages: UnboundedSender<String>) -> Self {
        let mtm = MainThreadMarker::new().expect("AppKit main thread");
        install_edit_menu(mtm);
        let handle = HasWindowHandle::window_handle(window).expect("live GPUI window");
        let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
            unreachable!()
        };
        // SAFETY: AppKitWindowHandle points to the live GPUIView for the
        // duration of this borrow. Its parent owns both sibling views.
        let metal = unsafe { appkit.ns_view.cast::<NSView>().as_ref() };
        let host = unsafe { metal.superview() }.expect("GPUI content view");
        let appearance = NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua });
        metal.window().unwrap().setAppearance(appearance.as_deref());
        let frame = Self::frame(&host);
        let width = frame.size.width;
        let glass = NSGlassEffectView::initWithFrame(NSGlassEffectView::alloc(mtm), frame);
        glass.setCornerRadius(29.);
        glass.setAccessibilityElement(true);
        glass.setAccessibilityRole(Some(unsafe { NSAccessibilityGroupRole }));
        glass.setAccessibilityLabel(Some(ns_string!("Composer")));
        let content = NSView::initWithFrame(NSView::alloc(mtm), rect(0., 0., width, HEIGHT));
        glass.setContentView(Some(&content));
        let font = NSFont::systemFontOfSize(16.);
        let hint =
            NSTextField::labelWithString(ns_string!("Ask Mira or start an experiment…"), mtm);
        hint.setFrame(rect(20., HEIGHT - 39., width - 47., 23.));
        hint.setTextColor(Some(&NSColor::labelColor().colorWithAlphaComponent(0.70)));
        hint.setFont(Some(&font));
        content.addSubview(&hint);

        // Keep whole lines visible when the insertion point scrolls into view.
        let lines = 3. * NSLayoutManager::new().defaultLineHeightForFont(&font);
        let scroll = NSScrollView::initWithFrame(
            NSScrollView::alloc(mtm),
            rect(17., HEIGHT - 17. - lines, width - 34., lines),
        );
        scroll.setDrawsBackground(false);
        scroll.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        let input =
            NSTextView::initWithFrame(NSTextView::alloc(mtm), rect(0., 0., width - 34., lines));
        input.setRichText(false);
        input.setDrawsBackground(false);
        input.setTextColor(Some(&NSColor::labelColor()));
        input.setInsertionPointColor(Some(&NSColor::whiteColor()));
        input.setFont(Some(&font));
        input.setVerticallyResizable(true);
        input.setHorizontallyResizable(false);
        input.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        input.setAllowsUndo(true);
        input.setAccessibilityElement(true);
        input.setAccessibilityLabel(Some(ns_string!("Message Mira")));
        scroll.setDocumentView(Some(&input));
        content.addSubview(&scroll);

        let spec =
            NSTextField::labelWithString(ns_string!("Codex   ·   GPT-6.3 Astra   ·   High"), mtm);
        spec.setFrame(rect(21., 15., 260., 20.));
        spec.setFont(Some(&NSFont::systemFontOfSize(13.)));
        spec.setTextColor(Some(&NSColor::labelColor().colorWithAlphaComponent(0.83)));
        content.addSubview(&spec);
        let shortcut = NSTextField::labelWithString(ns_string!("⇧ Return for a new line"), mtm);
        shortcut.setFrame(rect(width - 213., 15., 157., 20.));
        shortcut.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
        shortcut.setFont(Some(&NSFont::systemFontOfSize(12.)));
        shortcut.setTextColor(Some(&NSColor::labelColor().colorWithAlphaComponent(0.72)));
        content.addSubview(&shortcut);

        let send = NSButton::initWithFrame(NSButton::alloc(mtm), rect(width - 54., 9., 41., 39.));
        send.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
        send.setBordered(false);
        send.setTitle(ns_string!(""));
        send.setAccessibilityElement(true);
        send.setAccessibilityLabel(Some(ns_string!("Send message")));
        let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            ns_string!("arrow.up.circle.fill"),
            Some(ns_string!("Send message")),
        )
        .unwrap();
        send.setImage(Some(&image));
        send.setImagePosition(NSCellImagePosition::ImageOnly);
        send.setSymbolConfiguration(Some(
            &NSImageSymbolConfiguration::configurationWithPointSize_weight(29., unsafe {
                NSFontWeightMedium
            }),
        ));
        send.setContentTintColor(Some(&NSColor::systemMintColor()));
        content.addSubview(&send);

        let controller = Controller::alloc(mtm).set_ivars(Controls {
            input,
            hint,
            send,
            messages,
        });
        // SAFETY: NSObject's designated initializer, with initialized Rust ivars.
        let controller: Retained<Controller> = unsafe { msg_send![super(controller), init] };
        let c = controller.ivars();
        c.input
            .setDelegate(Some(ProtocolObject::from_ref(&*controller)));
        // SAFETY: The action's signature matches send_message and the
        // controller outlives the button's attachment to this window.
        unsafe {
            c.send.setTarget(Some(&controller));
            c.send.setAction(Some(sel!(sendMessage:)));
        }
        controller.refresh();
        host.addSubview(&glass);
        Self { glass, controller }
    }

    fn frame(host: &NSView) -> NSRect {
        let size = host.bounds().size;
        let w = (size.width - 48.).clamp(300., 704.);
        let y = if host.isFlipped() {
            size.height - HEIGHT - 22.
        } else {
            22.
        };
        rect(((size.width - w) / 2.).round(), y, w, HEIGHT)
    }

    pub fn layout(&self) {
        // SAFETY: Only read on the main thread, never during a hierarchy change.
        if let Some(host) = unsafe { self.glass.superview() } {
            let frame = Self::frame(&host);
            if self.glass.frame() != frame {
                self.glass.setFrame(frame)
            }
        }
    }

    pub fn set_clear(&self, clear: bool) {
        self.glass.setStyle(if clear {
            NSGlassEffectViewStyle::Clear
        } else {
            NSGlassEffectViewStyle::Regular
        });
    }
}

impl Drop for Composer {
    fn drop(&mut self) {
        let c = self.controller.ivars();
        c.input.setDelegate(None);
        // SAFETY: Stop sending actions before releasing the target.
        unsafe {
            c.send.setTarget(None);
            c.send.setAction(None);
        }
        self.glass.removeFromSuperview();
    }
}

// Native NSTextView editing commands go through the responder chain even
// though the rest of the example is painted by GPUI.
fn install_edit_menu(mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    let Some(bar) = app.mainMenu() else { return };
    let edit = NSMenu::initWithTitle(NSMenu::alloc(mtm), ns_string!("Edit"));
    for (title, action, key) in [
        (ns_string!("Undo"), sel!(undo:), ns_string!("z")),
        (ns_string!("Redo"), sel!(redo:), ns_string!("Z")),
        (ns_string!("Cut"), sel!(cut:), ns_string!("x")),
        (ns_string!("Copy"), sel!(copy:), ns_string!("c")),
        (ns_string!("Paste"), sel!(paste:), ns_string!("v")),
        (ns_string!("Select All"), sel!(selectAll:), ns_string!("a")),
    ] {
        // SAFETY: Each selector is an AppKit action with a single sender.
        let _item = unsafe { edit.addItemWithTitle_action_keyEquivalent(title, Some(action), key) };
    }
    let item = NSMenuItem::new(mtm);
    item.setSubmenu(Some(&edit));
    bar.addItem(&item);
}
