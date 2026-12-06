use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use slint::{
    ComponentHandle, LogicalPosition, PhysicalSize,
    platform::{Key, PointerEventButton, WindowEvent},
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};
use td_core::live::ScreenSize;

fn deck_window(w: u16, h: u16) -> crate::VirtualWindow {
    crate::ui_tests::init();
    let ui = crate::VirtualWindow::new().unwrap();
    let (deck, _carrier) = td_virtual::Deck::open(
        "020000000001".into(),
        "Desk".into(),
        ScreenSize { w, h },
        None,
    )
    .unwrap();
    super::render(&ui, &deck.view());
    ui.window()
        .set_size(PhysicalSize::new(u32::from(w), u32::from(h)));
    ui.show().unwrap();
    settle(&ui);
    ui
}

fn settle(ui: &crate::VirtualWindow) {
    ui.window().dispatch_event(WindowEvent::PointerMoved {
        position: LogicalPosition::new(-1.0, -1.0),
    });
}

fn advance(ui: &crate::VirtualWindow, millis: u64) {
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(millis));
    settle(ui);
}

fn labelled(ui: &crate::VirtualWindow, label: &str) -> Vec<ElementHandle> {
    ElementHandle::find_by_accessible_label(ui, label).collect()
}

fn button(ui: &crate::VirtualWindow, label: &str) -> ElementHandle {
    let found: Vec<_> = labelled(ui, label)
        .into_iter()
        .filter(|element| element.accessible_role() == Some(AccessibleRole::Button))
        .collect();
    assert_eq!(found.len(), 1, "button labelled {label:?}");
    found.into_iter().next().unwrap()
}

fn center(element: &ElementHandle) -> LogicalPosition {
    let pos = element.absolute_position();
    let size = element.size();
    LogicalPosition::new(pos.x + size.width / 2.0, pos.y + size.height / 2.0)
}

#[test]
fn an_interrupted_press_allows_the_next_right_click_without_a_left_button_up() {
    let ui = deck_window(800, 480);
    let requested = Rc::new(Cell::new(false));
    ui.on_controls_requested({
        let requested = requested.clone();
        move || requested.set(true)
    });
    let position = LogicalPosition::new(400.0, 300.0);
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position,
        button: PointerEventButton::Left,
    });
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position,
        button: PointerEventButton::Right,
    });
    assert!(!requested.get());
    super::cancel_pointer_grab(&ui);
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position,
        button: PointerEventButton::Right,
    });
    assert!(requested.get());
}

#[test]
fn an_interrupted_touch_does_not_tap_and_the_next_touch_taps() {
    use super::control_state::{PrimaryTouch, TouchPhase};

    let ui = deck_window(800, 480);
    let down = Rc::new(Cell::new(false));
    let taps = Rc::new(Cell::new(0));
    ui.on_touch_down({
        let down = down.clone();
        move |_, _| down.set(true)
    });
    ui.on_touch_cancel({
        let down = down.clone();
        move || down.set(false)
    });
    ui.on_touch_up({
        let down = down.clone();
        let taps = taps.clone();
        move |_, _| {
            if down.replace(false) {
                taps.set(taps.get() + 1);
            }
        }
    });
    let position = LogicalPosition::new(200.0, 150.0);
    let mut touch = PrimaryTouch::default();
    let send = |touch: &mut PrimaryTouch, id, phase| {
        if let Some(step) = touch.touch(id, phase) {
            super::forward_touch(&ui, step, position);
        }
    };

    send(&mut touch, 1, TouchPhase::Started);
    assert!(down.get());
    assert!(touch.interrupt(Some(1)));
    assert!(touch.finish(false));
    super::cancel_press(&ui);
    assert!(!down.get());
    send(&mut touch, 1, TouchPhase::Ended);
    assert_eq!(taps.get(), 0, "the interrupted contact tapped");

    send(&mut touch, 2, TouchPhase::Started);
    send(&mut touch, 2, TouchPhase::Ended);
    assert_eq!(taps.get(), 1, "the next contact didn't tap");

    // A contact that starts before the posted cancel runs still taps on its own.
    send(&mut touch, 3, TouchPhase::Started);
    assert!(touch.interrupt(Some(3)));
    send(&mut touch, 4, TouchPhase::Started);
    send(&mut touch, 4, TouchPhase::Ended);
    assert_eq!(taps.get(), 2);
}

