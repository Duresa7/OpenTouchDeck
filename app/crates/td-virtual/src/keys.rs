use td_core::{
    ModState,
    layout::{Action, Modifier},
};

use crate::State;

impl State {
    pub(super) fn press_key(&mut self, action: &Action) {
        let now_ms = self.uptime() as u32;
        // The Firmware runs the engine while offline and discards the reports, so their
        // sequence numbers are still spent. It uses key.resync when its bounded outbound
        // queue drops reports while online. Our unbounded Carrier channel delivers every
        // report in order while connected. The receiving Session has its own Overflow
        // marker, which makes the Companion release held keys.
        let online = self.output.is_some() && self.protocol.online();
        for report in self.keys.press(action, now_ms) {
            if online {
                self.emit(report.into());
            }
        }
        if self.view.borrow().modifiers != self.modifiers() {
            self.publish_view();
        }
    }

    pub(super) fn modifiers(&self) -> [ModState; 4] {
        [
            Modifier::Ctrl,
            Modifier::Shift,
            Modifier::Alt,
            Modifier::Win,
        ]
        .map(|modifier| self.keys.mod_state(modifier))
    }
}
