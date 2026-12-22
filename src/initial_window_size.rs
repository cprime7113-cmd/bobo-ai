//! Fit the client to the Windows work area, including the integrated Slint title bar.
#[cfg(windows)]
mod win {
    use slint::winit_030::winit::{
        dpi::{LogicalSize, PhysicalSize},
        raw_window_handle::{HasWindowHandle, RawWindowHandle},
    };
    use windows_sys::Win32::{
        Foundation::HWND,
        Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
        },
    };

    const PREFERRED_LOGICAL: LogicalSize<f64> = LogicalSize::new(1284.0, 888.0);
    const MIN_LOGICAL: LogicalSize<f64> = LogicalSize::new(760.0, 560.0);

    fn is_default_client_size(actual: PhysicalSize<u32>, preferred: PhysicalSize<u32>) -> bool {
        // Slint rounds the preferred logical layout to physical pixels.
        actual.width.abs_diff(preferred.width) <= 2 && actual.height.abs_diff(preferred.height) <= 2
    }

    fn fitted_client(
        actual: PhysicalSize<u32>,
        decoration: PhysicalSize<u32>,
        work: PhysicalSize<u32>,
        minimum: PhysicalSize<u32>,
    ) -> PhysicalSize<u32> {
        let cap = |size: u32, frame: u32, available: u32, min: u32| {
            size.min(available.saturating_sub(frame).max(min))
        };
        PhysicalSize::new(
            cap(actual.width, decoration.width, work.width, minimum.width),
            cap(
                actual.height,
                decoration.height,
                work.height,
                minimum.height,
            ),
        )
    }

    pub(super) fn try_fit_initial(window: &slint::Window) -> bool {
        use slint::winit_030::WinitWindowAccessor;
        let scale = f64::from(window.scale_factor());
        if !scale.is_finite() || scale <= 0.0 {
            return true;
        }
        window
            .with_winit_window(|native| {
                if native.is_maximized() || native.fullscreen().is_some() {
                    return true;
                }
                let actual = native.inner_size();
                let preferred = PREFERRED_LOGICAL.to_physical(scale);
                if !is_default_client_size(actual, preferred) {
                    // Leave restored, manually adjusted, and OS-fitted sizes alone.
                    return false;
                }
                let Ok(handle) = native.window_handle() else {
                    return true;
                };
                let RawWindowHandle::Win32(handle) = handle.as_raw() else {
                    return true;
                };
                let hwnd = handle.hwnd.get() as HWND;
                // The current HWND chooses the monitor; its work area excludes the taskbar.
                // Winit and Win32 expose physical sizes here, including at non-default DPI.
                let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
                if monitor.is_null() {
                    return true;
                }
                let mut info = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if unsafe { GetMonitorInfoW(monitor, &raw mut info) } == 0 {
                    return true;
                }
                let Ok(available_width) =
                    u32::try_from(info.rcWork.right.saturating_sub(info.rcWork.left))
                else {
                    return true;
                };
                let Ok(available_height) =
                    u32::try_from(info.rcWork.bottom.saturating_sub(info.rcWork.top))
                else {
                    return true;
                };
                if available_width == 0 || available_height == 0 {
                    return true;
                }
                let outer = native.outer_size();
                let frame = PhysicalSize::new(
                    outer.width.saturating_sub(actual.width),
                    outer.height.saturating_sub(actual.height),
                );
                let fitted = fitted_client(
                    actual,
                    frame,
                    PhysicalSize::new(available_width, available_height),
                    MIN_LOGICAL.to_physical(scale),
                );
                if fitted != actual {
                    let _ = native.request_inner_size(fitted);
                }
                true
            })
            .unwrap_or(false)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn work_area_caps_the_default_client_without_changing_the_minimum() {
            let default = PREFERRED_LOGICAL.to_physical(1.0);
            let min = MIN_LOGICAL.to_physical(1.0);
            let frame = PhysicalSize::new(16, 39);
            assert_eq!(
                fitted_client(default, frame, PhysicalSize::new(1920, 1040), min),
                PhysicalSize::new(1284, 888)
            );
            assert_eq!(
                fitted_client(default, frame, PhysicalSize::new(1280, 720), min),
                PhysicalSize::new(1264, 681)
            );
            assert_eq!(
                fitted_client(default, frame, PhysicalSize::new(700, 500), min),
                PhysicalSize::new(760, 560)
            );
            assert!(!is_default_client_size(
                PhysicalSize::new(1080, 700),
                default
            ));
        }

        #[test]
        fn monitor_cap_uses_physical_pixels_at_non_default_dpi() {
            let desired = PREFERRED_LOGICAL.to_physical(1.5);
            assert_eq!(desired, PhysicalSize::new(1926, 1332));
            assert_eq!(
                fitted_client(
                    desired,
                    PhysicalSize::new(24, 54),
                    PhysicalSize::new(1920, 1040),
                    MIN_LOGICAL.to_physical(1.5),
                ),
                PhysicalSize::new(1896, 986)
            );
        }
    }
}

/// Wait briefly for the first native handle without replacing the drop/focus handler.
pub(crate) fn fit_initial_work_area(app: &crate::App) {
    #[cfg(windows)]
    {
        use slint::ComponentHandle;
        use std::time::Duration;

        fn retry(app: slint::Weak<crate::App>, attempts: u8) {
            slint::Timer::single_shot(Duration::from_millis(16), move || {
                let Some(window) = app.upgrade() else {
                    return;
                };
                if !win::try_fit_initial(window.window()) && attempts > 1 {
                    retry(app, attempts - 1);
                }
            });
        }

        retry(app.as_weak(), 3);
    }
    #[cfg(not(windows))]
    let _ = app;
}