#[test]
fn the_control_strip_buttons_exist_only_when_open_and_fire_their_callbacks() {
    let ui = deck_window(800, 480);
    for label in [
        "Floating window",
        "Full screen",
        "Hide",
        "Open app",
        "Close",
    ] {
        assert!(labelled(&ui, label).is_empty(), "closed strip has {label}");
    }

    let floated = Rc::new(Cell::new(0usize));
    let hidden = Rc::new(Cell::new(0usize));
    let opened = Rc::new(Cell::new(0usize));
    let dismissed = Rc::new(Cell::new(0usize));
    ui.on_float_chosen({
        let floated = floated.clone();
        move || floated.set(floated.get() + 1)
    });
    ui.on_hide_chosen({
        let hidden = hidden.clone();
        move || hidden.set(hidden.get() + 1)
    });
    ui.on_open_app_chosen({
        let opened = opened.clone();
        move || opened.set(opened.get() + 1)
    });
    ui.on_controls_dismissed({
        let dismissed = dismissed.clone();
        move || dismissed.set(dismissed.get() + 1)
    });

    ui.set_controls_open(true);
    settle(&ui);
    advance(&ui, 250);

    // On 800×480, one design px is 480/600 = 0.8 px, so 64 design px is 51.2 px.
    let min_target_h = 64.0 * 480.0 / 600.0;
    for label in ["Floating window", "Hide", "Open app", "Close"] {
        let el = button(&ui, label);
        assert_eq!(el.accessible_enabled(), Some(true), "{label}");
        assert!(
            el.size().height + 0.5 >= min_target_h,
            "{label} height {} < {min_target_h}",
            el.size().height
        );
        let left = el.absolute_position().x;
        let right = left + el.size().width;
        assert!(
            left >= 0.0 && right <= 800.5,
            "{label} spans {left}..{right} in 800 px window"
        );
    }
    assert!(labelled(&ui, "Full screen").is_empty());

    button(&ui, "Floating window").mock_single_click(PointerEventButton::Left);
    button(&ui, "Hide").mock_single_click(PointerEventButton::Left);
    button(&ui, "Open app").mock_single_click(PointerEventButton::Left);
    button(&ui, "Close").mock_single_click(PointerEventButton::Left);
    assert_eq!(floated.get(), 1);
    assert_eq!(hidden.get(), 1);
    assert_eq!(opened.get(), 1);
    assert_eq!(dismissed.get(), 1);

    ui.set_controls_open(false);
    settle(&ui);
    for label in [
        "Floating window",
        "Full screen",
        "Hide",
        "Open app",
        "Close",
    ] {
        assert!(
            labelled(&ui, label).is_empty(),
            "closing strip left {label} announced"
        );
    }
    advance(&ui, 200);
    for label in [
        "Floating window",
        "Full screen",
        "Hide",
        "Open app",
        "Close",
    ] {
        assert!(labelled(&ui, label).is_empty(), "closed strip has {label}");
    }
}

#[test]
fn floating_mode_shows_full_screen_enabled_only_with_can_full_screen_and_fits_320x240() {
    let ui = deck_window(320, 240);
    let full_screen = Rc::new(Cell::new(0usize));
    let dismissed = Rc::new(Cell::new(0usize));
    ui.on_full_screen_chosen({
        let full_screen = full_screen.clone();
        move || full_screen.set(full_screen.get() + 1)
    });
    ui.on_controls_dismissed({
        let dismissed = dismissed.clone();
        move || dismissed.set(dismissed.get() + 1)
    });

    ui.set_floating(true);
    ui.set_can_full_screen(false);
    ui.set_controls_open(true);
    settle(&ui);
    advance(&ui, 250);

    assert!(labelled(&ui, "Floating window").is_empty());
    let fs_btn = button(&ui, "Full screen");
    assert_eq!(fs_btn.accessible_enabled(), Some(false));
    fs_btn.mock_single_click(PointerEventButton::Left);
    assert_eq!(full_screen.get(), 0, "disabled Full screen must not fire");
    assert_eq!(
        dismissed.get(),
        0,
        "tapping a disabled strip button must not dismiss"
    );

    let min_target_h = 64.0 * 240.0 / 600.0;
    for label in ["Full screen", "Hide", "Open app", "Close"] {
        let el = button(&ui, label);
        let left = el.absolute_position().x;
        let right = left + el.size().width;
        assert!(
            left >= 0.0 && right <= 320.5,
            "320×240: {label} spans {left}..{right}"
        );
        assert!(
            el.size().height + 0.5 >= min_target_h,
            "320×240: {label} height {} < {min_target_h}",
            el.size().height
        );
    }

    ui.set_can_full_screen(true);
    settle(&ui);
    let fs_btn = button(&ui, "Full screen");
    assert_eq!(fs_btn.accessible_enabled(), Some(true));
    fs_btn.mock_single_click(PointerEventButton::Left);
    assert_eq!(full_screen.get(), 1);
}

