//! The system's glass under the message field. It lies above the words of the thread and
//! below the field itself, which GPUI goes on drawing. See `chrome::Glass` for what
//! stands in for it.

use gpui_kit::{App, Global};
use std::rc::Rc;

/// Held by what needs the window without the system's glass. GPUI places a `NativeView`,
/// such as a player, only in a window with no surface of this kind.
#[derive(Clone, Default)]
pub struct WithoutGlass(Rc<()>);

impl Global for WithoutGlass {}

impl WithoutGlass {
    pub fn hold(cx: &mut App) -> Self {
        cx.default_global::<Self>().clone()
    }

    pub fn is_held(cx: &App) -> bool {
        cx.try_global::<Self>()
            .is_some_and(|held| Rc::strong_count(&held.0) > 1)
    }
}

#[cfg(target_os = "macos")]
pub use mac::{is_supported, is_wanted, on_glass};
#[cfg(not(target_os = "macos"))]
pub use none::{is_supported, is_wanted, on_glass};

#[cfg(not(target_os = "macos"))]
mod none {
    use gpui_kit::*;

    pub fn is_supported(_: &Window) -> bool {
        false
    }

    pub fn is_wanted(_: &App) -> bool {
        false
    }

    pub fn on_glass(field: impl IntoElement, _: Pixels) -> AnyElement {
        field.into_any_element()
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use crate::theme::ActiveHush as _;
    use gpui_kit::{component::ActiveTheme as _, *};
    use objc2::{MainThreadMarker, MainThreadOnly as _, rc::Retained};
    use objc2_app_kit::{
        NSAppearance, NSAppearanceCustomization as _, NSAppearanceNameAqua,
        NSAppearanceNameDarkAqua, NSAutoresizingMaskOptions, NSGlassEffectView, NSView,
        NSWorkspace,
    };

    /// False before macOS 26 and in a window without a screen.
    pub fn is_supported(window: &Window) -> bool {
        objc2::available!(macos = 26.0) && window.enable_window_composition().is_ok()
    }

    /// Whether the user lets things shine through, and nothing stands in the way.
    pub fn is_wanted(cx: &App) -> bool {
        !super::WithoutGlass::is_held(cx)
            && !NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceTransparency()
    }

    pub fn on_glass(field: impl IntoElement, radius: Pixels) -> AnyElement {
        OnGlass {
            field: field.into_any_element(),
            radius,
        }
        .into_any_element()
    }

    struct OnGlass {
        field: AnyElement,
        radius: Pixels,
    }

    /// Exists for as long as the field is on screen.
    struct Glass {
        surface: WindowCompositionSurface,
        above: CompositionSurfaceId,
        view: Retained<NSGlassEffectView>,
        dark: Option<bool>,
        window: AnyWindowHandle,
        cx: AsyncApp,
    }

    impl Glass {
        fn new(radius: Pixels, window: &Window, cx: &App) -> Result<Self> {
            let composition = window.enable_window_composition()?;
            let mtm = MainThreadMarker::new().expect("GPUI draws on the main thread");
            let surface = composition.create_native_surface()?;
            let host = surface.platform_surface()?.platform_handle()?;
            let host = host.downcast::<usize>().expect("a view on macOS");
            // SAFETY: GPUI Fast hands out a live NSView, which `surface` keeps alive.
            let host = unsafe { &*(*host as *const NSView) };
            let view =
                NSGlassEffectView::initWithFrame(NSGlassEffectView::alloc(mtm), host.bounds());
            view.setCornerRadius(radius.into());
            view.setContentView(Some(&NSView::new(mtm)));
            view.setAutoresizingMask(
                NSAutoresizingMaskOptions::ViewWidthSizable
                    | NSAutoresizingMaskOptions::ViewHeightSizable,
            );
            host.addSubview(&view);
            // The frame being drawn began without it.
            window.on_next_frame(|window, _| window.refresh());
            Ok(Self {
                above: composition.overlay_surface(),
                surface,
                view,
                dark: None,
                window: window.window_handle(),
                cx: cx.to_async(),
            })
        }

        fn place(&mut self, bounds: Bounds<Pixels>, window: &Window, cx: &App) -> Result<()> {
            let dark = cx.theme().is_dark();
            if self.dark.replace(dark) != Some(dark) {
                // SAFETY: AppKit's own constants.
                let name = unsafe {
                    match dark {
                        true => NSAppearanceNameDarkAqua,
                        false => NSAppearanceNameAqua,
                    }
                };
                let appearance = NSAppearance::appearanceNamed(name);
                self.view.setAppearance(appearance.as_deref());
            }
            let bounds = bounds.to_device_pixels(window.scale_factor());
            self.surface.platform_surface()?.set_bounds(bounds)
        }
    }

    impl Drop for Glass {
        fn drop(&mut self) {
            if let Ok(surface) = self.surface.platform_surface() {
                let _ = surface.set_visible(false);
            }
            let (window, id) = (self.window, self.surface.id());
            // The window is busy drawing. Until it draws again, it keeps the place for the
            // glass and lets no click through.
            self.cx
                .spawn(async move |cx| {
                    let _ = window.update(cx, |_, window, _| {
                        let _ = window
                            .enable_window_composition()
                            .and_then(|composition| composition.remove_surface(id));
                        window.refresh();
                    });
                })
                .detach();
        }
    }

    impl Element for OnGlass {
        type RequestLayoutState = ();
        /// Where the field is drawn, unless there is no glass after all.
        type PrepaintState = Option<CompositionSurfaceId>;

        fn id(&self) -> Option<ElementId> {
            Some("glass".into())
        }

        fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
            None
        }

        fn request_layout(
            &mut self,
            _: Option<&GlobalElementId>,
            _: Option<&InspectorElementId>,
            window: &mut Window,
            cx: &mut App,
        ) -> (LayoutId, ()) {
            (self.field.request_layout(window, cx), ())
        }

        fn prepaint(
            &mut self,
            id: Option<&GlobalElementId>,
            _: Option<&InspectorElementId>,
            bounds: Bounds<Pixels>,
            _: &mut (),
            window: &mut Window,
            cx: &mut App,
        ) -> Self::PrepaintState {
            let id = id.expect("it has an id");
            let above = window.with_element_state(id, |glass: Option<Option<Glass>>, window| {
                let mut glass = glass.unwrap_or_else(|| {
                    Glass::new(self.radius, window, cx)
                        .inspect_err(|e| tracing::warn!("no glass under the composer: {e:#}"))
                        .ok()
                });
                if let Some(glass) = &mut glass
                    && let Err(e) = glass.place(bounds, window, cx)
                {
                    tracing::warn!("the glass under the composer cannot move: {e:#}");
                }
                (glass.as_ref().map(|glass| glass.above), glass)
            });
            let field = &mut self.field;
            let _ = match above {
                Some(above) => window
                    .with_composition_surface(above, |window| field.prepaint(window, cx))
                    .expect("a window always has its upper surface"),
                None => field.prepaint(window, cx),
            };
            above
        }

        fn paint(
            &mut self,
            _: Option<&GlobalElementId>,
            _: Option<&InspectorElementId>,
            bounds: Bounds<Pixels>,
            _: &mut (),
            above: &mut Self::PrepaintState,
            window: &mut Window,
            cx: &mut App,
        ) {
            match *above {
                Some(above) => window
                    .with_composition_surface(above, |window| self.field.paint(window, cx))
                    .expect("a window always has its upper surface"),
                None => {
                    window.paint_quad(fill(bounds, cx.hush().card).corner_radii(self.radius));
                    self.field.paint(window, cx);
                }
            }
        }
    }
}
