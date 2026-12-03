use serde::{Deserialize, Serialize};
use windows::Win32::{
    Foundation::POINT,
    UI::{
        Input::KeyboardAndMouse::{
            INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL,
            MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
            MOUSEEVENTF_MOVE, MOUSEEVENTF_MOVE_NOCOALESCE, MOUSEEVENTF_RIGHTDOWN,
            MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN,
            MOUSEEVENTF_XUP, MOUSEINPUT,
        },
        WindowsAndMessaging::{
            GetCursorPos, GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
            SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SetCursorPos,
        },
    },
};

use crate::{InputBounds, Result, send_inputs};

/// A mouse button.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MouseButton {
    /// Primary button.
    Left,
    /// Secondary button.
    Right,
    /// Wheel button.
    Middle,
    /// First extended button.
    X1,
    /// Second extended button.
    X2,
}

/// Whether a mouse button is pressed or released.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ButtonState {
    /// Press the button.
    Down,
    /// Release the button.
    Up,
}

/// One mouse event accepted by [`crate::Input::send`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MouseEvent {
    /// Moves relative to the current pointer position.
    MoveRelative {
        /// Horizontal movement in mouse units.
        dx: i32,
        /// Vertical movement in mouse units.
        dy: i32,
    },
    /// Moves to normalized coordinates inside the injector's configured bounds.
    ///
    /// Coordinates span `0..=65535`, matching the Windows absolute mouse
    /// coordinate range.
    MoveAbsolute {
        /// Normalized horizontal coordinate.
        x: u16,
        /// Normalized vertical coordinate.
        y: u16,
    },
    /// Presses or releases a button.
    Button {
        /// Button to update.
        button: MouseButton,
        /// New button state.
        state: ButtonState,
    },
    /// Rotates the vertical wheel.
    Wheel {
        /// Browser-style signed wheel delta; positive values scroll down and
        /// one notch is normally `120`.
        delta: i32,
    },
    /// Rotates the horizontal wheel.
    HorizontalWheel {
        /// Signed wheel delta; one notch is normally `120`.
        delta: i32,
    },
}

impl MouseEvent {
    fn to_input(self, bounds: Option<InputBounds>) -> INPUT {
        let mouse = match self {
            Self::MoveRelative { dx, dy } => MOUSEINPUT {
                dx,
                dy,
                mouseData: 0,
                dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_MOVE_NOCOALESCE,
                time: 0,
                dwExtraInfo: 0,
            },
            Self::MoveAbsolute { x, y } => {
                let (x, y) = absolute_coordinates(x, y, bounds);

                MOUSEINPUT {
                    dx: i32::from(x),
                    dy: i32::from(y),
                    mouseData: 0,
                    dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                    time: 0,
                    dwExtraInfo: 0,
                }
            }
            Self::Button { button, state } => {
                let (down, up, data) = match button {
                    MouseButton::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
                    MouseButton::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
                    MouseButton::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
                    MouseButton::X1 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, 1),
                    MouseButton::X2 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, 2),
                };

                MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: data,
                    dwFlags: match state {
                        ButtonState::Down => down,
                        ButtonState::Up => up,
                    },
                    time: 0,
                    dwExtraInfo: 0,
                }
            }
            Self::Wheel { delta } => MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: delta.wrapping_neg() as u32,
                dwFlags: MOUSEEVENTF_WHEEL,
                time: 0,
                dwExtraInfo: 0,
            },
            Self::HorizontalWheel { delta } => MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: delta as u32,
                dwFlags: MOUSEEVENTF_HWHEEL,
                time: 0,
                dwExtraInfo: 0,
            },
        };

        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 { mi: mouse },
        }
    }
}