#[test]
fn backdrop_press_dismisses_on_release_and_blocks_deck_tiles() {
    let ui = deck_window(800, 480);
    let touch_downs = Rc::new(Cell::new(0usize));
    let touch_ups = Rc::new(Cell::new(0usize));
    let dismissed = Rc::new(Cell::new(0usize));
    ui.on_touch_down({
        let touch_downs = touch_downs.clone();
        move |_, _| touch_downs.set(touch_downs.get() + 1)
    });
    ui.on_touch_up({
        let touch_ups = touch_ups.clone();
        move |_, _| touch_ups.set(touch_ups.get() + 1)
    });
    ui.on_controls_dismissed({
        let dismissed = dismissed.clone();
        move || dismissed.set(dismissed.get() + 1)
    });

    ui.set_controls_open(true);
    settle(&ui);
    advance(&ui, 250);

    // Click over a Tile below the strip.
    let tile_pos = LogicalPosition::new(400.0, 300.0);
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position: tile_pos,
        button: PointerEventButton::Left,
    });
    assert_eq!(touch_downs.get(), 0, "backdrop must absorb pointer-down");
    assert_eq!(
        dismissed.get(),
        0,
        "backdrop must wait for pointer-up before dismissing"
    );

    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position: tile_pos,
        button: PointerEventButton::Left,
    });
    assert_eq!(touch_downs.get(), 0, "nothing reaches deck touch-down");
    assert_eq!(touch_ups.get(), 0, "nothing reaches deck touch-up");
    assert_eq!(dismissed.get(), 1, "backdrop dismisses on pointer-up");
}

#[test]
fn controls_held_tracks_presses_on_backdrop_buttons_and_external_close() {
    let ui = deck_window(800, 480);
    let events = Rc::new(RefCell::new(Vec::<bool>::new()));
    ui.on_controls_held({
        let events = events.clone();
        move |held| events.borrow_mut().push(held)
    });

    ui.set_controls_open(true);
    settle(&ui);
    advance(&ui, 250);

    // Backdrop press down -> true, release -> false.
    let outside = LogicalPosition::new(400.0, 320.0);
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position: outside,
        button: PointerEventButton::Left,
    });
    assert_eq!(*events.borrow(), [true]);
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position: outside,
        button: PointerEventButton::Left,
    });
    assert_eq!(*events.borrow(), [true, false]);

    // Strip button press down -> true, release -> false.
    events.borrow_mut().clear();
    let hide_center = center(&button(&ui, "Hide"));
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position: hide_center,
        button: PointerEventButton::Left,
    });
    assert_eq!(*events.borrow(), [true]);
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position: hide_center,
        button: PointerEventButton::Left,
    });
    assert_eq!(*events.borrow(), [true, false]);

    // Closing externally while held still notifies false.
    events.borrow_mut().clear();
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position: outside,
        button: PointerEventButton::Left,
    });
    assert_eq!(*events.borrow(), [true]);
    ui.set_controls_open(false);
    settle(&ui);
    assert_eq!(*events.borrow(), [true, false]);
}

#[test]
fn right_click_requests_controls_unless_a_left_press_is_down() {
    let ui = deck_window(800, 480);
    let requested = Rc::new(Cell::new(0usize));
    let dismissed = Rc::new(Cell::new(0usize));
    let touch_downs = Rc::new(Cell::new(0usize));
    let weak = ui.as_weak();
    ui.on_controls_requested({
        let requested = requested.clone();
        move || {
            requested.set(requested.get() + 1);
            if let Some(ui) = weak.upgrade() {
                ui.set_controls_open(true);
            }
        }
    });
    ui.on_controls_dismissed({
        let dismissed = dismissed.clone();
        move || dismissed.set(dismissed.get() + 1)
    });
    ui.on_touch_down({
        let touch_downs = touch_downs.clone();
        move |_, _| touch_downs.set(touch_downs.get() + 1)
    });

    let pos = LogicalPosition::new(400.0, 260.0);

    // While a left/touch press is down, right-click is ignored.
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position: pos,
        button: PointerEventButton::Left,
    });
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position: pos,
        button: PointerEventButton::Right,
    });
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position: pos,
        button: PointerEventButton::Right,
    });
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position: pos,
        button: PointerEventButton::Left,
    });
    assert_eq!(touch_downs.get(), 1);
    assert_eq!(requested.get(), 0, "right-click ignored during left press");
    assert!(!ui.get_controls_open());

    // Normal right-click opens controls, and releasing the right button does not dismiss it.
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position: pos,
        button: PointerEventButton::Right,
    });
    settle(&ui);
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position: pos,
        button: PointerEventButton::Right,
    });
    assert_eq!(requested.get(), 1);
    assert!(ui.get_controls_open());
    assert_eq!(dismissed.get(), 0);
}

