use td_companion::companion::Handle;

#[cfg(any(windows, test))]
mod control_state;
#[cfg(all(test, feature = "mock", windows))]
mod controls_snapshots;
#[cfg(test)]
mod controls_tests;
#[cfg(any(windows, test))]
mod floating;
#[cfg(any(windows, test))]
mod images;
#[cfg(any(windows, test))]
mod label;
#[cfg(any(windows, test))]
mod live;
#[cfg(all(windows, feature = "mock"))]
mod snapshot;
#[cfg(any(windows, test))]
mod tiles;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::{creating, inactive_attributes};

#[cfg(windows)]
pub(crate) fn start(
    companion: Handle,
    runtime: tokio::runtime::Handle,
    opener: crate::Opener,
) -> Result<Host, slint::PlatformError> {
    let (actions, requests) = tokio::sync::mpsc::channel(8);
    let sender = actions.clone();
    Ok(Host {
        actions,
        task: Some(
            slint::spawn_local(async move {
                if let Err(error) = windows::run(companion, runtime, opener, sender, requests).await
                {
                    eprintln!("Open TouchDeck: Virtual Device: {error}");
                }
            })
            .map_err(|error| slint::PlatformError::Other(error.to_string()))?,
        ),
    })
}

#[cfg(windows)]
pub(crate) struct Host {
    actions: tokio::sync::mpsc::Sender<windows::WindowAction>,
    task: Option<slint::JoinHandle<()>>,
}

#[cfg(windows)]
impl Host {
    pub(crate) fn link_opener(&self, state: &crate::window::State) {
        let actions = self.actions.clone();
        state.on_reveal(move |ui| {
            use slint::ComponentHandle;
            if actions
                .try_send(windows::WindowAction::OpenApp(ui.as_weak()))
                .is_err()
            {
                crate::window::reveal(ui);
            }
        });
        let actions = self.actions.clone();
        state.on_placed(move |ui| {
            use slint::ComponentHandle;
            // A full queue already holds work that re-reads the window; the next move or
            // restore re-checks again.
            let _ = actions.try_send(windows::WindowAction::RecheckCover(ui.as_weak()));
        });
        let _ = self.actions.try_send(windows::WindowAction::SetAppearance(
            crate::screens::scheme(state.appearance()),
        ));
        let actions = self.actions.clone();
        state.on_appearance(move |appearance| {
            let _ = actions.try_send(windows::WindowAction::SetAppearance(
                crate::screens::scheme(appearance),
            ));
        });
    }
}