fn absolute_coordinates(x: u16, y: u16, bounds: Option<InputBounds>) -> (u16, u16) {
    let Some(bounds) = bounds else {
        return (x, y);
    };
    if bounds.width == 0 || bounds.height == 0 {
        return (x, y);
    }

    let virtual_left = i64::from(unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) });
    let virtual_top = i64::from(unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) });
    let virtual_width = i64::from(unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) });
    let virtual_height = i64::from(unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) });

    if virtual_width <= 1 || virtual_height <= 1 {
        return (x, y);
    }

    normalize_absolute(
        x,
        y,
        bounds,
        InputBounds::new(
            i32::try_from(virtual_left).unwrap_or(i32::MIN),
            i32::try_from(virtual_top).unwrap_or(i32::MIN),
            u32::try_from(virtual_width).unwrap_or(u32::MAX),
            u32::try_from(virtual_height).unwrap_or(u32::MAX),
        ),
    )
}

fn normalize_absolute(
    x: u16,
    y: u16,
    bounds: InputBounds,
    virtual_desktop: InputBounds,
) -> (u16, u16) {
    let target_x = i64::from(bounds.left)
        + (i64::from(x) * i64::from(bounds.width.saturating_sub(1)) / 65_535);
    let target_y = i64::from(bounds.top)
        + (i64::from(y) * i64::from(bounds.height.saturating_sub(1)) / 65_535);
    let virtual_left = i64::from(virtual_desktop.left);
    let virtual_top = i64::from(virtual_desktop.top);
    let virtual_width = i64::from(virtual_desktop.width);
    let virtual_height = i64::from(virtual_desktop.height);

    let normalize = |position: i64, origin: i64, extent: i64| {
        ((position - origin).clamp(0, extent - 1) * 65_535 / (extent - 1)) as u16
    };

    (
        normalize(target_x, virtual_left, virtual_width),
        normalize(target_y, virtual_top, virtual_height),
    )
}

pub(crate) fn send(event: MouseEvent, bounds: Option<InputBounds>) -> Result<()> {
    if let (Some(bounds), MouseEvent::MoveRelative { dx, dy }) = (bounds, event) {
        return send_relative(dx, dy, bounds);
    }

    send_inputs(&[event.to_input(bounds)])
}

fn send_relative(dx: i32, dy: i32, bounds: InputBounds) -> Result<()> {
    let mut current = POINT::default();
    unsafe {
        GetCursorPos(&mut current)?;
    }

    let left = i64::from(bounds.left);
    let top = i64::from(bounds.top);
    let right = left + i64::from(bounds.width.saturating_sub(1));
    let bottom = top + i64::from(bounds.height.saturating_sub(1));
    let desired_x = (i64::from(current.x) + i64::from(dx)).clamp(left, right);
    let desired_y = (i64::from(current.y) + i64::from(dy)).clamp(top, bottom);

    if i64::from(current.x) < left
        || i64::from(current.x) > right
        || i64::from(current.y) < top
        || i64::from(current.y) > bottom
    {
        unsafe {
            SetCursorPos(desired_x as i32, desired_y as i32)?;
        }

        return Ok(());
    }

    let adjusted = MouseEvent::MoveRelative {
        dx: i32::try_from(desired_x - i64::from(current.x)).unwrap_or_default(),
        dy: i32::try_from(desired_y - i64::from(current.y)).unwrap_or_default(),
    };
    if let MouseEvent::MoveRelative { dx: 0, dy: 0 } = adjusted {
        return Ok(());
    }

    send_inputs(&[adjusted.to_input(None)])
}

#[cfg(test)]
mod tests {
    use super::{InputBounds, normalize_absolute};

    #[test]
    fn absolute_coordinates_target_right_monitor() {
        let target = InputBounds::new(1920, 0, 1920, 1080);
        let desktop = InputBounds::new(0, 0, 3840, 1080);

        assert_eq!(normalize_absolute(0, 0, target, desktop), (32776, 0));
        assert_eq!(
            normalize_absolute(65535, 65535, target, desktop),
            (65535, 65535)
        );
    }

    #[test]
    fn absolute_coordinates_target_negative_monitor() {
        let target = InputBounds::new(-1920, -200, 1920, 1080);
        let desktop = InputBounds::new(-1920, -200, 3840, 1280);

        assert_eq!(normalize_absolute(0, 0, target, desktop), (0, 0));
        assert_eq!(
            normalize_absolute(65535, 65535, target, desktop),
            (32758, 55287)
        );
    }
}