#[test]
fn escape_dismisses_the_open_strip_and_does_nothing_when_closed() {
    let ui = deck_window(800, 480);
    let dismissed = Rc::new(Cell::new(0usize));
    ui.on_controls_dismissed({
        let dismissed = dismissed.clone();
        move || dismissed.set(dismissed.get() + 1)
    });

    ui.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Escape.into(),
    });
    ui.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Escape.into(),
    });
    assert_eq!(dismissed.get(), 0, "Esc ignored when strip is closed");

    ui.set_controls_open(true);
    settle(&ui);
    ui.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Escape.into(),
    });
    ui.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Escape.into(),
    });
    assert_eq!(dismissed.get(), 1, "Esc dismisses open strip");
}

#[test]
fn first_open_hint_is_non_interactive_and_passes_input_through() {
    let ui = deck_window(800, 480);
    let hint_text = "Swipe down from the top or right-click for options";
    assert!(labelled(&ui, hint_text).is_empty());

    let touch_downs = Rc::new(Cell::new(0usize));
    let touch_ups = Rc::new(Cell::new(0usize));
    ui.on_touch_down({
        let touch_downs = touch_downs.clone();
        move |_, _| touch_downs.set(touch_downs.get() + 1)
    });
    ui.on_touch_up({
        let touch_ups = touch_ups.clone();
        move |_, _| touch_ups.set(touch_ups.get() + 1)
    });

    ui.set_hint_visible(true);
    settle(&ui);
    advance(&ui, 250);

    let found = labelled(&ui, hint_text);
    assert_eq!(found.len(), 1);
    let pos = center(&found[0]);
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position: pos,
        button: PointerEventButton::Left,
    });
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position: pos,
        button: PointerEventButton::Left,
    });
    assert_eq!(touch_downs.get(), 1, "hint must pass pointer-down to deck");
    assert_eq!(touch_ups.get(), 1, "hint must pass pointer-up to deck");
}

#[test]
fn fallback_handle_shows_only_with_show_handle_and_requests_controls() {
    let ui = deck_window(800, 480);
    assert!(labelled(&ui, "Show controls").is_empty());

    let requested = Rc::new(Cell::new(0usize));
    let touch_downs = Rc::new(Cell::new(0usize));
    ui.on_controls_requested({
        let requested = requested.clone();
        move || requested.set(requested.get() + 1)
    });
    ui.on_touch_down({
        let touch_downs = touch_downs.clone();
        move |_, _| touch_downs.set(touch_downs.get() + 1)
    });

    ui.set_show_handle(true);
    settle(&ui);

    let handle = button(&ui, "Show controls");
    // 96 design px wide at 800×480 (unit = 0.8 px) => 76.8 px, centred on the top edge, and
    // at least 40 design px tall.
    let unit = 480.0 / 600.0;
    assert!(
        handle.size().width + 0.5 >= 96.0 * unit,
        "handle width {} < {}",
        handle.size().width,
        96.0 * unit
    );
    assert!(
        handle.size().height + 0.5 >= 40.0 * unit,
        "handle height {} < {}",
        handle.size().height,
        40.0 * unit
    );
    assert!(handle.absolute_position().y.abs() <= 1.0);
    assert!((handle.absolute_position().x + handle.size().width / 2.0 - 400.0).abs() <= 1.0);

    // The visible pull-tab pill sits in the title strip's top padding (above DeckTheme.title-y = 22).
    let pill = ElementHandle::find_by_element_id(&ui, "DeckControls::handle-pill")
        .next()
        .expect("visible handle pill");
    assert!(
        pill.absolute_position().y + pill.size().height < 22.0 * unit,
        "pill bottom {} intrudes on title strip at {}",
        pill.absolute_position().y + pill.size().height,
        22.0 * unit
    );

    handle.mock_single_click(PointerEventButton::Left);
    assert_eq!(requested.get(), 1);
    assert_eq!(touch_downs.get(), 0, "handle tap must not reach deck");

    // Tapping near the bottom-left corner of the invisible 96×40 target still opens controls.
    let corner = LogicalPosition::new(
        handle.absolute_position().x + 4.0,
        handle.absolute_position().y + handle.size().height - 4.0,
    );
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position: corner,
        button: PointerEventButton::Left,
    });
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position: corner,
        button: PointerEventButton::Left,
    });
    assert_eq!(requested.get(), 2);
    assert_eq!(
        touch_downs.get(),
        0,
        "handle corner tap must not reach deck"
    );

    ui.set_show_handle(false);
    settle(&ui);
    assert!(labelled(&ui, "Show controls").is_empty());
}