#[cfg(windows)]
impl Drop for Host {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

#[cfg(not(windows))]
pub(crate) struct Host;

#[cfg(not(windows))]
pub(crate) fn start(
    companion: Handle,
    _runtime: tokio::runtime::Handle,
    _opener: crate::Opener,
) -> Result<Host, slint::PlatformError> {
    if companion.virtual_devices().get().is_some() {
        eprintln!("Open TouchDeck: Virtual Device windows are not supported on this platform.");
    }
    Ok(Host)
}

#[cfg(any(windows, test))]
fn render(ui: &crate::VirtualWindow, view: &td_virtual::View) {
    use std::{cell::RefCell, sync::Arc};

    use slint::{Image, Rgb8Pixel, SharedPixelBuffer};
    use td_virtual::{IdleView, Photo};

    thread_local! {
        // The last photo uploaded to Slint, so other view changes reuse it.
        static PHOTO: RefCell<Option<(Arc<Photo>, Image)>> = const { RefCell::new(None) };
    }

    thread_local! {
        // The system's clock conventions, read once per thread.
        static LOCALE: td_virtual::ClockLocale = td_virtual::system_clock_locale();
    }

    let (clock, photo) = match &view.overlay.idle {
        IdleView::Clock(time) => {
            let (text, settings, moment) = LOCALE.with(|locale| {
                crate::screens::virtual_page::clock::overlay(&view.overlay.clock, *time, *locale)
            });
            ui.set_clock_settings(settings);
            ui.set_clock_moment(moment);
            (text.to_string(), Image::default())
        }
        IdleView::Photo(photo) => (
            String::new(),
            PHOTO.with_borrow_mut(|cached| match cached {
                Some((shown, image)) if Arc::ptr_eq(shown, photo) => image.clone(),
                _ => {
                    let image = Image::from_rgb8(SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(
                        &photo.rgb,
                        photo.width,
                        photo.height,
                    ));
                    *cached = Some((photo.clone(), image.clone()));
                    image
                }
            }),
        ),
        _ => (String::new(), Image::default()),
    };
    if !matches!(view.overlay.idle, IdleView::Photo(_)) {
        PHOTO.set(None);
    }
    let width = f32::from(view.screen.w);
    let height = f32::from(view.screen.h);
    let photo_size = photo.size();
    ui.set_clock_text(clock.into());
    ui.set_idle_photo(photo);
    ui.set_idle_photo_width(photo_size.width as f32 / width);
    ui.set_idle_photo_height(photo_size.height as f32 / height);
    ui.set_dim_opacity(f32::from(view.overlay.dim_percent) / 100.0);
    ui.set_asleep(matches!(view.overlay.idle, IdleView::Asleep));
    // The system's animations and contrast settings, as the main window follows them.
    crate::look::apply_virtual(ui);
    ui.set_device_name(view.name.as_str().into());

    tiles::render(ui, view);
}

#[cfg(any(windows, test))]
fn cancel_pointer_grab(ui: &crate::VirtualWindow) {
    use slint::{ComponentHandle, platform::WindowEvent};

    // TouchArea receives Cancel and clears its button state even if no release arrives.
    ui.window().dispatch_event(WindowEvent::PointerExited);
}

/// Ends the deck's press without a release, so the press can't click a Tile.
#[cfg(any(windows, test))]
fn cancel_press(ui: &crate::VirtualWindow) {
    cancel_pointer_grab(ui);
    ui.invoke_touch_cancel();
}

/// Plays one step of the primary touch contact as public pointer events.
///
/// Slint's own touch handling keeps a contact until the platform ends it, and Windows
/// doesn't end one that loses capture, so the deck feeds its contact in as the left button.
#[cfg(any(windows, test))]
fn forward_touch(
    ui: &crate::VirtualWindow,
    step: control_state::TouchStep,
    position: slint::LogicalPosition,
) {
    use control_state::TouchStep;
    use slint::{
        ComponentHandle,
        platform::{PointerEventButton, WindowEvent},
    };

    let window = ui.window();
    let press = || {
        window.dispatch_event(WindowEvent::PointerPressed {
            position,
            button: PointerEventButton::Left,
        });
    };
    match step {
        TouchStep::Press => press(),
        TouchStep::Move => window.dispatch_event(WindowEvent::PointerMoved { position }),
        TouchStep::Release => {
            window.dispatch_event(WindowEvent::PointerReleased {
                position,
                button: PointerEventButton::Left,
            });
            // A lifted finger leaves no hover behind, as with Slint's own touch handling.
            window.dispatch_event(WindowEvent::PointerExited);
        }
        TouchStep::Cancel => cancel_press(ui),
        TouchStep::CancelAndPress => {
            cancel_press(ui);
            press();
        }
    }
}

#[cfg(test)]
mod tests {
    use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementRoot};
    use slint::{ComponentHandle, LogicalPosition, LogicalSize, platform::WindowEvent};
    use std::sync::Arc;
    use td_core::{ModState, live::ScreenSize};
    use td_virtual::{IdleView, Overlay, PageView, Photo, View};

    #[test]
    fn a_floating_window_draws_its_grip_and_corner() {
        let ui = rendered_window();
        for floating in [true, false] {
            ui.set_floating(floating);
            settle(&ui);
            for id in ["VirtualWindow::grip", "VirtualWindow::corner"] {
                let elements: Vec<_> = ElementHandle::find_by_element_id(&ui, id).collect();
                assert_eq!(elements.len(), usize::from(floating), "{id}");
                for element in elements {
                    assert_eq!(
                        element.accessible_role(),
                        Some(AccessibleRole::None),
                        "{id}"
                    );
                }
            }
            for label in ["F1", "F12", "Ctrl"] {
                assert_eq!(
                    ElementHandle::find_by_accessible_label(&ui, label).count(),
                    1
                );
            }
        }
    }

    #[test]
    fn the_grip_is_not_a_tile() {
        let ui = rendered_window();
        let count = |role| {
            ui.root_element()
                .query_descendants()
                .match_accessible_role(role)
                .find_all()
                .len()
        };
        settle(&ui);
        let tiles = count(AccessibleRole::Button);
        let list_items = count(AccessibleRole::ListItem);
        ui.set_floating(true);
        settle(&ui);
        assert!(tiles > 0);
        assert_eq!(count(AccessibleRole::Button), tiles);
        assert_eq!(count(AccessibleRole::ListItem), list_items);
    }

    #[test]
    fn deck_tiles_have_accessible_labels() {
        let ui = rendered_window();
        settle(&ui);
        let labels: Vec<String> = (1..=12)
            .map(|number| format!("F{number}"))
            .chain(["Shift", "Ctrl", "Alt", "Win"].map(str::to_owned))
            .collect();
        for label in labels {
            assert!(
                ElementHandle::find_by_accessible_label(&ui, &label)
                    .next()
                    .is_some(),
                "missing {label}"
            );
        }
    }

