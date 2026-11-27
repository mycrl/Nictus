use serde::{Deserialize, Serialize};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT,
    INPUT_0,
    INPUT_KEYBOARD,
    KEYBD_EVENT_FLAGS,
    KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP,
    KEYEVENTF_SCANCODE,
    VIRTUAL_KEY,
};

use crate::{Result, send_inputs};

/// A Windows virtual-key code.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct VirtualKey(u16);

impl VirtualKey {
    /// Creates a virtual-key code from its numeric value.
    pub const fn new(value: u16) -> Self {
        Self(value)
    }

    /// Returns the numeric virtual-key code.
    pub const fn get(self) -> u16 {
        self.0
    }
}

/// A physical keyboard scan code.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanCode {
    code: u16,
    extended: bool,
}

impl ScanCode {
    /// Creates a scan-code event.
    pub const fn new(code: u16, extended: bool) -> Self {
        Self { code, extended }
    }

    /// Returns the hardware scan code.
    pub const fn code(self) -> u16 {
        self.code
    }

    /// Returns whether this is an extended scan code.
    pub const fn is_extended(self) -> bool {
        self.extended
    }
}

/// A physical key addressed by either virtual key or scan code.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Key {
    /// Use a Windows virtual-key code.
    Virtual(VirtualKey),
    /// Use a hardware scan code.
    Scan(ScanCode),
}

impl Key {
    /// Combines this key with a down or up state.
    pub const fn event(self, state: KeyState) -> KeyboardEvent {
        KeyboardEvent::new(self, state)
    }
}

/// Whether a keyboard key is pressed or released.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KeyState {
    /// Press the key.
    Down,
    /// Release the key.
    Up,
}

/// One keyboard event accepted by [`crate::Input::send_keys`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyboardEvent {
    key: Key,
    state: KeyState,
}

impl KeyboardEvent {
    /// Creates one keyboard event.
    pub const fn new(key: Key, state: KeyState) -> Self {
        Self { key, state }
    }

    /// Returns the addressed key.
    pub const fn key(self) -> Key {
        self.key
    }

    /// Returns the key state.
    pub const fn state(self) -> KeyState {
        self.state
    }

    fn to_input(self) -> INPUT {
        let mut flags = KEYBD_EVENT_FLAGS(0);
        if self.state == KeyState::Up {
            flags |= KEYEVENTF_KEYUP;
        }

        let keyboard = match self.key {
            Key::Virtual(key) => KEYBDINPUT {
                wVk: VIRTUAL_KEY(key.get()),
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
            Key::Scan(scan) => {
                flags |= KEYEVENTF_SCANCODE;
                if scan.is_extended() {
                    flags |= KEYEVENTF_EXTENDEDKEY;
                }

                KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: scan.code(),
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                }
            }
        };

        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki: keyboard },
        }
    }
}

pub(crate) fn send(event: KeyboardEvent) -> Result<()> {
    send_inputs(&[event.to_input()])
}