/// Windows keeps touches in about the top 28 px of a full-screen window for its edge gestures.
const WINDOWS_EDGE_BAND: f32 = 28.0;

#[test]
fn the_tab_reaches_well_below_the_windows_edge_band_on_small_panels() {
    for (w, h) in [(1024, 600), (800, 480), (1920, 1080)] {
        let ui = deck_window(w, h);
        ui.set_show_handle(true);
        ui.set_hint_visible(true);
        settle(&ui);
        advance(&ui, 250);
        let unit = f32::from(h) / 600.0;

        let handle = button(&ui, "Show controls");
        let bottom = handle.absolute_position().y + handle.size().height;
        assert!(
            bottom + 0.5 >= 64.0_f32.max(40.0 * unit),
            "{w}×{h}: tab bottom {bottom}"
        );
        assert!(
            bottom - WINDOWS_EDGE_BAND >= 36.0 - 0.5,
            "{w}×{h}: only {} px of the tab sits below the edge band",
            bottom - WINDOWS_EDGE_BAND
        );

        // The visible pill keeps its size and place.
        let pill = ElementHandle::find_by_element_id(&ui, "DeckControls::handle-pill")
            .next()
            .expect("visible handle pill");
        assert!((pill.absolute_position().y - 8.0 * unit).abs() <= 0.5);
        assert!((pill.size().height - 5.0 * unit).abs() <= 0.5);
        assert!((pill.size().width - 36.0 * unit).abs() <= 0.5);

        // The hint moves down with the taller target.
        let hint = ElementHandle::find_by_element_id(&ui, "DeckControls::hint")
            .next()
            .expect("hint container");
        assert!(
            hint.absolute_position().y >= bottom,
            "{w}×{h}: hint y {} above tab bottom {bottom}",
            hint.absolute_position().y
        );
    }
}

#[test]
fn a_downward_swipe_from_the_tab_opens_the_controls_once_and_a_tap_still_does() {
    let ui = deck_window(800, 480);
    let requested = Rc::new(Cell::new(0usize));
    let touch_downs = Rc::new(Cell::new(0usize));
    ui.on_controls_requested({
        let requested = requested.clone();
        move || requested.set(requested.get() + 1)
    });
    ui.on_touch_down({
        let touch_downs = touch_downs.clone();
        move |_, _| touch_downs.set(touch_downs.get() + 1)
    });
    ui.set_show_handle(true);
    settle(&ui);
    let handle = button(&ui, "Show controls");
    let x = center(&handle).x;
    let top = handle.absolute_position().y;
    let window = ui.window();
    let drag = |from: (f32, f32), to: (f32, f32)| {
        window.dispatch_event(WindowEvent::PointerPressed {
            position: LogicalPosition::new(from.0, from.1),
            button: PointerEventButton::Left,
        });
        for step in 1..=6u8 {
            let t = f32::from(step) / 6.0;
            window.dispatch_event(WindowEvent::PointerMoved {
                position: LogicalPosition::new(
                    from.0 + (to.0 - from.0) * t,
                    from.1 + (to.1 - from.1) * t,
                ),
            });
        }
        window.dispatch_event(WindowEvent::PointerReleased {
            position: LogicalPosition::new(to.0, to.1),
            button: PointerEventButton::Left,
        });
        window.dispatch_event(WindowEvent::PointerExited);
    };

    // A swipe that ends inside the tab opens once: its release isn't a second tap.
    drag((x, top + 10.0), (x, top + 40.0));
    assert_eq!(requested.get(), 1, "swipe within the tab");

    // A swipe that carries on over the Tiles opens too.
    drag((x, top + 10.0), (x, 300.0));
    assert_eq!(requested.get(), 2, "swipe past the tab");

    // A little finger jitter is still a tap.
    drag((x, top + 20.0), (x + 3.0, top + 24.0));
    assert_eq!(requested.get(), 3, "tap with jitter");

    // A drag sideways off the tab is neither a swipe down nor a tap.
    drag((x, top + 20.0), (x + 200.0, top + 20.0));
    assert_eq!(requested.get(), 3, "sideways drag");

    // A mostly sideways drag that drifts down past the swipe distance still isn't a swipe down.
    drag((x - 20.0, top + 10.0), (x + 180.0, top + 60.0));
    assert_eq!(requested.get(), 3, "diagonal drag that is mostly sideways");
    assert_eq!(touch_downs.get(), 0, "nothing reaches the deck");
}

