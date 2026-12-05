use td_core::Settings;
use td_core::deck_idle::{
    ClockEpoch, ClockTime, DeckIdle, DeckIdleSettings, DeckState, IdleFace, TouchOutcome,
};

const CLOCK: DeckState = DeckState::Idle(IdleFace::Clock);
const PHOTO: DeckState = DeckState::Idle(IdleFace::Photo);

#[test]
fn ordinary_idle_counts_from_the_last_touch() {
    // power.c: step measures from touch activity and uses the ordinary timeout
    // with photo mode off. The Virtual Device shows a clock at that deadline.
    let settings = DeckIdleSettings {
        idle_timeout_s: 5,
        ..DeckIdleSettings::default()
    };
    let mut idle = DeckIdle::new(settings, 1_000);
    assert_eq!(idle.touch(5_000), TouchOutcome::Pass);
    idle.tick(9_999);
    assert_eq!(idle.state(), DeckState::Active);
    idle.tick(10_000);
    assert_eq!(idle.state(), CLOCK);
    idle.photo_arrived(10_001);
    assert_eq!(idle.state(), CLOCK);
}

#[test]
fn photo_mode_uses_its_own_timeout_and_falls_back_to_clock() {
    // power.c: step uses the photo timeout with photo mode on. ui_idle.c:
    // ui_idle_picture refuses photos while awake and refresh_locked picks the face.
    // td_idle.c: td_idle_face falls back if the image is missing or the link stops.
    let settings = DeckIdleSettings {
        idle_timeout_s: 2,
        photo_frame_enabled: true,
        photo_timeout_s: 10,
        ..DeckIdleSettings::default()
    };
    let mut idle = DeckIdle::new(settings, 0);
    idle.photo_arrived(2_000);
    idle.tick(9_999);
    assert_eq!(idle.state(), DeckState::Active);
    idle.tick(10_000);
    assert_eq!(idle.state(), CLOCK);
    idle.photo_arrived(10_001);
    assert_eq!(idle.state(), PHOTO);
    idle.photos_stopped();
    assert_eq!(idle.state(), CLOCK);
    idle.tick(10_002);
    assert_eq!(idle.state(), CLOCK);
    idle.photo_arrived(10_003);
    assert_eq!(idle.state(), PHOTO);
}

#[test]
fn a_photo_goes_stale_two_intervals_after_the_latest_arrival() {
    // td_idle.c: td_idle_face shows the clock at the two-interval threshold.
    let settings = DeckIdleSettings {
        photo_frame_enabled: true,
        photo_timeout_s: 10,
        photo_interval_s: 5,
        ..DeckIdleSettings::default()
    };
    let mut idle = DeckIdle::new(settings, 0);
    idle.tick(10_000);
    idle.photo_arrived(10_000);
    idle.photo_arrived(15_000);
    idle.tick(24_999);
    assert_eq!(idle.state(), PHOTO);
    idle.tick(25_000);
    assert_eq!(idle.state(), CLOCK);
}

#[test]
fn waking_eats_the_first_contact_and_discards_its_idle_session_photo() {
    // power.c: step eats the wake contact. ui_idle.c: tick drops the old photo
    // when the idle face goes down.
    let settings = DeckIdleSettings {
        photo_frame_enabled: true,
        photo_timeout_s: 10,
        ..DeckIdleSettings::default()
    };
    let mut idle = DeckIdle::new(settings, 0);
    idle.tick(10_000);
    idle.photo_arrived(10_001);
    assert_eq!(idle.state(), PHOTO);
    assert_eq!(idle.touch(10_002), TouchOutcome::SwallowedToWake);
    assert_eq!(idle.state(), DeckState::Active);
    assert_eq!(idle.touch(10_500), TouchOutcome::Pass);
    idle.tick(20_499);
    assert_eq!(idle.state(), DeckState::Active);
    idle.tick(20_500);
    assert_eq!(idle.state(), CLOCK);
}

#[test]
fn disabling_photo_mode_ends_its_idle_session_and_restarts_the_timer() {
    // power.c: power_set_photo_idle clears the photo face and re-arms idle on
    // disable. The Virtual Device shows its ordinary clock when that timer elapses.
    let mut settings = DeckIdleSettings {
        idle_timeout_s: 3,
        photo_frame_enabled: true,
        photo_timeout_s: 10,
        ..DeckIdleSettings::default()
    };
    let mut idle = DeckIdle::new(settings, 0);
    idle.tick(10_000);
    idle.photo_arrived(10_001);
    assert_eq!(idle.state(), PHOTO);
    settings.photo_frame_enabled = false;
    idle.set_settings(settings, 11_000);
    assert_eq!(idle.state(), DeckState::Active);
    idle.tick(13_999);
    assert_eq!(idle.state(), DeckState::Active);
    idle.tick(14_000);
    assert_eq!(idle.state(), CLOCK);
}

