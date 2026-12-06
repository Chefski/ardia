use std::cell::RefCell;
use std::collections::HashMap;

use ardia_theme::layout::DEFAULT_WINDOW_CORNER_RADIUS;
use ardia_ui::WindowCorner;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Sample {
    window: usize,
    full_screen: bool,
    radius: Option<f64>,
}

thread_local! {
    static WINDOWED: RefCell<HashMap<usize, f32>> = RefCell::new(HashMap::new());
}

fn plausible(radius: Option<f64>) -> Option<f32> {
    radius
        .filter(|radius| radius.is_finite() && (0.0..100.0).contains(radius))
        .map(|radius| radius as f32)
}

fn corner_of(sample: Sample, windowed: &mut HashMap<usize, f32>) -> WindowCorner {
    if sample.full_screen {
        let kept = windowed
            .get(&sample.window)
            .copied()
            .unwrap_or(DEFAULT_WINDOW_CORNER_RADIUS);
        return WindowCorner {
            current: 0.0,
            windowed: kept,
        };
    }
    let radius = plausible(sample.radius).unwrap_or(DEFAULT_WINDOW_CORNER_RADIUS);
    windowed.insert(sample.window, radius);
    WindowCorner::same(radius)
}

pub fn corner(window: &gpui::Window) -> Option<WindowCorner> {
    let sample = platform::sample(window)?;
    Some(WINDOWED.with(|windowed| corner_of(sample, &mut windowed.borrow_mut())))
}

#[cfg(target_os = "macos")]
mod platform {
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{msg_send, sel};
    use objc2_foundation::MainThreadMarker;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    use super::Sample;

    const FULL_SCREEN_MASK: usize = 1 << 14;

    fn effective_radius(view: &AnyObject) -> Option<f64> {
        unsafe {
            let answers: Bool = msg_send![view, respondsToSelector: sel!(effectiveCornerRadii)];
            if !answers.as_bool() {
                return None;
            }
            let radii: Option<Retained<AnyObject>> = msg_send![view, effectiveCornerRadii];
            let radii = radii?;
            let left: f64 = msg_send![&*radii, bottomLeft];
            let right: f64 = msg_send![&*radii, bottomRight];
            Some(left.max(right))
        }
    }

    pub(super) fn sample(window: &gpui::Window) -> Option<Sample> {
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
            let content: *mut AnyObject = msg_send![ns_window, contentView];
            let content = content.as_ref();
            let frame = content.and_then(|content| {
                let frame: *mut AnyObject = msg_send![content, superview];
                frame.as_ref()
            });
            let radius = content
                .and_then(effective_radius)
                .or_else(|| frame.and_then(effective_radius));
            Some(Sample {
                window: std::ptr::from_ref(ns_window) as usize,
                full_screen: style & FULL_SCREEN_MASK != 0,
                radius,
            })
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    pub(super) fn sample(window: &gpui::Window) -> Option<super::Sample> {
        Some(super::Sample {
            window: 0,
            full_screen: window.is_fullscreen(),
            radius: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(window: usize, full_screen: bool, radius: Option<f64>) -> Sample {
        Sample {
            window,
            full_screen,
            radius,
        }
    }

    #[test]
    fn each_window_keeps_its_own_windowed_corner_for_full_screen() {
        let mut windowed = HashMap::new();
        assert_eq!(
            corner_of(sample(1, false, Some(16.0)), &mut windowed),
            WindowCorner::same(16.0)
        );
        assert_eq!(
            corner_of(sample(2, false, Some(26.0)), &mut windowed),
            WindowCorner::same(26.0)
        );
        assert_eq!(
            corner_of(sample(1, true, Some(0.0)), &mut windowed),
            WindowCorner {
                current: 0.0,
                windowed: 16.0
            }
        );
        assert_eq!(
            corner_of(sample(2, true, None), &mut windowed),
            WindowCorner {
                current: 0.0,
                windowed: 26.0
            }
        );
        assert_eq!(
            corner_of(sample(1, false, Some(12.0)), &mut windowed),
            WindowCorner::same(12.0)
        );
        assert_eq!(
            corner_of(sample(1, true, None), &mut windowed),
            WindowCorner {
                current: 0.0,
                windowed: 12.0
            }
        );
    }

    #[test]
    fn an_unreadable_corner_falls_back_to_16_points() {
        let mut windowed = HashMap::new();
        for radius in [None, Some(f64::NAN), Some(-4.0), Some(400.0)] {
            assert_eq!(
                corner_of(sample(7, false, radius), &mut windowed),
                WindowCorner::same(16.0),
                "{radius:?}"
            );
        }
        assert_eq!(
            corner_of(sample(8, true, None), &mut windowed),
            WindowCorner {
                current: 0.0,
                windowed: 16.0
            }
        );
        assert_eq!(
            corner_of(sample(9, false, Some(0.0)), &mut windowed),
            WindowCorner::same(0.0)
        );
    }
}