#[test]
fn first_open_hint_sits_below_the_handle_with_tab_copy_when_handle_shows() {
    let ui = deck_window(800, 480);
    let tab_copy = "Swipe down, tap the tab or right-click for options";
    let swipe_only_copy = "Swipe down from the top or right-click for options";

    let requested = Rc::new(Cell::new(0usize));
    let touch_downs = Rc::new(Cell::new(0usize));
    let touch_ups = Rc::new(Cell::new(0usize));
    ui.on_controls_requested({
        let requested = requested.clone();
        move || requested.set(requested.get() + 1)
    });
    ui.on_touch_down({
        let touch_downs = touch_downs.clone();
        move |_, _| touch_downs.set(touch_downs.get() + 1)
    });
    ui.on_touch_up({
        let touch_ups = touch_ups.clone();
        move |_, _| touch_ups.set(touch_ups.get() + 1)
    });

    ui.set_show_handle(true);
    ui.set_hint_visible(true);
    settle(&ui);
    advance(&ui, 250);

    let handle = button(&ui, "Show controls");
    let handle_bottom = handle.absolute_position().y + handle.size().height;
    let hint_box = ElementHandle::find_by_element_id(&ui, "DeckControls::hint")
        .next()
        .expect("hint container");
    assert!(
        hint_box.absolute_position().y >= handle_bottom,
        "hint y {} must sit below handle bottom {handle_bottom}",
        hint_box.absolute_position().y
    );

    let found = labelled(&ui, tab_copy);
    assert_eq!(found.len(), 1, "tab hint copy must be shown");
    assert!(
        labelled(&ui, swipe_only_copy).is_empty(),
        "swipe-only copy must not be shown while handle is active"
    );

    let pos = center(&hint_box);
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position: pos,
        button: PointerEventButton::Left,
    });
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position: pos,
        button: PointerEventButton::Left,
    });
    assert_eq!(touch_downs.get(), 1, "hint must pass pointer-down to deck");
    assert_eq!(touch_ups.get(), 1, "hint must pass pointer-up to deck");
    assert_eq!(
        requested.get(),
        0,
        "tapping the hint must not trigger the handle"
    );

    ui.set_hint_visible(false);
    settle(&ui);
    advance(&ui, 250);
    assert!(labelled(&ui, tab_copy).is_empty());
    assert_eq!(
        ElementHandle::find_by_element_id(&ui, "DeckControls::hint").count(),
        0,
        "hint must fade out and unmount"
    );
}

#[test]
fn handle_hides_while_control_strip_is_open() {
    let ui = deck_window(800, 480);
    ui.set_show_handle(true);
    settle(&ui);

    assert_eq!(labelled(&ui, "Show controls").len(), 1);
    assert_eq!(
        ElementHandle::find_by_element_id(&ui, "DeckControls::handle-pill").count(),
        1
    );

    ui.set_controls_open(true);
    settle(&ui);
    advance(&ui, 250);
    assert!(
        labelled(&ui, "Show controls").is_empty(),
        "handle must hide while control strip is open"
    );
    assert_eq!(
        ElementHandle::find_by_element_id(&ui, "DeckControls::handle-pill").count(),
        0,
        "handle pill must hide while control strip is open"
    );

    ui.set_controls_open(false);
    settle(&ui);
    advance(&ui, 200);
    assert_eq!(labelled(&ui, "Show controls").len(), 1);
    assert_eq!(
        ElementHandle::find_by_element_id(&ui, "DeckControls::handle-pill").count(),
        1
    );
}
