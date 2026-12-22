//! Slint draws the title bar, delegates movement to winit and keeps the system
//! icon resources for the Windows task switcher and taskbar.
/// Keep the supplied SVG intact. Only qualify its shorthand XML namespace
/// for Slint's SVG parser. The seven original polygons retain their fills.
pub(crate) fn brand_icon() -> crate::Result<slint::Image> {
    Ok(slint::Image::load_from_svg_data(include_bytes!(
        "../assets/gume-logo.svg"
    ))?)
}

#[cfg(windows)]
mod win {
    use slint::winit_030::winit::{
        dpi::PhysicalSize,
        platform::windows::{IconExtWindows, WindowAttributesExtWindows},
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

    fn appearance(attrs: WindowAttributes, use_app_colors: bool) -> WindowAttributes {
        let attrs = attrs.with_decorations(false);
        if use_app_colors {
            attrs.with_theme(Some(Theme::Dark))
        } else {
            attrs
        }
    }

    pub(super) fn native(attrs: WindowAttributes) -> WindowAttributes {
        let mut attrs = appearance(attrs, use_app_colors());
        // Preserve both ICO resources. The Slint header uses the standalone SVG.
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
        fn faceted_logo_keeps_its_vector_size_and_palette() {
            let svg = include_str!("../assets/gume-logo.svg");
            assert!(svg.contains(r#"xmlns="http://www.w3.org/2000/svg""#));
            assert!(!svg.contains("<image") && !svg.contains("<rect"));
            let polys: Vec<Vec<(f32, f32)>> = svg
                .split("points=\"")
                .skip(1)
                .map(|p| {
                    p.split('"')
                        .next()
                        .unwrap()
                        .split_whitespace()
                        .map(|pair| {
                            let (x, y) = pair.split_once(',').unwrap();
                            (x.parse().unwrap(), y.parse().unwrap())
                        })
                        .collect()
                })
                .collect();
            assert_eq!(polys.len(), 11);
            let visible = |x, y| {
                polys.iter().any(|p| {
                    p.iter().zip(p.iter().cycle().skip(1)).fold(
                        false,
                        |inside, (&(ax, ay), &(bx, by))| {
                            inside
                                ^ ((ay > y) != (by > y)
                                    && x < (bx - ax) * (y - ay) / (by - ay) + ax)
                        },
                    )
                })
            };
            for (x, y) in [(14., 18.), (23., 24.), (7., 58.), (63., 47.), (96., 77.)] {
                assert!(visible(x, y), "missing silver at {x},{y}");
            }
            for (x, y) in [(0.5, 0.5), (12., 95.), (19., 88.), (45., 43.), (103., 103.)] {
                assert!(!visible(x, y), "expected transparency at {x},{y}");
            }
            for color in [
                "#F4F4F5", "#E4E4E7", "#9CA3AF", "#A1A1AA", "#71717A", "#D4D4D8",
            ] {
                assert!(svg.contains(color));
            }
            let image = super::super::brand_icon().unwrap();
            assert_eq!((image.size().width, image.size().height), (104, 104));
            let rendered = image.to_rgba8().expect("SVG must rasterize");
            let alpha = |x: usize, y: usize| rendered.as_slice()[y * 104 + x].a;
            for (x, y) in [(14, 18), (8, 58), (68, 46), (89, 82)] {
                assert_eq!(alpha(x, y), 255, "opaque witness {x},{y}");
            }
            for (x, y) in [(1, 1), (12, 94), (19, 88), (48, 31), (103, 103)] {
                assert_eq!(alpha(x, y), 0, "transparent witness {x},{y}");
            }
        }

        #[test]
        fn integrated_title_bar_keeps_window_actions_and_resize() {
            for colors in [true, false] {
                let attrs = appearance(WindowAttributes::default(), colors);
                assert!(!attrs.decorations && attrs.resizable);
                assert_eq!(attrs.enabled_buttons, WindowButtons::all());
            }
        }

        #[test]
        fn native_caption_group_has_exact_alpha_frames_and_loads_at_small_icon_sizes() {
            let bytes = include_bytes!("../Gume-caption.ico");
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
                assert_eq!(appearance(attrs, false).preferred_theme, theme);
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
