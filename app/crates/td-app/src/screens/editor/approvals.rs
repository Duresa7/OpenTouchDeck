//! The editor's approval notice. It never answers an approval: the button only asks the
//! Companion to bring its native prompt back to the front.
use super::super::{Screens, shown_name};
use crate::{AppWindow, EditorApprovals};
use slint::ComponentHandle;
use std::rc::Rc;

impl Screens {
    pub(super) fn wire_approvals(self: &Rc<Self>, ui: &AppWindow) {
        let approvals = ui.global::<EditorApprovals>();
        on!(self, approvals, on_show_again, |s| {
            let device = s
                .editor
                .worker
                .borrow()
                .as_ref()
                .map(|worker| worker.view().device.clone());
            let Some(device) = device else {
                return;
            };
            let Some(id) = s.oldest_approval(&device) else {
                return;
            };
            let actions = s.handle.actions().clone();
            s.runtime.spawn_blocking(move || {
                let _ = actions.show(&id);
            });
        });
    }

    pub(super) fn show_approvals(&self, ui: &AppWindow) {
        let approvals = ui.global::<EditorApprovals>();
        let Some(worker) = self.editor.worker.borrow().clone() else {
            approvals.set_text("".into());
            return;
        };
        let view = worker.view();
        let waiting = self
            .handle
            .actions()
            .pending()
            .into_iter()
            .filter(|request| request.device.as_str() == view.device.as_str())
            .count();
        if waiting == 0 {
            approvals.set_text("".into());
            return;
        }
        let device = self.device(&view.device);
        let name = device
            .as_ref()
            .map_or_else(|| view.device_name.clone(), shown_name);
        approvals.set_text(approval_text(waiting, &name).into());
    }

    fn oldest_approval(&self, device: &str) -> Option<String> {
        self.handle
            .actions()
            .pending()
            .into_iter()
            .find(|request| request.device.as_str() == device)
            .map(|request| request.id)
    }
}

pub(crate) fn approval_text(count: usize, device: &str) -> String {
    if count == 1 {
        format!("A Tile action on {device} is waiting for approval on this PC.")
    } else {
        format!("{count} Tile actions on {device} are waiting for approval on this PC.")
    }
}
