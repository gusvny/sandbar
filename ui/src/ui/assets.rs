//! The images embedded in the binary: the chevron and the gear (SVG) and the sandbar mark. GPUI draws SVGs
//! as a one-colour alpha mask, so the mark is drawn from its PNG (`logo.svg` is the source
//! of that PNG and of `icon.icns`; `icon.png` also becomes the Dock icon at run time).

use gpui::{Application, AssetSource, Result, SharedString};
use std::borrow::Cow;

pub struct Icons;

impl AssetSource for Icons {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(match path {
            "icons/chevron.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/icons/chevron.svg").as_slice())),
            "icons/gear.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/icons/gear.svg").as_slice())),
            "logo.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/logo.svg").as_slice())),
            "icon.png" => Some(Cow::Borrowed(include_bytes!("../../assets/icon.png").as_slice())),
            _ => None,
        })
    }

    fn list(&self, _: &str) -> Result<Vec<SharedString>> {
        Ok(vec![])
    }
}

pub fn with_icons(app: Application) -> Application {
    app.with_assets(Icons)
}

/// The sandbar mark as a 512 px PNG (`ui/assets/icon.png`).
pub const ICON_PNG: &[u8] = include_bytes!("../../assets/icon.png");

/// The mark as an in-memory image for the heading (decoded from the embedded PNG).
pub fn mark_image() -> gpui::ImageSource {
    gpui::ImageSource::Image(std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, ICON_PNG.to_vec())))
}

/// A quiet launch: an accessory process has no Dock icon and is never activated by the
/// window server, whatever windows it opens.
pub fn set_activation_policy_accessory() {
    #[cfg(target_os = "macos")]
    {
        use objc2::msg_send;
        use objc2::rc::Retained;
        use objc2::runtime::AnyClass;
        use objc2_app_kit::NSApplication;
        let Some(app_cls) = AnyClass::get(c"NSApplication") else { return };
        let app: Retained<NSApplication> = unsafe { msg_send![app_cls, sharedApplication] };
        // NSApplicationActivationPolicyAccessory = 1.
        let ok: bool = unsafe { msg_send![&*app, setActivationPolicy: 1i64] };
        let _ = ok;
    }
}

/// The window server's number of a window, for `screencapture -l`.
pub fn window_number(window: &gpui::Window) -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        use objc2::msg_send;
        use objc2::runtime::AnyObject;
        use raw_window_handle::HasWindowHandle;
        use raw_window_handle::RawWindowHandle;
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::AppKit(h) => {
                let view: &AnyObject = unsafe { &*h.ns_view.as_ptr().cast::<AnyObject>() };
                // The view's window, then its number.
                let win: *mut AnyObject = unsafe { msg_send![view, window] };
                if win.is_null() {
                    return None;
                }
                return Some(unsafe { msg_send![win, windowNumber] });
            }
            _ => return None,
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = window;
        None
    }
}

/// Give the running process its own Dock icon, after `Application::new`. GPUI 0.2.2 has no
/// API for this (it only sets the Dock *menu*), so on macOS the image is handed to
/// NSApplication directly. A
/// bundled `.app` would take its icon from `ui/assets/icon.icns` instead; a bare
/// executable (how the release is started today) has none, hence this call.
pub fn set_dock_icon() {
    #[cfg(target_os = "macos")]
    {
        use objc2::msg_send;
        use objc2::rc::Retained;
        use objc2::rc::Allocated;
        use objc2::runtime::AnyClass;
        use objc2_app_kit::{NSApplication, NSImage};
        use objc2_foundation::NSData;
        // Must run once the application object exists (GPUI's `Application::new` made it);
        // calling `NSApp()` before that trips GPUI's delegate ivar.
        let Some(app_cls) = AnyClass::get(c"NSApplication") else { return };
        let app: Retained<NSApplication> = unsafe { msg_send![app_cls, sharedApplication] };
        let data = NSData::with_bytes(ICON_PNG);
        // objc2-app-kit 0.3.2 declares no thread kind for NSImage, so `alloc` is not
        // reachable through its typed API; the two calls go through `msg_send!` instead.
        let Some(cls) = AnyClass::get(c"NSImage") else { return };
        let allocated: Allocated<NSImage> = unsafe { msg_send![cls, alloc] };
        let image: Option<Retained<NSImage>> = unsafe { msg_send![allocated, initWithData: &*data] };
        if let Some(image) = image {
            unsafe { app.setApplicationIconImage(Some(&image)) };
        }
    }
}
