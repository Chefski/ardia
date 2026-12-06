use std::sync::atomic::{AtomicU32, Ordering};

static MEASURED: AtomicU32 = AtomicU32::new(0);

fn remembered() -> Option<f32> {
    let radius = f32::from_bits(MEASURED.load(Ordering::Relaxed));
    (radius > 0.0).then_some(radius)
}

fn remember(measured: Option<f64>) -> Option<f32> {
    let radius = measured
        .filter(|radius| radius.is_finite() && *radius > 0.0 && *radius < 100.0)
        .map(|radius| radius as f32)?;
    MEASURED.store(radius.to_bits(), Ordering::Relaxed);
    Some(radius)
}

pub fn radius(window: &gpui::Window) -> Option<f32> {
    remembered().or_else(|| remember(platform::measure(window)))
}

#[cfg(target_os = "macos")]
mod platform {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{msg_send, sel};
    use objc2_foundation::MainThreadMarker;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    const FULL_SCREEN_MASK: usize = 1 << 14;

    pub fn measure(window: &gpui::Window) -> Option<f64> {
        MainThreadMarker::new()?;
        let handle = HasWindowHandle::window_handle(window).ok()?;
        let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
            return None;
        };
        let view = appkit.ns_view.as_ptr().cast::<AnyObject>();
        unsafe {
            let ns_window: *mut AnyObject = msg_send![view, window];
            let ns_window = ns_window.as_ref()?;
            let style: usize = msg_send![ns_window, styleMask];
            if style & FULL_SCREEN_MASK != 0 {
                return None;
            }
            let content: *mut AnyObject = msg_send![ns_window, contentView];
            let content = content.as_ref()?;
            let frame: *mut AnyObject = msg_send![content, superview];
            let frame = frame.as_ref()?;
            let answers: Bool = msg_send![frame, respondsToSelector: sel!(cornerRadius)];
            if !answers.as_bool() {
                return None;
            }
            let radius: f64 = msg_send![frame, cornerRadius];
            Some(radius)
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    pub fn measure(_window: &gpui::Window) -> Option<f64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plausible_window_corner_is_kept() {
        assert_eq!(remember(None), None);
        assert_eq!(remember(Some(0.0)), None);
        assert_eq!(remember(Some(-4.0)), None);
        assert_eq!(remember(Some(f64::NAN)), None);
        assert_eq!(remember(Some(400.0)), None);
        assert_eq!(remember(Some(16.0)), Some(16.0));
        assert_eq!(remembered(), Some(16.0));
    }
}
