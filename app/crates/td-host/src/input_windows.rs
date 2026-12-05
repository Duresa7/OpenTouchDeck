use std::mem::size_of;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
    MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SetForegroundWindow};

use crate::input::{InputSink, KeyEvent};
use crate::keymap::{self, Code};

pub struct SendInputSink;

impl InputSink for SendInputSink {
    fn send(&mut self, event: KeyEvent) -> Result<(), String> {
        let input = input_record(event, |vk| unsafe {
            MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC) as u16
        })?;
        let sent = unsafe { SendInput(1, &input, size_of::<INPUT>() as i32) };
        if sent == 1 {
            Ok(())
        } else {
            let (KeyEvent::Down(code) | KeyEvent::Up(code)) = event;
            Err(format!("SendInput refused {code:?}"))
        }
    }
}

fn input_record(event: KeyEvent, scan_code: impl FnOnce(u16) -> u16) -> Result<INPUT, String> {
    let (code, up) = match event {
        KeyEvent::Down(code) => (code, false),
        KeyEvent::Up(code) => (code, true),
    };
    let os = keymap::lookup(code).ok_or_else(|| format!("no virtual key for {code:?}"))?;
    let mut flags = 0;
    if os.extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    // Consumer keys carry no scan code, so the OS treats them as the media keys they name.
    let scan = match code {
        Code::Keyboard(_) => scan_code(os.vk),
        Code::Consumer(_) => 0,
    };
    Ok(INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: os.vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    })
}

/// Brings `hwnd` to the foreground without sending any key, by sharing the foreground thread's
/// input state for the call. Returns whether `hwnd` is the foreground window afterwards.
///
/// # Safety
/// `hwnd` must be a window handle, or null.
pub unsafe fn bring_to_front(hwnd: HWND) -> bool {
    unsafe {
        let foreground = GetForegroundWindow();
        if foreground == hwnd {
            return true;
        }
        SetForegroundWindow(hwnd);
        GetForegroundWindow() == hwnd
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use KeyEvent::{Down, Up};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        VK_LCONTROL, VK_LSHIFT, VK_MEDIA_PLAY_PAUSE, VK_RCONTROL, VK_RMENU, VK_T,
    };

    fn keyboard_fields(input: INPUT) -> (u16, u16, u32) {
        assert_eq!(input.r#type, INPUT_KEYBOARD);
        // input_record initialized the keyboard member of the union.
        let key = unsafe { input.Anonymous.ki };
        assert_eq!(key.time, 0);
        assert_eq!(key.dwExtraInfo, 0);
        (key.wVk, key.wScan, key.dwFlags)
    }

    #[test]
    fn chord_records_include_modifiers_and_key_down_and_up() {
        let ctrl = Code::Keyboard(0xE0);
        let shift = Code::Keyboard(0xE1);
        let t = Code::Keyboard(0x17);
        for (event, vk, scan, flags) in [
            (Down(ctrl), VK_LCONTROL, 0x1d, 0),
            (Down(shift), VK_LSHIFT, 0x2a, 0),
            (Down(t), VK_T, 0x14, 0),
            (Up(t), VK_T, 0x14, KEYEVENTF_KEYUP),
            (Up(shift), VK_LSHIFT, 0x2a, KEYEVENTF_KEYUP),
            (Up(ctrl), VK_LCONTROL, 0x1d, KEYEVENTF_KEYUP),
            (
                Down(Code::Keyboard(0xE4)),
                VK_RCONTROL,
                0x1d,
                KEYEVENTF_EXTENDEDKEY,
            ),
            (
                Up(Code::Keyboard(0xE6)),
                VK_RMENU,
                0x38,
                KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP,
            ),
        ] {
            let input = input_record(event, |virtual_key| {
                assert_eq!(virtual_key, vk);
                scan
            })
            .unwrap();
            assert_eq!(keyboard_fields(input), (vk, scan, flags));
        }
    }

    #[test]
    fn play_pause_records_have_no_scan_code() {
        let play_pause = Code::Consumer(0xCD);
        for (event, flags) in [(Down(play_pause), 0), (Up(play_pause), KEYEVENTF_KEYUP)] {
            let input = input_record(event, |_| panic!("media keys have no scan code")).unwrap();
            assert_eq!(
                keyboard_fields(input),
                (VK_MEDIA_PLAY_PAUSE, 0, flags | KEYEVENTF_EXTENDEDKEY)
            );
        }
    }
}
