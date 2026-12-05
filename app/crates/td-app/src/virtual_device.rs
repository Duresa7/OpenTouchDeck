use td_companion::companion::Handle;

#[cfg(any(windows, test))]
mod live;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::{creating, inactive_attributes};

#[cfg(windows)]
pub(crate) fn start(
    companion: Handle,
    runtime: tokio::runtime::Handle,
) -> Result<Host, slint::PlatformError> {
    Ok(Host(Some(
        slint::spawn_local(async move {
            if let Err(error) = windows::run(companion, runtime).await {
                eprintln!("Open TouchDeck: Virtual Device: {error}");
            }
        })
        .map_err(|error| slint::PlatformError::Other(error.to_string()))?,
    )))
}

#[cfg(windows)]
pub(crate) struct Host(Option<slint::JoinHandle<()>>);

#[cfg(windows)]
impl Drop for Host {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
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
) -> Result<Host, slint::PlatformError> {
    if companion.virtual_devices().get().is_some() {
        eprintln!("Open TouchDeck: Virtual Device windows are not supported on this platform.");
    }
    Ok(Host)
}

#[cfg(any(windows, test))]
fn render(ui: &crate::VirtualWindow, view: &td_virtual::View) {
    use crate::DeckTile;
    let width = f32::from(view.screen.w);
    let height = f32::from(view.screen.h);
    let tiles: Vec<_> = view
        .tiles
        .iter()
        .map(|tile| DeckTile {
            label: tile.label.as_str().into(),
            left: tile.rect.x as f32 / width,
            top: tile.rect.y as f32 / height,
            width: f32::from(tile.rect.w) / width,
            height: f32::from(tile.rect.h) / height,
            live: live::render(tile, view.screen),
        })
        .collect();
    ui.set_tiles(slint::ModelRc::new(slint::VecModel::from(tiles)));
}

#[cfg(test)]
mod tests {
    use i_slint_backend_testing::ElementHandle;
    use slint::{ComponentHandle, LogicalPosition, platform::WindowEvent};
    use td_core::live::ScreenSize;

    #[test]
    fn deck_tiles_have_accessible_labels() {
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
        ui.show().unwrap();
        ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: LogicalPosition::new(-1.0, -1.0),
        });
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
}
