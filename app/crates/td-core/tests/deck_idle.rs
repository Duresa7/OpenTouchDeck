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
    assert_eq!(idle.touch_down(4_900), TouchOutcome::Pass);
    idle.touch_up(5_000);
    idle.tick(9_999);
    assert_eq!(idle.state(), DeckState::Active);
    idle.tick(10_000);
    assert_eq!(idle.state(), CLOCK);
    idle.photo_arrived(10_001);
    assert_eq!(idle.state(), CLOCK);
}

#[test]
fn a_held_contact_defers_idle_until_after_release() {
    // power.c: step measures touch activity throughout a contact and only
    // enters idle with no contact open.
    for photo_frame_enabled in [false, true] {
        let settings = DeckIdleSettings {
            idle_timeout_s: 10,
            photo_frame_enabled,
            photo_timeout_s: 10,
            ..DeckIdleSettings::default()
        };
        let mut idle = DeckIdle::new(settings, 0);
        assert_eq!(idle.touch_down(1_000), TouchOutcome::Pass);
        idle.tick(15_000);
        assert_eq!(idle.state(), DeckState::Active);
        idle.touch_up(16_000);
        idle.tick(25_999);
        assert_eq!(idle.state(), DeckState::Active);
        idle.tick(26_000);
        assert_eq!(idle.state(), CLOCK);
    }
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
fn resuming_photos_shows_the_retained_picture_only_while_fresh() {
    // ui_idle.c: refresh_locked and td_idle.c: td_idle_face hide the current
    // picture while offline and check its original age when the link returns.
    let settings = DeckIdleSettings {
        photo_frame_enabled: true,
        photo_timeout_s: 10,
        photo_interval_s: 5,
        ..DeckIdleSettings::default()
    };
    let mut idle = DeckIdle::new(settings, 0);
    idle.tick(10_000);
    idle.photo_arrived(10_000);
    idle.photos_stopped();
    idle.tick(19_998);
    assert_eq!(idle.state(), CLOCK);
    idle.photos_resumed(19_999);
    assert_eq!(idle.state(), PHOTO);
    idle.photos_stopped();
    idle.photos_resumed(20_000);
    assert_eq!(idle.state(), CLOCK);
}

#[test]
fn stopping_photos_while_active_leaves_the_idle_timer_alone() {
    // ui_idle.c: tick only consults link state through refresh_locked when
    // the idle face is up.
    let settings = DeckIdleSettings {
        photo_frame_enabled: true,
        photo_timeout_s: 10,
        ..DeckIdleSettings::default()
    };
    let mut idle = DeckIdle::new(settings, 0);
    idle.tick(9_999);
    idle.photos_stopped();
    assert_eq!(idle.state(), DeckState::Active);
    idle.tick(10_000);
    assert_eq!(idle.state(), CLOCK);
    idle.photo_arrived(10_001);
    assert_eq!(idle.state(), PHOTO);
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
    assert_eq!(idle.touch_down(10_002), TouchOutcome::Swallowed);
    assert_eq!(idle.state(), DeckState::Active);
    idle.touch_up(10_100);
    assert_eq!(idle.touch_down(10_400), TouchOutcome::Pass);
    idle.touch_up(10_500);
    idle.tick(20_499);
    assert_eq!(idle.state(), DeckState::Active);
    idle.tick(20_500);
    assert_eq!(idle.state(), CLOCK);
}

#[test]
fn each_swallowed_release_restarts_the_wake_guard() {
    // power.c: step eats a contact starting before guard_until_us and re-arms
    // the guard for 250 ms after each eaten contact's release.
    let settings = DeckIdleSettings {
        idle_timeout_s: 1,
        ..DeckIdleSettings::default()
    };
    let mut idle = DeckIdle::new(settings, 0);
    idle.tick(1_000);
    assert_eq!(idle.touch_down(1_000), TouchOutcome::Swallowed);
    idle.tick(2_000);
    assert_eq!(idle.state(), DeckState::Active);
    idle.touch_up(2_000);
    assert_eq!(idle.touch_down(2_249), TouchOutcome::Swallowed);
    idle.touch_up(2_300);
    assert_eq!(idle.touch_down(2_549), TouchOutcome::Swallowed);
    idle.touch_up(2_600);
    assert_eq!(idle.touch_down(2_850), TouchOutcome::Pass);
    idle.touch_up(2_900);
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
    assert_eq!(idle.touch_down(23_004), TouchOutcome::Swallowed);
    assert_eq!(idle.state(), DeckState::Active);
    idle.touch_up(23_100);
    assert_eq!(idle.touch_down(23_500), TouchOutcome::Pass);
    idle.touch_up(23_501);
}

#[test]
fn the_clock_can_sleep_with_the_photo_frame_off() {
    // power.c: step supplies the ordinary idle deadline when photo mode is
    // off. The Virtual Device shows a clock there before its sleep timeout.
    let settings = DeckIdleSettings {
        idle_timeout_s: 2,
        sleep_after_s: 3,
        ..DeckIdleSettings::default()
    };
    let mut idle = DeckIdle::new(settings, 0);
    idle.tick(2_000);
    assert_eq!(idle.state(), CLOCK);
    idle.tick(4_999);
    assert_eq!(idle.state(), CLOCK);
    idle.tick(5_000);
    assert_eq!(idle.state(), DeckState::Asleep);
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
}

#[test]
fn changing_only_the_ordinary_idle_timeout_restarts_the_timer() {
    // power.c: power_set_idle_timeout_s sets the timer's starting instant.
    let mut settings = DeckIdleSettings {
        idle_timeout_s: 5,
        ..DeckIdleSettings::default()
    };
    let mut idle = DeckIdle::new(settings, 0);
    settings.idle_timeout_s = 4;
    idle.set_settings(settings, 3_000);
    idle.tick(6_999);
    assert_eq!(idle.state(), DeckState::Active);
    idle.tick(7_000);
    assert_eq!(idle.state(), CLOCK);
}

#[test]
fn changing_only_the_photo_interval_restarts_the_timer() {
    // td_link_idle.c: apply calls power_set_photo_idle even when the interval
    // is the only change. power.c: power_set_photo_idle resets the timer.
    let mut settings = DeckIdleSettings {
        photo_frame_enabled: true,
        photo_timeout_s: 10,
        ..DeckIdleSettings::default()
    };
    let mut idle = DeckIdle::new(settings, 0);
    settings.photo_interval_s = 5;
    idle.set_settings(settings, 9_000);
    idle.tick(18_999);
    assert_eq!(idle.state(), DeckState::Active);
    idle.tick(19_000);
    assert_eq!(idle.state(), CLOCK);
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
fn out_of_range_photo_timeouts_and_intervals_use_the_defaults() {
    // td_link_idle.c: td_link_idle_set validates both ranges. As for the
    // ordinary idle timeout, the state machine substitutes defaults for bad values.
    for (photo_timeout_s, photo_interval_s) in [(9, 4), (86_401, 3_601)] {
        let defaults = DeckIdleSettings::default();
        let settings = DeckIdleSettings {
            photo_frame_enabled: true,
            photo_timeout_s,
            photo_interval_s,
            ..defaults
        };
        let mut idle = DeckIdle::new(settings, 0);
        let idle_at = u64::from(defaults.photo_timeout_s) * 1_000;
        idle.tick(idle_at - 1);
        assert_eq!(idle.state(), DeckState::Active);
        idle.tick(idle_at);
        assert_eq!(idle.state(), CLOCK);
        idle.photo_arrived(idle_at);

        idle.set_settings(
            DeckIdleSettings {
                photo_interval_s: 5,
                ..settings
            },
            idle_at,
        );
        idle.set_settings(settings, idle_at);
        let stale_at = idle_at + u64::from(defaults.photo_interval_s) * 2_000;
        idle.tick(stale_at - 1);
        assert_eq!(idle.state(), PHOTO);
        idle.tick(stale_at);
        assert_eq!(idle.state(), CLOCK);
    }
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
            minute: 59,
            second: 59,
            weekday: 3,
            day: 31,
            month: 12,
            year: 1969,
        })
    );
    assert_eq!(
        idle.clock_time(2_000),
        Some(ClockTime {
            hour: 0,
            minute: 0,
            second: 0,
            weekday: 4,
            day: 1,
            month: 1,
            year: 1970,
        })
    );
}

#[test]
fn a_positive_utc_offset_advances_the_local_clock() {
    // td_idle.c: td_clock_text adds positive offsets to UTC before wrapping.
    let mut idle = DeckIdle::new(DeckIdleSettings::default(), 0);
    idle.set_clock(
        ClockEpoch {
            unix_s: 86_399,
            offset_min: 90,
        },
        1_000,
    );
    assert_eq!(
        idle.clock_time(2_000),
        Some(ClockTime {
            hour: 1,
            minute: 30,
            second: 0,
            weekday: 5,
            day: 2,
            month: 1,
            year: 1970,
        })
    );
}
