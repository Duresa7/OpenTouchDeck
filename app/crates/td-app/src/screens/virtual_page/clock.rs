//! The Virtual Device page's screensaver clock: Face, Time, Show, Colour and Font on the
//! Screen tab, and the values the Virtual Device's idle overlay draws.
//!
//! td_core owns the rules (one font for every face, any `#rrggbb` colour with the old preset
//! keys still read, the last three custom colours kept, 12 or 24-hour following the locale
//! until changed, typed hex parsed or reverted). This module only converts between those
//! types and the Slint structs from `ui/clock.slint`, and keeps a colour drag from saving.

use std::rc::Rc;

use slint::{Color, Model, ModelRc, VecModel};

use super::{Change, Request, Screens};
use crate::AppWindow;
use td_core::deck_idle::clock::{ClockChoice, ClockColour, ClockLocale, ClockSettings};

fn color(colour: ClockColour) -> Color {
    Color::from_rgb_u8(colour.red(), colour.green(), colour.blue())
}

/// The Screen tab's view of the saved clock, with the locale's hour default filled in.
pub(crate) fn to_ui(settings: &ClockSettings, locale: ClockLocale) -> crate::ClockSettings {
    let choice = settings.choice(locale);
    let recent: Vec<Color> = settings
        .recent
        .as_slice()
        .iter()
        .map(|c| color(*c))
        .collect();
    crate::ClockSettings {
        face: choice.face.into(),
        hour24: choice.hour24,
        show_date: choice.show_date,
        show_seconds: choice.show_seconds,
        colour: choice.colour.into(),
        font: choice.font.into(),
        rgb: color(settings.colour),
        recent: ModelRc::from(Rc::new(VecModel::from(recent))),
        preview: false,
        keep_recent: false,
    }
}

pub(crate) fn from_ui(value: &crate::ClockSettings) -> ClockChoice {
    ClockChoice {
        face: value.face.to_string(),
        hour24: value.hour24,
        show_date: value.show_date,
        show_seconds: value.show_seconds,
        colour: value.colour.to_string(),
        font: value.font.to_string(),
        keep_recent: value.keep_recent,
    }
}

/// Whether two views show the same clock. Slint compares the recent list by identity.
fn same(a: &crate::ClockSettings, b: &crate::ClockSettings) -> bool {
    a.face == b.face
        && a.hour24 == b.hour24
        && a.show_date == b.show_date
        && a.show_seconds == b.show_seconds
        && a.colour == b.colour
        && a.font == b.font
        && a.rgb == b.rgb
        && a.recent.iter().eq(b.recent.iter())
}

/// Shows the saved clock on the Screen tab, leaving the window's value alone when nothing
/// changed, so an open colour picker isn't disturbed on every refresh.
pub(crate) fn show(ui: &AppWindow, settings: &ClockSettings, locale: ClockLocale) {
    let next = to_ui(settings, locale);
    if !same(&ui.get_virtual_clock(), &next) {
        ui.set_virtual_clock(next);
    }
}

/// The idle overlay's `clock-text`, `clock-settings` and `clock-moment` for `time`.
/// `clock-text` reads `--:--` until the first clock sync. Only the Windows deck draws it.
#[cfg(any(windows, test))]
pub(crate) fn overlay(
    settings: &ClockSettings,
    time: Option<td_core::deck_idle::ClockTime>,
    locale: ClockLocale,
) -> (
    slint::SharedString,
    crate::ClockSettings,
    crate::ClockMoment,
) {
    let text = settings.text(time, locale);
    let moment = crate::ClockMoment {
        time: text.time.as_str().into(),
        seconds: text.seconds.into(),
        meridiem: text.meridiem.into(),
        weekday: text.weekday.into(),
        weekday_short: text.weekday_short.into(),
        day: text.day.into(),
        date: text.date.into(),
        date_year: text.date_year.into(),
        hour: i32::from(text.hour),
        minute: i32::from(text.minute),
        second: i32::from(text.second),
    };
    (text.time.into(), to_ui(settings, locale), moment)
}