    #[test]
    fn the_idle_photo_is_centred_at_native_scale() {
        crate::ui_tests::init();
        let ui = crate::VirtualWindow::new().unwrap();
        ui.window().set_size(LogicalSize::new(1920.0, 1080.0));
        let photo = Arc::new(Photo {
            width: 608,
            height: 1080,
            rgb: vec![0; 608 * 1080 * 3],
        });
        super::render(
            &ui,
            &View {
                name: "Desk".into(),
                screen: ScreenSize { w: 1920, h: 1080 },
                online: true,
                page: PageView {
                    index: 0,
                    count: 1,
                    layout_generation: 0,
                    title: "Desk".into(),
                    full_screen: false,
                    bounce: 0,
                },
                controls: 0,
                tiles: Vec::new(),
                modifiers: [ModState::Off; 4],
                overlay: Overlay {
                    idle: IdleView::Photo(photo),
                    dim_percent: 0,
                    clock: Default::default(),
                },
            },
        );
        ui.show().unwrap();
        ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: LogicalPosition::new(-1.0, -1.0),
        });

        let found: Vec<_> = ElementHandle::find_by_element_id(&ui, "DeckOverlays::photo").collect();
        assert_eq!(found.len(), 1, "one idle photo element");
        let position = found[0].absolute_position();
        assert!(
            (position.x - 656.0).abs() <= 1.0,
            "photo x {} is not centred",
            position.x
        );
        assert!(
            position.y.abs() <= 1.0,
            "photo y {} is not centred",
            position.y
        );
    }

    #[test]
    fn the_virtual_device_follows_the_systems_animations_setting() {
        use slint::ComponentHandle;
        crate::ui_tests::init();
        let main = crate::AppWindow::new().unwrap();
        let (deck, _carrier) = td_virtual::Deck::open(
            "020000000002".into(),
            "Desk".into(),
            ScreenSize { w: 800, h: 480 },
            None,
        )
        .unwrap();
        let ui = crate::VirtualWindow::new().unwrap();
        for reduce in [true, false] {
            crate::look::apply(
                &main,
                &crate::look::Look {
                    reduce_motion: reduce,
                    ..Default::default()
                },
            );
            assert_eq!(main.global::<crate::Theme>().get_reduce_motion(), reduce);
            super::render(&ui, &deck.view());
            assert_eq!(
                ui.get_reduce_motion(),
                reduce,
                "the deck's overlays follow it"
            );
        }
    }

    #[test]
    fn the_window_title_follows_a_rename() {
        crate::ui_tests::init();
        let (deck, _carrier) = td_virtual::Deck::open(
            "020000000002".into(),
            "Desk".into(),
            ScreenSize { w: 800, h: 480 },
            None,
        )
        .unwrap();
        let ui = crate::VirtualWindow::new().unwrap();
        super::render(&ui, &deck.view());
        assert_eq!(ui.get_device_name(), "Desk");
        deck.set_name("Kitchen");
        super::render(&ui, &deck.view());
        assert_eq!(ui.get_device_name(), "Kitchen");
    }

    #[test]
    fn virtual_window_defaults_to_unknown_appearance_and_follows_scheme_and_contrast() {
        use slint::{ComponentHandle, language::ColorScheme};
        crate::ui_tests::init();
        let main = crate::AppWindow::new().unwrap();
        let ui = crate::VirtualWindow::new().unwrap();
        // `changed appearance` runs on the next event loop turn, as it does in the app.
        let set = |scheme| {
            ui.set_appearance(scheme);
            slint::platform::update_timers_and_animations();
        };
        assert_eq!(ui.get_appearance(), ColorScheme::Unknown);
        // Not forced dark: with no app choice it reads the system scheme, as the main window does.
        assert_eq!(
            ui.global::<crate::Theme>().get_dark(),
            main.global::<crate::Theme>().get_dark()
        );

        set(ColorScheme::Light);
        assert!(!ui.global::<crate::Theme>().get_dark());
        set(ColorScheme::Dark);
        assert!(ui.global::<crate::Theme>().get_dark());
        set(ColorScheme::Unknown);
        assert_eq!(ui.get_appearance(), ColorScheme::Unknown);
        assert_eq!(
            ui.global::<crate::Theme>().get_dark(),
            main.global::<crate::Theme>().get_dark()
        );

        let (deck, _carrier) = td_virtual::Deck::open(
            "020000000003".into(),
            "Desk".into(),
            ScreenSize { w: 800, h: 480 },
            None,
        )
        .unwrap();
        crate::look::apply(
            &main,
            &crate::look::Look {
                high_contrast: true,
                ..Default::default()
            },
        );
        super::render(&ui, &deck.view());
        assert!(ui.global::<crate::Theme>().get_high_contrast());
        crate::look::apply(&main, &crate::look::Look::default());
        super::render(&ui, &deck.view());
        assert!(!ui.global::<crate::Theme>().get_high_contrast());
    }

    fn rendered_window() -> crate::VirtualWindow {
        crate::ui_tests::init();
        let ui = crate::VirtualWindow::new().unwrap();
        let (deck, _carrier) = td_virtual::Deck::open(
            "020000000001".into(),
            "Desk".into(),
            ScreenSize { w: 800, h: 480 },
            None,
        )
        .unwrap();
        super::render(&ui, &deck.view());
        ui.window().set_size(slint::PhysicalSize::new(800, 480));
        ui.show().unwrap();
        ui
    }

    fn settle(ui: &crate::VirtualWindow) {
        ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: LogicalPosition::new(-1.0, -1.0),
        });
    }
}
