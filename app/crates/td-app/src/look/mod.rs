//! The platform's look beyond what Slint follows itself. Slint's Fluent style already tracks
//! light and dark and the accent colour (the DWM colour on Windows, the portal on Linux). This
//! adds the text size setting, contrast themes, the animations setting, Segoe UI Variable and,
//! on Windows 11, Mica.
use crate::{AppWindow, ContrastColors, Theme};
use slint::ComponentHandle;
use std::cell::{Cell, RefCell};

thread_local! {
    /// The last look's [`Look::reduce_motion`], for the other windows on the UI thread.
    static REDUCE_MOTION: Cell<bool> = const { Cell::new(false) };
    /// The last look's [`Look::high_contrast`], for secondary windows on the UI thread.
    static HIGH_CONTRAST: Cell<bool> = const { Cell::new(false) };
    /// The last look's system contrast colours, for secondary windows on the UI thread.
    static SYSTEM_CONTRAST: RefCell<Option<ContrastColors>> = const { RefCell::new(None) };
}

#[cfg(all(unix, not(target_vendor = "apple")))]
mod portal;
#[cfg(windows)]
mod win;

/// What the platform asks for.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Look {
    /// The text size setting; 1.0 is 100%.
    pub text_scale: f32,
    /// A contrast theme is on.
    pub high_contrast: bool,
    /// The system's contrast colours, where it has them (Windows).
    pub contrast: Option<ContrastColors>,
    /// The system's animations are off (Windows' "Animation effects", GNOME's
    /// `enable-animations`): motion is cut short or left out.
    pub reduce_motion: bool,
}
impl Default for Look {
    fn default() -> Self {
        Self {
            text_scale: 1.0,
            high_contrast: false,
            contrast: None,
            reduce_motion: false,
        }
    }
}

/// Windows offers 100% to 225% and GNOME 50% to 300%. Anything outside is a mistake.
fn text_scale(scale: f32) -> f32 {
    if scale.is_finite() {
        scale.clamp(0.5, 3.0)
    } else {
        1.0
    }
}

/// A mock build's text size for screenshots, from `TOUCHDECK_TEXT_SCALE`, so the desktop's own
/// setting can stay as it is.
fn scale_override() -> Option<f32> {
    #[cfg(all(feature = "mock", not(test)))]
    {
        std::env::var("TOUCHDECK_TEXT_SCALE")
            .ok()
            .and_then(|scale| scale.parse().ok())
    }
    #[cfg(any(not(feature = "mock"), test))]
    None
}

/// A mock build's light or dark scheme for screenshots, from `TOUCHDECK_SCHEME`.
pub(crate) fn scheme_override() -> Option<crate::prefs::Appearance> {
    #[cfg(all(feature = "mock", not(test)))]
    {
        match std::env::var("TOUCHDECK_SCHEME").ok()?.as_str() {
            "light" => Some(crate::prefs::Appearance::Light),
            "dark" => Some(crate::prefs::Appearance::Dark),
            _ => None,
        }
    }
    #[cfg(any(not(feature = "mock"), test))]
    None
}

/// A mock build's contrast theme for screenshots, from `TOUCHDECK_HIGH_CONTRAST=1`. The dark
/// fallback colours in theme.slint stand in for the system's.
fn contrast_override() -> bool {
    #[cfg(all(feature = "mock", not(test)))]
    {
        std::env::var("TOUCHDECK_HIGH_CONTRAST").is_ok_and(|value| value == "1")
    }
    #[cfg(any(not(feature = "mock"), test))]
    false
}

/// A mock build's animations setting for screenshots, from `TOUCHDECK_REDUCE_MOTION=1`.
fn motion_override() -> bool {
    #[cfg(all(feature = "mock", not(test)))]
    {
        std::env::var("TOUCHDECK_REDUCE_MOTION").is_ok_and(|value| value == "1")
    }
    #[cfg(any(not(feature = "mock"), test))]
    false
}

/// Mirrors the platform look (reduced motion and High contrast colours) onto the Virtual Device
/// window on the UI thread.
#[cfg(any(windows, test))]
pub(crate) fn apply_virtual(ui: &crate::VirtualWindow) {
    ui.set_reduce_motion(REDUCE_MOTION.get());
    let theme = ui.global::<Theme>();
    theme.set_high_contrast(HIGH_CONTRAST.get());
    SYSTEM_CONTRAST.with_borrow(|contrast| {
        theme.set_has_system_contrast(contrast.is_some());
        if let Some(colors) = contrast {
            theme.set_system_contrast(colors.clone());
        }
    });
}

