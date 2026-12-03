//! Low-latency Windows keyboard and mouse injection through `SendInput`.
//!
//! Events are submitted directly to the Windows input stream without an
//! intermediate thread or queue. Calls must therefore be made from an
//! interactive desktop and are subject to User Interface Privilege Isolation
//! (UIPI).
//!
//! Gamepad injection is intentionally not part of this crate because
//! `SendInput` cannot create a virtual gamepad.
//!
//! Deserialize the browser MessagePack with serde into [`InputMessage`], then
//! pass it to the single [`Input::send`] method.
//!
//! ```no_run
//! use nictus_input::{Input, InputMessage, Key, KeyState, VirtualKey};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let input = Input::default();
//! input.send(&InputMessage::Keyboard(
//!     Key::Virtual(VirtualKey::new(0x57)).event(KeyState::Down),
//! ))?;
//! input.send(&InputMessage::Keyboard(
//!     Key::Virtual(VirtualKey::new(0x57)).event(KeyState::Up),
//! ))?;
//! # Ok(())
//! # }
//! ```

#![cfg(windows)]

mod keyboard;
mod mouse;

use std::mem::size_of;

pub use keyboard::{Key, KeyState, KeyboardEvent, ScanCode, VirtualKey};
pub use mouse::{ButtonState, MouseButton, MouseEvent};

use serde::{Deserialize, Serialize};
use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, SendInput};

/// One input signal received from the renderer.
///
/// The wire format is named-field MessagePack and contains exactly one signal.
///
/// ```
/// use nictus_input::{InputMessage, Key, KeyState, MouseEvent, ScanCode};
///
/// let keyboard =
///     InputMessage::Keyboard(Key::Scan(ScanCode::new(0x11, false)).event(KeyState::Down));
/// let encoded = rmp_serde::to_vec_named(&keyboard).unwrap();
/// assert_eq!(InputMessage::from_msgpack(&encoded).unwrap(), keyboard);
///
/// // Bytes emitted by @msgpack/msgpack for the same value.
/// let from_renderer = [
///     0x81, 0xa8, b'k', b'e', b'y', b'b', b'o', b'a', b'r', b'd', 0x82, 0xa3, b'k', b'e', b'y',
///     0x81, 0xa4, b's', b'c', b'a', b'n', 0x82, 0xa4, b'c', b'o', b'd', b'e', 0x11, 0xa8, b'e',
///     b'x', b't', b'e', b'n', b'd', b'e', b'd', 0xc2, 0xa5, b's', b't', b'a', b't', b'e', 0xa4,
///     b'd', b'o', b'w', b'n',
/// ];
/// assert_eq!(
///     InputMessage::from_msgpack(&from_renderer).unwrap(),
///     keyboard
/// );
///
/// let mouse = InputMessage::Mouse(MouseEvent::MoveRelative { dx: 12, dy: -3 });
/// let from_renderer = [
///     0x81, 0xa5, b'm', b'o', b'u', b's', b'e', 0x81, 0xac, b'm', b'o', b'v', b'e', b'R', b'e',
///     b'l', b'a', b't', b'i', b'v', b'e', 0x82, 0xa2, b'd', b'x', 0x0c, 0xa2, b'd', b'y', 0xfd,
/// ];
/// assert_eq!(InputMessage::from_msgpack(&from_renderer).unwrap(), mouse);
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InputMessage {
    /// One keyboard transition.
    Keyboard(KeyboardEvent),
    /// One mouse event.
    Mouse(MouseEvent),
}

impl InputMessage {
    /// Decodes one named-field MessagePack message.
    pub fn from_msgpack(bytes: &[u8]) -> Result<Self> {
        Ok(rmp_serde::from_slice(bytes)?)
    }
}

/// Injects messages received from the renderer.
///
/// Normalized pointer coordinates are mapped into this desktop rectangle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputBounds {
    /// Left edge in Windows virtual-desktop coordinates.
    pub left: i32,
    /// Top edge in Windows virtual-desktop coordinates.
    pub top: i32,
    /// Width in desktop pixels.
    pub width: u32,
    /// Height in desktop pixels.
    pub height: u32,
}

impl InputBounds {
    /// Creates pointer bounds for one monitor or window region.
    pub const fn new(left: i32, top: i32, width: u32, height: u32) -> Self {
        Self {
            left,
            top,
            width,
            height,
        }
    }
}

/// The injector can be shared across threads. It does not own a worker thread
/// or queue.
#[derive(Clone, Copy, Debug, Default)]
pub struct Input {
    bounds: Option<InputBounds>,
}

impl Input {
    /// Creates an injector that confines absolute pointer coordinates to `bounds`.
    pub const fn new(bounds: InputBounds) -> Self {
        Self {
            bounds: Some(bounds),
        }
    }

    /// Injects one message already deserialized by serde at the RTC boundary.
    pub fn send(&self, message: &InputMessage) -> Result<()> {
        match message {
            InputMessage::Keyboard(event) => keyboard::send(*event),
            InputMessage::Mouse(event) => mouse::send(*event, self.bounds),
        }
    }
}

/// Result type used by this crate.
pub type Result<T> = std::result::Result<T, InputError>;

/// An input event could not be inserted into the Windows input stream.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum InputError {
    /// The renderer sent malformed or incompatible MessagePack.
    #[error("invalid input message: {0}")]
    InvalidMessage(#[from] rmp_serde::decode::Error),

    /// A Windows cursor API failed while constraining pointer movement.
    #[error("Windows cursor operation failed: {0}")]
    Windows(#[from] windows::core::Error),

    /// `SendInput` accepted only part of the batch.
    ///
    /// This commonly means another thread locked the input queue or UIPI
    /// blocked injection into a higher-integrity process.
    #[error("SendInput inserted {inserted} of {requested} events; input may be blocked by UIPI")]
    Incomplete {
        /// Number of events inserted by Windows.
        inserted: u32,
        /// Number of events requested by the caller.
        requested: usize,
    },
}

pub(crate) fn send_inputs(inputs: &[INPUT]) -> Result<()> {
    if inputs.is_empty() {
        return Ok(());
    }

    let inserted = unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
    if inserted as usize == inputs.len() {
        return Ok(());
    }

    Err(InputError::Incomplete {
        inserted,
        requested: inputs.len(),
    })
}
