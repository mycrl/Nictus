//! Low-latency Windows keyboard and mouse injection.
//!
//! Input is exported as a USB/IP HID device and attached through usbip-win2, so
//! Raw Input applications see a real USB keyboard and mouse.
//!
//! Gamepad injection is intentionally not part of this crate. The exported USB
//! HID device currently contains keyboard and relative mouse collections only.
//!
//! Deserialize the browser MessagePack with serde into [`InputMessage`], then
//! pass it to the single [`Input::send`] method.
//!
//! ```no_run
//! use nictus_input::{Input, InputBounds, InputMessage, Key, KeyState, VirtualKey};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let mut input = Input::new(InputBounds::new(0, 0, 1920, 1080))?;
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

use std::{
    any::Any,
    collections::VecDeque,
    env, fmt,
    io::Result as IoResult,
    net::{Ipv4Addr, TcpListener as StdTcpListener},
    path::PathBuf,
    process::Command,
    sync::{
        Arc, Mutex,
        mpsc::{SyncSender, sync_channel},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use usbip::{
    ClassCode, Direction, EndpointAttributes, SetupPacket, UsbDevice, UsbEndpoint, UsbInterface,
    UsbInterfaceHandler, UsbIpServer, hid::HidDescriptorType,
};

use windows::Win32::UI::{
    Input::KeyboardAndMouse::{MAPVK_VK_TO_VSC_EX, MapVirtualKeyW},
    WindowsAndMessaging::SetCursorPos,
};

const USBIP_PORT: u16 = 3240;
const USBIP_BUS_ID: &str = "0-0-0";
const REPORT_QUEUE_LIMIT: usize = 64;
const KEYBOARD_REPORT_ID: u8 = 1;
const MOUSE_REPORT_ID: u8 = 2;
const KEYBOARD_REPORT_LEN: usize = 9;
const MOUSE_REPORT_LEN: usize = 8;
const WHEEL_DELTA: i32 = 120;

const MODIFIER_LEFT_CONTROL: u8 = 1 << 0;
const MODIFIER_LEFT_SHIFT: u8 = 1 << 1;
const MODIFIER_LEFT_ALT: u8 = 1 << 2;
const MODIFIER_LEFT_GUI: u8 = 1 << 3;
const MODIFIER_RIGHT_CONTROL: u8 = 1 << 4;
const MODIFIER_RIGHT_SHIFT: u8 = 1 << 5;
const MODIFIER_RIGHT_ALT: u8 = 1 << 6;
const MODIFIER_RIGHT_GUI: u8 = 1 << 7;

const REPORT_DESCRIPTOR: &[u8] = &[
    0x05, 0x01, 0x09, 0x06, 0xA1, 0x01, 0x85, 0x01, 0x05, 0x07, 0x19, 0xE0, 0x29, 0xE7, 0x15, 0x00,
    0x25, 0x01, 0x75, 0x01, 0x95, 0x08, 0x81, 0x02, 0x95, 0x01, 0x75, 0x08, 0x81, 0x01, 0x95, 0x06,
    0x75, 0x08, 0x15, 0x00, 0x26, 0xFF, 0x00, 0x05, 0x07, 0x19, 0x00, 0x29, 0xFF, 0x81, 0x00, 0xC0,
    0x05, 0x01, 0x09, 0x02, 0xA1, 0x01, 0x85, 0x02, 0x09, 0x01, 0xA1, 0x00, 0x05, 0x09, 0x19, 0x01,
    0x29, 0x05, 0x15, 0x00, 0x25, 0x01, 0x95, 0x05, 0x75, 0x01, 0x81, 0x02, 0x95, 0x01, 0x75, 0x03,
    0x81, 0x01, 0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x16, 0x00, 0x80, 0x26, 0xFF, 0x7F, 0x75, 0x10,
    0x95, 0x02, 0x81, 0x06, 0x09, 0x38, 0x15, 0x81, 0x25, 0x7F, 0x75, 0x08, 0x95, 0x01, 0x81, 0x06,
    0x05, 0x0C, 0x0A, 0x38, 0x02, 0x15, 0x81, 0x25, 0x7F, 0x75, 0x08, 0x95, 0x01, 0x81, 0x06, 0xC0,
    0xC0,
];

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

/// One keyboard transition sent from the renderer.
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
}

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

/// One mouse event sent from the renderer.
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
    /// Moves to normalized coordinates inside the capture bounds.
    ///
    /// Coordinates span `0..=65535`, matching the browser input protocol.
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

/// The USB/IP-backed input injector.
#[derive(Debug)]
pub struct Input {
    bounds: Option<InputBounds>,
    usbip: UsbIp,
}

impl Input {
    /// Starts the loopback USB/IP server and attaches its HID device.
    pub fn new(bounds: InputBounds) -> Result<Self> {
        Ok(Self {
            bounds: Some(bounds),
            usbip: UsbIp::start()?,
        })
    }

    /// Injects one message already deserialized by serde at the RTC boundary.
    pub fn send(&mut self, message: &InputMessage) -> Result<()> {
        self.usbip.send(message, self.bounds)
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

    /// A Windows cursor API failed while positioning the pointer.
    #[error("Windows cursor operation failed: {0}")]
    Windows(#[from] windows::core::Error),

    /// A USB/IP operation failed.
    #[error("USB/IP input failed: {0}")]
    UsbIp(String),

    /// usbip-win2 or its command-line client could not be found.
    #[error("usbip-win2 is unavailable; install it or set USBIP_EXE")]
    UsbIpUnavailable,

    /// A USB/IP backend I/O operation failed.
    #[error("USB/IP input I/O failed: {0}")]
    Io(#[from] std::io::Error),

    /// The input event cannot be represented by the HID device.
    #[error("the USB HID input device does not support this event")]
    UnsupportedEvent,
}

type SharedHidHandler = Arc<Mutex<Box<dyn UsbInterfaceHandler + Send>>>;

struct UsbIp {
    handler: SharedHidHandler,
    executable: PathBuf,
    attached_port: Option<u16>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    worker: Option<JoinHandle<()>>,
}

impl fmt::Debug for UsbIp {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UsbIp")
            .field("executable", &self.executable)
            .field("attached_port", &self.attached_port)
            .finish_non_exhaustive()
    }
}

impl UsbIp {
    fn start() -> Result<Self> {
        let executable = env::var_os("USBIP_EXE")
            .map(PathBuf::from)
            .filter(|path| path.is_file())
            .or_else(|| {
                [
                    PathBuf::from(r"C:\Program Files\USBip\usbip.exe"),
                    PathBuf::from(r"C:\Program Files (x86)\USBip\usbip.exe"),
                ]
                .into_iter()
                .find(|path| path.is_file())
            })
            .or_else(|| {
                env::var_os("PATH").and_then(|path| {
                    env::split_paths(&path)
                        .map(|directory| directory.join("usbip.exe"))
                        .find(|path| path.is_file())
                })
            })
            .ok_or(InputError::UsbIpUnavailable)?;

        let handler: SharedHidHandler = Arc::new(Mutex::new(Box::new(NictusHidHandler::new())));

        let mut device = UsbDevice::new(0);
        device.bus_id = USBIP_BUS_ID.to_owned();
        device.vendor_id = 0x4E43;
        device.product_id = 0x0001;
        device.usb_version = 0x0200u16.into();
        device.device_bcd = 0x0100u16.into();
        device.set_manufacturer_name("Nictus");
        device.set_product_name("Nictus USB Input");
        device.set_serial_number("NICTUS-USBIP-INPUT");
        device.set_configuration_name("Nictus USB Input");

        let device = device.with_interface(
            ClassCode::HID as u8,
            0,
            0,
            Some("Nictus HID"),
            vec![UsbEndpoint {
                address: 0x81,
                attributes: EndpointAttributes::Interrupt as u8,
                max_packet_size: 16,
                interval: 1,
            }],
            handler.clone(),
        );

        let server = Arc::new(UsbIpServer::new_simulated(vec![device]));
        let listener = StdTcpListener::bind((Ipv4Addr::LOCALHOST, USBIP_PORT))?;
        listener.set_nonblocking(true)?;

        let (ready_tx, ready_rx) = sync_channel(1);
        let (stop, stop_rx) = tokio::sync::oneshot::channel();
        let worker = thread::Builder::new()
            .name("nictus-usbip".to_owned())
            .spawn(move || Self::run_server(listener, server, ready_tx, stop_rx))?;

        match ready_rx.recv() {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                let _ = worker.join();

                return Err(InputError::UsbIp(error));
            }
            Err(error) => {
                let _ = worker.join();

                return Err(InputError::UsbIp(error.to_string()));
            }
        }

        let mut input = Self {
            handler,
            executable,
            attached_port: None,
            stop: Some(stop),
            worker: Some(worker),
        };

        if let Err(error) = input.attach() {
            input.stop_server();

            return Err(error);
        }

        Ok(input)
    }

    fn send(&mut self, message: &InputMessage, bounds: Option<InputBounds>) -> Result<()> {
        self.handler
            .lock()
            .map_err(|error| InputError::UsbIp(error.to_string()))?
            .as_any()
            .downcast_mut::<NictusHidHandler>()
            .ok_or(InputError::UsbIpUnavailable)?
            .send(message, bounds)
    }

    fn attach(&mut self) -> Result<()> {
        let output = Command::new(&self.executable)
            .args(["attach", "-r", "127.0.0.1", "-b", USBIP_BUS_ID])
            .output()?;

        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let text = format!("{} {}", stdout.trim(), stderr.trim());
        let text = text.trim();
        if !output.status.success() {
            return Err(InputError::UsbIp(format!("usbip attach failed: {text}")));
        }

        self.attached_port = text.lines().find_map(|line| {
            if !line.to_ascii_lowercase().contains("port") {
                return None;
            }

            line.split_whitespace().rev().find_map(|word| {
                word.trim_matches(|character: char| !character.is_ascii_digit())
                    .parse()
                    .ok()
            })
        });

        Ok(())
    }

    fn run_server(
        listener: StdTcpListener,
        server: Arc<UsbIpServer>,
        ready: SyncSender<std::result::Result<(), String>>,
        mut stop: tokio::sync::oneshot::Receiver<()>,
    ) {
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(error) => {
                let _ = ready.send(Err(error.to_string()));

                return;
            }
        };

        runtime.block_on(async move {
            let listener = match tokio::net::TcpListener::from_std(listener) {
                Ok(listener) => listener,
                Err(error) => {
                    let _ = ready.send(Err(error.to_string()));

                    return;
                }
            };

            let _ = ready.send(Ok(()));

            loop {
                tokio::select! {
                    _ = &mut stop => break,
                    accepted = listener.accept() => {
                        let Ok((mut socket, _)) = accepted else {
                            continue;
                        };

                        let server = server.clone();
                        tokio::spawn(async move {
                            let _ = usbip::handler(&mut socket, server).await;
                        });
                    }
                }
            }
        });
    }

    fn release_all(&mut self) {
        if let Ok(mut handler) = self.handler.lock()
            && let Some(handler) = handler.as_any().downcast_mut::<NictusHidHandler>()
        {
            handler.release_all();
        }
    }

    fn stop_server(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }

        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for UsbIp {
    fn drop(&mut self) {
        self.release_all();
        thread::sleep(Duration::from_millis(20));

        if let Some(port) = self.attached_port
            && let Err(error) = Command::new(&self.executable)
                .args(["detach", "-p", &port.to_string()])
                .output()
        {
            tracing::error!("failed to detach Nictus USB/IP device: {error}");
        }

        self.stop_server();
    }
}

#[derive(Debug)]
struct NictusHidHandler {
    pending_reports: VecDeque<Vec<u8>>,
    modifiers: u8,
    keys: [u8; 6],
    buttons: u8,
    wheel_remainder: i32,
    horizontal_wheel_remainder: i32,
}

impl NictusHidHandler {
    fn new() -> Self {
        Self {
            pending_reports: VecDeque::new(),
            modifiers: 0,
            keys: [0; 6],
            buttons: 0,
            wheel_remainder: 0,
            horizontal_wheel_remainder: 0,
        }
    }

    fn send(&mut self, message: &InputMessage, bounds: Option<InputBounds>) -> Result<()> {
        match message {
            InputMessage::Keyboard(event) => self.send_keyboard(*event),
            InputMessage::Mouse(event) => self.send_mouse(*event, bounds),
        }
    }

    fn send_keyboard(&mut self, event: KeyboardEvent) -> Result<()> {
        match key_to_hid(event.key())? {
            HidKey::Modifier(mask) => match event.state() {
                KeyState::Down => self.modifiers |= mask,
                KeyState::Up => self.modifiers &= !mask,
            },
            HidKey::Usage(usage) => match event.state() {
                KeyState::Down => {
                    if !self.keys.contains(&usage) {
                        let Some(slot) = self.keys.iter_mut().find(|key| **key == 0) else {
                            return Err(InputError::UnsupportedEvent);
                        };

                        *slot = usage;
                    }
                }
                KeyState::Up => {
                    if let Some(slot) = self.keys.iter_mut().find(|key| **key == usage) {
                        *slot = 0;
                    }
                }
            },
        }

        self.queue_report(self.keyboard_report().to_vec());

        Ok(())
    }

    fn send_mouse(&mut self, event: MouseEvent, bounds: Option<InputBounds>) -> Result<()> {
        match event {
            MouseEvent::MoveRelative { dx, dy } => self.send_mouse_motion(dx, dy),
            MouseEvent::MoveAbsolute { x, y } => {
                let bounds = bounds.ok_or(InputError::UnsupportedEvent)?;
                if bounds.width == 0 || bounds.height == 0 {
                    return Err(InputError::UnsupportedEvent);
                }

                let target_x = i64::from(bounds.left)
                    + i64::from(x) * i64::from(bounds.width.saturating_sub(1)) / 65_535;

                let target_y = i64::from(bounds.top)
                    + i64::from(y) * i64::from(bounds.height.saturating_sub(1)) / 65_535;

                let target_x = i32::try_from(target_x).map_err(|_| InputError::UnsupportedEvent)?;
                let target_y = i32::try_from(target_y).map_err(|_| InputError::UnsupportedEvent)?;

                unsafe {
                    SetCursorPos(target_x, target_y)?;
                }

                Ok(())
            }
            MouseEvent::Button { button, state } => {
                let mask = button_mask(button);

                match state {
                    ButtonState::Down => self.buttons |= mask,
                    ButtonState::Up => self.buttons &= !mask,
                }

                self.queue_report(self.mouse_report(0, 0, 0, 0).to_vec());

                Ok(())
            }
            MouseEvent::Wheel { delta } => {
                let total = self.wheel_remainder.saturating_add(delta.wrapping_neg());
                let steps = total / WHEEL_DELTA;

                self.wheel_remainder = total % WHEEL_DELTA;

                self.send_wheel_steps(steps, 0)
            }
            MouseEvent::HorizontalWheel { delta } => {
                let total = self.horizontal_wheel_remainder.saturating_add(delta);
                let steps = total / WHEEL_DELTA;

                self.horizontal_wheel_remainder = total % WHEEL_DELTA;

                self.send_wheel_steps(0, steps)
            }
        }
    }

    fn send_mouse_motion(&mut self, mut dx: i32, mut dy: i32) -> Result<()> {
        while dx != 0 || dy != 0 {
            let step_x = dx.clamp(i32::from(i16::MIN), i32::from(i16::MAX));
            let step_y = dy.clamp(i32::from(i16::MIN), i32::from(i16::MAX));

            self.queue_report(
                self.mouse_report(step_x as i16, step_y as i16, 0, 0)
                    .to_vec(),
            );

            dx -= step_x;
            dy -= step_y;
        }

        Ok(())
    }

    fn send_wheel_steps(&mut self, mut vertical: i32, mut horizontal: i32) -> Result<()> {
        while vertical != 0 || horizontal != 0 {
            let step_vertical = vertical.clamp(i32::from(i8::MIN), i32::from(i8::MAX));
            let step_horizontal = horizontal.clamp(i32::from(i8::MIN), i32::from(i8::MAX));

            self.queue_report(
                self.mouse_report(0, 0, step_vertical as i8, step_horizontal as i8)
                    .to_vec(),
            );

            vertical -= step_vertical;
            horizontal -= step_horizontal;
        }

        Ok(())
    }

    fn queue_report(&mut self, report: Vec<u8>) {
        if self.pending_reports.len() >= REPORT_QUEUE_LIMIT {
            self.pending_reports.pop_front();
        }

        self.pending_reports.push_back(report);
    }

    fn keyboard_report(&self) -> [u8; KEYBOARD_REPORT_LEN] {
        let mut report = [0; KEYBOARD_REPORT_LEN];
        report[0] = KEYBOARD_REPORT_ID;
        report[1] = self.modifiers;
        report[3..].copy_from_slice(&self.keys);
        report
    }

    fn mouse_report(&self, dx: i16, dy: i16, wheel: i8, horizontal: i8) -> [u8; MOUSE_REPORT_LEN] {
        let mut report = [0; MOUSE_REPORT_LEN];
        report[0] = MOUSE_REPORT_ID;
        report[1] = self.buttons;
        report[2..4].copy_from_slice(&dx.to_le_bytes());
        report[4..6].copy_from_slice(&dy.to_le_bytes());
        report[6] = wheel as u8;
        report[7] = horizontal as u8;
        report
    }

    fn release_all(&mut self) {
        self.modifiers = 0;
        self.keys = [0; 6];
        self.buttons = 0;

        self.queue_report(self.keyboard_report().to_vec());
        self.queue_report(self.mouse_report(0, 0, 0, 0).to_vec());
    }
}

impl UsbInterfaceHandler for NictusHidHandler {
    fn handle_urb(
        &mut self,
        _interface: &UsbInterface,
        endpoint: UsbEndpoint,
        transfer_buffer_length: u32,
        setup: SetupPacket,
        _request: &[u8],
    ) -> IoResult<Vec<u8>> {
        if endpoint.is_ep0() {
            let max_length = usize::from(setup.length).min(transfer_buffer_length as usize);
            let mut response = match (setup.request_type, setup.request) {
                (0x81, 0x06) if setup.value >> 8 == u16::from(HidDescriptorType::Report as u8) => {
                    REPORT_DESCRIPTOR.to_vec()
                }
                (0x81, 0x06) if setup.value >> 8 == u16::from(HidDescriptorType::Hid as u8) => {
                    vec![
                        0x09,
                        HidDescriptorType::Hid as u8,
                        0x11,
                        0x01,
                        0x00,
                        0x01,
                        HidDescriptorType::Report as u8,
                        REPORT_DESCRIPTOR.len() as u8,
                        (REPORT_DESCRIPTOR.len() >> 8) as u8,
                    ]
                }
                (0xA1, 0x01) => match setup.value as u8 {
                    KEYBOARD_REPORT_ID => self.keyboard_report().to_vec(),
                    MOUSE_REPORT_ID => self.mouse_report(0, 0, 0, 0).to_vec(),
                    _ => Vec::new(),
                },
                (0xA1, 0x02) => vec![0],
                (0xA1, 0x03) => vec![1],
                (0x81, 0x00) => vec![0, 0],
                (0x81, 0x0A) => vec![0],
                (_, 0x01 | 0x03 | 0x09 | 0x0A | 0x0B) => Vec::new(),
                (request_type, _) if request_type & 0x80 != 0 => vec![0; max_length],
                _ => Vec::new(),
            };

            response.truncate(max_length);

            return Ok(response);
        }
        if endpoint.attributes == EndpointAttributes::Interrupt as u8
            && endpoint.direction() == Direction::In
        {
            return Ok(self.pending_reports.pop_front().unwrap_or_default());
        }

        Ok(Vec::new())
    }

    fn get_class_specific_descriptor(&self) -> Vec<u8> {
        vec![
            0x09,
            HidDescriptorType::Hid as u8,
            0x11,
            0x01,
            0x00,
            0x01,
            HidDescriptorType::Report as u8,
            REPORT_DESCRIPTOR.len() as u8,
            (REPORT_DESCRIPTOR.len() >> 8) as u8,
        ]
    }

    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
}

#[derive(Clone, Copy)]
enum HidKey {
    Modifier(u8),
    Usage(u8),
}

fn key_to_hid(key: Key) -> Result<HidKey> {
    let scan = match key {
        Key::Scan(scan) => scan,
        Key::Virtual(key) => {
            let mapped = unsafe { MapVirtualKeyW(u32::from(key.get()), MAPVK_VK_TO_VSC_EX) };
            if mapped == 0 {
                return Err(InputError::UnsupportedEvent);
            }

            ScanCode::new((mapped & 0xff) as u16, mapped >> 8 == 0xe0)
        }
    };

    let modifier = match (scan.code(), scan.is_extended()) {
        (0x1d, false) => Some(MODIFIER_LEFT_CONTROL),
        (0x1d, true) => Some(MODIFIER_RIGHT_CONTROL),
        (0x2a, false) => Some(MODIFIER_LEFT_SHIFT),
        (0x36, false) => Some(MODIFIER_RIGHT_SHIFT),
        (0x38, false) => Some(MODIFIER_LEFT_ALT),
        (0x38, true) => Some(MODIFIER_RIGHT_ALT),
        (0x5b, true) => Some(MODIFIER_LEFT_GUI),
        (0x5c, true) => Some(MODIFIER_RIGHT_GUI),
        _ => None,
    };

    if let Some(mask) = modifier {
        return Ok(HidKey::Modifier(mask));
    }

    let index = usize::from(scan.code());
    let usage = if scan.is_extended() {
        EXTENDED_SCAN_USAGE.get(index).copied().unwrap_or_default()
    } else {
        SCAN_USAGE.get(index).copied().unwrap_or_default()
    };

    (usage != 0)
        .then_some(HidKey::Usage(usage))
        .ok_or(InputError::UnsupportedEvent)
}

fn button_mask(button: MouseButton) -> u8 {
    match button {
        MouseButton::Left => 1 << 0,
        MouseButton::Right => 1 << 1,
        MouseButton::Middle => 1 << 2,
        MouseButton::X1 => 1 << 3,
        MouseButton::X2 => 1 << 4,
    }
}

const SCAN_USAGE: [u8; 0x64] = build_scan_usage();
const EXTENDED_SCAN_USAGE: [u8; 0x64] = build_extended_scan_usage();

const fn build_scan_usage() -> [u8; 0x64] {
    let mut usage = [0; 0x64];
    usage[0x01] = 0x29;
    usage[0x02] = 0x1e;
    usage[0x03] = 0x1f;
    usage[0x04] = 0x20;
    usage[0x05] = 0x21;
    usage[0x06] = 0x22;
    usage[0x07] = 0x23;
    usage[0x08] = 0x24;
    usage[0x09] = 0x25;
    usage[0x0a] = 0x26;
    usage[0x0b] = 0x27;
    usage[0x0c] = 0x2d;
    usage[0x0d] = 0x2e;
    usage[0x0e] = 0x2a;
    usage[0x0f] = 0x2b;
    usage[0x10] = 0x14;
    usage[0x11] = 0x1a;
    usage[0x12] = 0x08;
    usage[0x13] = 0x15;
    usage[0x14] = 0x17;
    usage[0x15] = 0x1c;
    usage[0x16] = 0x18;
    usage[0x17] = 0x0c;
    usage[0x18] = 0x12;
    usage[0x19] = 0x13;
    usage[0x1a] = 0x2f;
    usage[0x1b] = 0x30;
    usage[0x1c] = 0x28;
    usage[0x1e] = 0x04;
    usage[0x1f] = 0x16;
    usage[0x20] = 0x07;
    usage[0x21] = 0x09;
    usage[0x22] = 0x0a;
    usage[0x23] = 0x0b;
    usage[0x24] = 0x0d;
    usage[0x25] = 0x0e;
    usage[0x26] = 0x0f;
    usage[0x27] = 0x33;
    usage[0x28] = 0x34;
    usage[0x29] = 0x35;
    usage[0x2b] = 0x31;
    usage[0x2c] = 0x1d;
    usage[0x2d] = 0x1b;
    usage[0x2e] = 0x06;
    usage[0x2f] = 0x19;
    usage[0x30] = 0x05;
    usage[0x31] = 0x11;
    usage[0x32] = 0x10;
    usage[0x33] = 0x36;
    usage[0x34] = 0x37;
    usage[0x35] = 0x38;
    usage[0x37] = 0x55;
    usage[0x39] = 0x2c;
    usage[0x3a] = 0x39;
    usage[0x3b] = 0x3a;
    usage[0x3c] = 0x3b;
    usage[0x3d] = 0x3c;
    usage[0x3e] = 0x3d;
    usage[0x3f] = 0x3e;
    usage[0x40] = 0x3f;
    usage[0x41] = 0x40;
    usage[0x42] = 0x41;
    usage[0x43] = 0x42;
    usage[0x44] = 0x43;
    usage[0x45] = 0x53;
    usage[0x46] = 0x47;
    usage[0x47] = 0x59;
    usage[0x48] = 0x5a;
    usage[0x49] = 0x5b;
    usage[0x4a] = 0x56;
    usage[0x4b] = 0x5c;
    usage[0x4c] = 0x5d;
    usage[0x4d] = 0x5e;
    usage[0x4e] = 0x57;
    usage[0x4f] = 0x5f;
    usage[0x50] = 0x60;
    usage[0x51] = 0x61;
    usage[0x52] = 0x62;
    usage[0x53] = 0x63;
    usage[0x56] = 0x64;
    usage[0x57] = 0x44;
    usage[0x58] = 0x45;
    usage[0x59] = 0x67;
    usage
}

const fn build_extended_scan_usage() -> [u8; 0x64] {
    let mut usage = [0; 0x64];
    usage[0x1c] = 0x28;
    usage[0x35] = 0x54;
    usage[0x37] = 0x46;
    usage[0x47] = 0x4a;
    usage[0x48] = 0x52;
    usage[0x49] = 0x4b;
    usage[0x4b] = 0x50;
    usage[0x4d] = 0x4f;
    usage[0x4f] = 0x4d;
    usage[0x50] = 0x51;
    usage[0x51] = 0x4e;
    usage[0x52] = 0x49;
    usage[0x53] = 0x4c;
    usage[0x5d] = 0x65;
    usage[0x5e] = 0x66;
    usage[0x5f] = 0x32;
    usage
}
