use td_core::{
    ModState,
    layout::{Action, Modifier},
};

use crate::{ModifierLook, State};

impl State {
    pub(super) fn press_key(&mut self, action: &Action) {
        let now_ms = self.uptime() as u32;
        // Firmware uses key.resync when its outbound queue drops reports. Our unbounded
        // Carrier channel delivers every report in order while connected. The receiving
        // Session has its own Overflow marker, which makes the Companion release held keys.
        for report in self.keys.press(action, now_ms) {
            self.emit(report.into());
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

    pub(super) fn modifier_look(&self, action: &Action) -> ModifierLook {
        let Action::Mod { modifier } = action else {
            return ModifierLook::Off;
        };
        match self.keys.mod_state(modifier.clone()) {
            ModState::Off => ModifierLook::Off,
            ModState::OneShot => ModifierLook::OneShot,
            ModState::Locked => ModifierLook::Locked,
        }
    }
}
