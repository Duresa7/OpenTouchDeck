//! The Firmware's tap rules for keyboard, modifier, and consumer Tiles.
//!
//! The caller supplies time and delivers the returned reports in order. In Firmware,
//! queue overflow and `key.resync` belong to the link sink (`key_sink_link.c`).

use serde::Serialize;

use crate::Event;
use crate::layout::{Action, ActionSink, Modifier};

const DOUBLE_TAP_MS: u32 = 300;

/// The state of one modifier. A second tap within 300 ms turns a one-shot modifier into a
/// locked one, mirroring `tap_mod` in `firmware/components/keys/key_engine.c`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModState {
    /// Not held.
    Off,
    /// Applies to the next key tap only, then clears.
    OneShot,
    /// Applies to every key until the modifier Tile is tapped again.
    Locked,
}

#[derive(Debug, Default, Clone, Copy)]
enum ModSlot {
    #[default]
    Off,
    OneShot {
        tapped_ms: u32,
    },
    Locked,
}

/// One link `key.report` event. The shared `Event` type defines its wire format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(into = "Event")]
pub enum KeyReport {
    Keyboard {
        seq: u32,
        t: u32,
        mods: u8,
        key: Option<u8>,
    },
    Consumer {
        seq: u32,
        t: u32,
        usage: u16,
    },
}

impl From<KeyReport> for Event {
    fn from(report: KeyReport) -> Self {
        match report {
            KeyReport::Keyboard { seq, t, mods, key } => Self::KeyReport {
                seq,
                t: u64::from(t),
                kind: "kbd".into(),
                mods: Some(mods),
                keys: Some(key.into_iter().collect()),
                usage: None,
            },
            KeyReport::Consumer { seq, t, usage } => Self::KeyReport {
                seq,
                t: u64::from(t),
                kind: "con".into(),
                mods: None,
                keys: None,
                usage: Some(usage),
            },
        }
    }
}

/// The modifier state and link report sequence for one Virtual Device.
#[derive(Debug, Default)]
pub struct KeyEngine {
    mods: [ModSlot; 4],
    seq: u32,
}

impl KeyEngine {
    /// Create an engine with no modifiers held and the report sequence at its start.
    /// The first report gets `seq` 1, as the Firmware's link sink does.
    pub fn new() -> Self {
        Self::default()
    }

    /// Run a Tile tap at monotonic milliseconds since device start, wrapping at `u32`.
    /// A key or consumer tap emits its down and up reports together. Both carry the tap's
    /// timestamp. An omitted sink defaults to `link`. Bluetooth and unrelated actions are ignored.
    pub fn press(&mut self, action: &Action, now_ms: u32) -> Vec<KeyReport> {
        match action {
            Action::Key {
                sink: None | Some(ActionSink::Link),
                usage,
                mods,
            } if *usage != 0 => {
                let active = self
                    .mods
                    .iter()
                    .enumerate()
                    .filter(|(_, slot)| !matches!(slot, ModSlot::Off))
                    .fold(0, |bits, (index, _)| bits | (1 << index));
                let chord = mods
                    .iter()
                    .fold(active, |bits, &modifier| bits | (1 << mod_index(modifier)));
                let reports = vec![
                    self.keyboard(now_ms, chord, Some(*usage)),
                    self.keyboard(now_ms, 0, None),
                ];
                self.clear_one_shot();
                reports
            }
            Action::Mod { modifier } => {
                let slot = &mut self.mods[mod_index(*modifier)];
                *slot = match *slot {
                    ModSlot::Off => ModSlot::OneShot { tapped_ms: now_ms },
                    ModSlot::OneShot { tapped_ms }
                        if now_ms.wrapping_sub(tapped_ms) <= DOUBLE_TAP_MS =>
                    {
                        ModSlot::Locked
                    }
                    ModSlot::OneShot { .. } | ModSlot::Locked => ModSlot::Off,
                };
                Vec::new()
            }
            Action::Consumer {
                sink: None | Some(ActionSink::Link),
                usage,
            } if *usage != 0 => vec![self.consumer(now_ms, *usage), self.consumer(now_ms, 0)],
            _ => Vec::new(),
        }
    }

    /// Return the current state of one modifier, as the Firmware's `keys_get_state` reports it.
    pub fn mod_state(&self, modifier: Modifier) -> ModState {
        match self.mods[mod_index(modifier)] {
            ModSlot::Off => ModState::Off,
            ModSlot::OneShot { .. } => ModState::OneShot,
            ModSlot::Locked => ModState::Locked,
        }
    }

    /// Clear one-shot modifiers on a Page change. Locked modifiers stay armed.
    pub fn clear_one_shot(&mut self) {
        for slot in &mut self.mods {
            if matches!(slot, ModSlot::OneShot { .. }) {
                *slot = ModSlot::Off;
            }
        }
    }

    /// Clear every modifier when entering the idle face or turning the screen off.
    pub fn clear_modifiers(&mut self) {
        self.mods = [ModSlot::Off; 4];
    }

    /// Emit the keyboard and consumer releases in Firmware order. Modifier Tile state is preserved.
    pub fn release_all(&mut self, now_ms: u32) -> Vec<KeyReport> {
        vec![self.keyboard(now_ms, 0, None), self.consumer(now_ms, 0)]
    }

    fn keyboard(&mut self, t: u32, mods: u8, key: Option<u8>) -> KeyReport {
        KeyReport::Keyboard {
            seq: self.next_seq(),
            t,
            mods,
            key,
        }
    }

    fn consumer(&mut self, t: u32, usage: u16) -> KeyReport {
        KeyReport::Consumer {
            seq: self.next_seq(),
            t,
            usage,
        }
    }

    fn next_seq(&mut self) -> u32 {
        self.seq = self.seq.wrapping_add(1);
        self.seq
    }
}

// Firmware's key_mod_t indices are the HID modifier bit positions.
fn mod_index(modifier: Modifier) -> usize {
    match modifier {
        Modifier::Ctrl => 0,
        Modifier::Shift => 1,
        Modifier::Alt => 2,
        Modifier::Win => 3,
    }
}