pub(crate) fn apply(ui: &AppWindow, look: &Look) {
    let theme = ui.global::<Theme>();
    theme.set_text_scale(text_scale(scale_override().unwrap_or(look.text_scale)));
    let high_contrast = look.high_contrast || contrast_override();
    HIGH_CONTRAST.set(high_contrast);
    theme.set_high_contrast(high_contrast);
    SYSTEM_CONTRAST.replace(look.contrast.clone());
    theme.set_has_system_contrast(look.contrast.is_some());
    if let Some(colors) = &look.contrast {
        theme.set_system_contrast(colors.clone());
    }
    let reduce = look.reduce_motion || motion_override();
    REDUCE_MOTION.set(reduce);
    theme.set_reduce_motion(reduce);
}

/// Segoe UI Variable on Windows: its Text cut for body text, its Display cut for headings.
/// Elsewhere the desktop's UI font.
pub(crate) fn fonts(ui: &AppWindow) {
    #[cfg(windows)]
    {
        let theme = ui.global::<Theme>();
        theme.set_text_font("Segoe UI Variable Text".into());
        theme.set_display_font("Segoe UI Variable Display".into());
    }
    #[cfg(not(windows))]
    let _ = ui;
}

/// Selects Slint's platform. On Windows the window is created with the app icon from the
/// executable and, on Windows 11 22H2 and later, transparent so Mica can show behind it;
/// elsewhere Slint's default (or `SLINT_BACKEND`) applies.
pub fn init_platform() -> Result<(), slint::PlatformError> {
    #[cfg(windows)]
    {
        let mica = win::mica_supported();
        slint::BackendSelector::new()
            .with_winit_window_attributes_hook(move |attributes| {
                if crate::virtual_device::creating() {
                    return crate::virtual_device::inactive_attributes(attributes);
                }
                let attributes = win::with_app_icon(attributes);
                if mica {
                    attributes.with_transparent(true)
                } else {
                    attributes
                }
            })
            .select()
    }
    #[cfg(not(windows))]
    Ok(())
}

/// Follows the platform's settings until the returned value drops.
pub(crate) struct Watch {
    #[cfg(windows)]
    _settings: Option<win::Watch>,
}

pub(crate) fn watch(ui: &AppWindow) -> Watch {
    #[cfg(windows)]
    {
        apply(ui, &win::read());
        // Without the watch the window still opens with the right look; it only stops
        // following changes made while it runs.
        let settings = win::watch(ui.as_weak())
            .inspect_err(|error| {
                eprintln!("Open TouchDeck: cannot follow changes to Windows settings: {error}");
            })
            .ok();
        Watch {
            _settings: settings,
        }
    }
    #[cfg(all(unix, not(target_vendor = "apple")))]
    {
        portal::watch(ui.as_weak());
        Watch {}
    }
    #[cfg(not(any(windows, all(unix, not(target_vendor = "apple")))))]
    {
        let _ = ui;
        Watch {}
    }
}

/// Once the window exists: the app icon and, on Windows 11 22H2 and later, Mica; a solid
/// background elsewhere.
pub(crate) fn shown(ui: &AppWindow) {
    #[cfg(windows)]
    {
        win::app_icon(ui.window());
        let theme = ui.global::<Theme>();
        // A mock build that saves snapshots draws a solid background: a snapshot can't see Mica.
        let snapshots =
            cfg!(feature = "mock") && std::env::var_os("TOUCHDECK_SNAPSHOT_DIR").is_some();
        theme.set_backdrop(!snapshots && win::backdrop(ui.window(), theme.get_dark()));
    }
    #[cfg(not(windows))]
    let _ = ui;
}

/// Light and dark switched: Windows redraws Mica and the title bar to match.
pub(crate) fn dark_changed(ui: &AppWindow, dark: bool) {
    #[cfg(windows)]
    win::dark(ui.window(), dark);
    #[cfg(not(windows))]
    let _ = (ui, dark);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_scale_stays_in_the_range_platforms_offer() {
        assert_eq!(text_scale(1.0), 1.0);
        assert_eq!(text_scale(2.25), 2.25);
        assert_eq!(text_scale(0.1), 0.5);
        assert_eq!(text_scale(9.0), 3.0);
        assert_eq!(text_scale(f32::NAN), 1.0);
        assert_eq!(text_scale(f32::INFINITY), 1.0);
    }
}