#[test]
fn the_display_sleeps_only_after_the_face_has_been_visible_long_enough() {
    // Virtual Device sleep timer. power.c: step supplies the dark-screen touch
    // rule, and power_set_idle_timeout_s changes the timer without waking the screen.
    let mut settings = DeckIdleSettings {
        photo_frame_enabled: true,
        photo_timeout_s: 10,
        sleep_after_s: 3,
        ..DeckIdleSettings::default()
    };
    let mut idle = DeckIdle::new(settings, 0);
    idle.tick(20_000);
    assert_eq!(idle.state(), CLOCK);
    idle.photo_arrived(22_000);
    idle.tick(22_999);
    assert_eq!(idle.state(), PHOTO);
    idle.tick(23_000);
    assert_eq!(idle.state(), DeckState::Asleep);

    settings.photo_frame_enabled = false;
    settings.sleep_after_s = 0;
    idle.set_settings(settings, 23_001);
    idle.set_clock(
        ClockEpoch {
            unix_s: 0,
            offset_min: 0,
        },
        23_002,
    );
    idle.photo_arrived(23_003);
    idle.photos_stopped();
    assert_eq!(idle.state(), DeckState::Asleep);
    assert_eq!(idle.touch(23_004), TouchOutcome::SwallowedToWake);
    assert_eq!(idle.state(), DeckState::Active);
    assert_eq!(idle.touch(23_500), TouchOutcome::Pass);
}

#[test]
fn a_zero_sleep_timeout_keeps_the_idle_face_visible() {
    // power.c: step keeps the Firmware display lit during photo idle. Zero
    // preserves that behavior despite the Virtual Device's new sleep option.
    let settings = DeckIdleSettings {
        photo_frame_enabled: true,
        photo_timeout_s: 10,
        sleep_after_s: 0,
        ..DeckIdleSettings::default()
    };
    let mut idle = DeckIdle::new(settings, 0);
    idle.tick(10_000);
    idle.tick(1_000_000);
    assert_eq!(idle.state(), CLOCK);
}

#[test]
fn brightness_maps_to_black_overlay_opacity() {
    // Virtual Device overlay. The hardware equivalent in power.c: run switches
    // the backlight. The overlay scales brightness across the whole display.
    let mut settings = DeckIdleSettings::default();
    let mut idle = DeckIdle::new(settings, 0);
    for (brightness, alpha) in [(100, 0.0), (75, 0.25), (50, 0.5), (0, 1.0)] {
        settings.brightness = brightness;
        idle.set_settings(settings, 1);
        assert_eq!(idle.dim_alpha(), alpha);
    }
    idle.tick(u64::from(settings.idle_timeout_s) * 1_000);
    assert_eq!(idle.state(), CLOCK);
    assert_eq!(idle.dim_alpha(), 1.0);
}

#[test]
fn a_zero_idle_timeout_uses_the_device_settings_default() {
    // td_settings.c: td_settings_parse replaces an invalid zero timeout with
    // the default. power.c: power_set_idle_timeout_s rejects zero on a live Device.
    let settings = DeckIdleSettings {
        idle_timeout_s: 0,
        ..DeckIdleSettings::default()
    };
    let mut idle = DeckIdle::new(settings, 0);
    let default_ms = u64::from(Settings::default().idle_timeout_s) * 1_000;
    idle.tick(default_ms - 1);
    assert_eq!(idle.state(), DeckState::Active);
    idle.tick(default_ms);
    assert_eq!(idle.state(), CLOCK);
}

#[test]
fn clock_uses_monotonic_elapsed_time_and_wraps_local_midnight() {
    // td_idle.c: td_clock_set and td_clock_text use monotonic elapsed time,
    // apply the UTC offset and leave the time unset until the first sync.
    let mut idle = DeckIdle::new(DeckIdleSettings::default(), 0);
    assert_eq!(idle.clock_time(999), None);
    idle.set_clock(
        ClockEpoch {
            unix_s: 59,
            offset_min: -1,
        },
        1_000,
    );
    assert_eq!(
        idle.clock_time(1_999),
        Some(ClockTime {
            hour: 23,
            minute: 59
        })
    );
    assert_eq!(
        idle.clock_time(2_000),
        Some(ClockTime { hour: 0, minute: 0 })
    );
}
