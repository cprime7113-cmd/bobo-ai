//! Appearance only: Windows still owns the non-client area, buttons, hit testing,
//! system menu, Snap and DPI. No subclass, synthetic caption or borderless mode.
#[cfg(windows)]
mod win {
    use slint::winit_030::winit::{
        dpi::PhysicalSize,
        platform::windows::{Color, IconExtWindows, WindowAttributesExtWindows},
        window::{Icon, Theme, WindowAttributes},
    };
    use windows_sys::Win32::UI::{
        Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
        WindowsAndMessaging::{
            GetSystemMetrics, SM_CXSMICON, SM_CYSMICON, SPI_GETHIGHCONTRAST, SystemParametersInfoW,
        },
    };

    fn use_app_colors() -> bool {
        let mut hc = HIGHCONTRASTW {
            cbSize: size_of::<HIGHCONTRASTW>() as u32,
            dwFlags: 0,
            lpszDefaultScheme: std::ptr::null_mut(),
        };
        // SPI_GETHIGHCONTRAST writes into this stack record, synchronously.
        // If the system preference can't be read, keep the system appearance.
        let ok = unsafe {
            SystemParametersInfoW(SPI_GETHIGHCONTRAST, hc.cbSize, (&raw mut hc).cast(), 0)
        };
        ok != 0 && hc.dwFlags & HCF_HIGHCONTRASTON == 0
    }

    fn palette(attrs: WindowAttributes, use_app_colors: bool) -> WindowAttributes {
        if !use_app_colors {
            return attrs;
        }
        attrs
            .with_theme(Some(Theme::Dark))
            .with_title_background_color(Some(Color::from_rgb(0x17, 0x19, 0x1e)))
            .with_title_text_color(Color::from_rgb(0xe9, 0xe9, 0xec))
    }

    pub(super) fn native(attrs: WindowAttributes) -> WindowAttributes {
        let mut attrs = palette(attrs, use_app_colors());
        // Keep group 1 for the executable/taskbar mascot. The non-client title
        // uses group 2, a native-size amber mark, not a reduction of a 64px
        // indexed mascot. Windows continues to own the frame, focus and theme.
        let small_size = unsafe {
            PhysicalSize::new(
                u32::try_from(GetSystemMetrics(SM_CXSMICON))
                    .unwrap_or(16)
                    .max(1),
                u32::try_from(GetSystemMetrics(SM_CYSMICON))
                    .unwrap_or(16)
                    .max(1),
            )
        };
        if let Ok(small) = Icon::from_resource(2, Some(small_size)) {
            attrs = attrs.with_window_icon(Some(small));
        }
        if let Ok(big) = Icon::from_resource(1, Some(PhysicalSize::new(64, 64))) {
            attrs = attrs.with_taskbar_icon(Some(big));
        }
        attrs
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use slint::winit_030::winit::window::WindowButtons;

        #[test]
        fn native_caption_buttons_and_resize_survive_palette() {
            for colors in [true, false] {
                let attrs = palette(WindowAttributes::default(), colors);
                assert!(attrs.decorations && attrs.resizable);
                assert_eq!(attrs.enabled_buttons, WindowButtons::all());
            }
        }

        #[test]
        fn native_caption_group_has_exact_alpha_frames_and_loads_at_small_icon_sizes() {
            let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/bobo-neutral.ico"));
            let sizes = [16_u8, 20, 24, 28, 32, 36, 40, 48, 56, 64];
            assert_eq!(&bytes[..6], &[0, 0, 1, 0, sizes.len() as u8, 0]);
            for (index, size) in sizes.into_iter().enumerate() {
                let i = 6 + 16 * index;
                assert_eq!(&bytes[i..i + 8], &[size, size, 0, 0, 1, 0, 32, 0]);
                let off = u32::from_le_bytes(bytes[i + 12..i + 16].try_into().unwrap()) as usize;
                assert_eq!(&bytes[off..off + 8], b"\x89PNG\r\n\x1a\n");
                assert_eq!(&bytes[off + 24..off + 26], &[8, 6]); // 8-bit RGBA
                let side = u32::from(size);
                assert!(Icon::from_resource(2, Some(PhysicalSize::new(side, side))).is_ok());
            }
            assert!(Icon::from_resource(1, None).is_ok());
        }

        #[test]
        fn accessibility_branch_keeps_callers_theme() {
            for theme in [None, Some(Theme::Light), Some(Theme::Dark)] {
                let attrs = WindowAttributes::default().with_theme(theme);
                assert_eq!(palette(attrs, false).preferred_theme, theme);
            }
        }
    }
}

pub(crate) fn configure() -> Result<(), slint::PlatformError> {
    #[cfg(windows)]
    slint::BackendSelector::new()
        .with_winit_window_attributes_hook(win::native)
        .select()?;
    Ok(())
}