impl Screens {
    /// Applies a change from the Screen tab's clock controls and saves it. A colour drag
    /// (`preview`) shows on the Virtual Device without saving; its release saves.
    pub(crate) fn set_virtual_clock(&self, value: &crate::ClockSettings) {
        let Some(device) = self.selected_virtual() else {
            return;
        };
        let mut clock = self.virtual_clock(&device.id);
        clock.apply(&from_ui(value), td_virtual::system_clock_locale());
        if value.preview {
            self.virtual_page.send(Request::PreviewClock {
                id: device.id.clone(),
                clock,
            });
            return;
        }
        self.clear_virtual_notice(&device);
        self.change_virtual(&device, Change::Clock(clock));
    }

    /// The saved clock of this Virtual Device, or the default before the first read.
    pub(crate) fn virtual_clock(&self, id: &td_companion::devices::DeviceId) -> ClockSettings {
        self.virtual_page
            .data
            .lock()
            .saved
            .as_ref()
            .filter(|saved| saved.id == id.as_str())
            .map(|saved| saved.clock)
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use td_core::deck_idle::{
        ClockTime,
        clock::{ClockFaceKind, ClockFont},
    };

    const US: ClockLocale = ClockLocale {
        hour24: false,
        month_first: true,
    };

    #[test]
    fn the_screen_tab_round_trips_a_font_and_any_colour() {
        let mut settings = ClockSettings::default();
        let mut ui = to_ui(&settings, US);
        assert_eq!(ui.face, "big");
        assert!(!ui.hour24, "the US locale defaults to 12-hour");
        assert_eq!(ui.font, "archivo");
        assert_eq!(ui.colour, "#58A8FF");
        assert_eq!(ui.rgb, Color::from_rgb_u8(0x58, 0xa8, 0xff));
        assert_eq!(ui.recent.row_count(), 0);

        ui.font = "dseg7".into();
        ui.colour = "#b388ff".into();
        settings.apply(&from_ui(&ui), US);
        assert_eq!(settings.font(), ClockFont::Dseg7);

        // Another face keeps the font.
        let mut ui = to_ui(&settings, US);
        ui.face = "analogue".into();
        settings.apply(&from_ui(&ui), US);
        let ui = to_ui(&settings, US);
        assert_eq!(
            (ui.face.as_str(), ui.font.as_str(), ui.colour.as_str()),
            ("analogue", "dseg7", "#B388FF")
        );
        assert_eq!(settings.face, ClockFaceKind::Analogue);
    }

    #[test]
    fn closing_the_picker_keeps_the_colour_in_recent() {
        let mut settings = ClockSettings::default();
        let mut ui = to_ui(&settings, US);
        ui.colour = "#123456".into();
        ui.keep_recent = true;
        settings.apply(&from_ui(&ui), US);
        let ui = to_ui(&settings, US);
        assert_eq!(
            ui.recent.iter().collect::<Vec<_>>(),
            [Color::from_rgb_u8(0x12, 0x34, 0x56)]
        );
        assert!(same(&ui, &to_ui(&settings, US)));
    }

    #[test]
    fn the_overlay_formats_the_time_for_the_locale() {
        let time = ClockTime {
            hour: 13,
            minute: 5,
            second: 7,
            weekday: 0,
            day: 6,
            month: 12,
            year: 2026,
        };
        let (text, settings, moment) = overlay(&ClockSettings::default(), Some(time), US);
        assert_eq!(text, "1:05");
        assert_eq!(settings.face, "big");
        assert_eq!(moment.meridiem, "PM");
        assert_eq!(moment.date, "December 6");
        assert_eq!(moment.date_year, "December 6, 2026");
        assert_eq!((moment.hour, moment.minute, moment.second), (13, 5, 7));

        let (text, _, moment) = overlay(&ClockSettings::default(), None, US);
        assert_eq!(text, "--:--");
        assert_eq!(moment.date, "");
    }
}
