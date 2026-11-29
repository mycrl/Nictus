#![cfg(windows)]
#![warn(missing_docs)]
#![warn(unsafe_op_in_unsafe_fn)]

//! Windows hardware interop for Nictus video components.
//!
//! [`EncoderHardware`] owns the encoder-side D3D11 device and imports producer
//! textures through shared NT handles when the devices differ. Imported
//! textures are returned as reference-counted [`TextureLease`] values so the
//! codec can transfer the lease into FFmpeg without performing D3D operations.
//!
//! ```no_run
//! use std::sync::Arc;
//!
//! use nictus_hal::{EncoderHardware, HardwareBackend, Texture};
//!
//! fn import(texture: Arc<Texture>) -> Result<(), Box<dyn std::error::Error>> {
//!     let mut hardware = EncoderHardware::new(HardwareBackend::Nvidia)?;
//!     let lease = hardware.import(texture, 0, 1920, 1080)?;
//!     let _texture_handle = lease.raw_texture();
//!     Ok(())
//! }
//! ```

mod direct3d;

use std::{
    collections::HashMap,
    ffi::c_void,
    mem::ManuallyDrop,
    sync::{Arc, Weak},
};

use thiserror::Error;
use windows::{
    Win32::Graphics::{
        Direct3D11::{D3D11_BIND_RENDER_TARGET, ID3D11Device},
        Dxgi::IDXGIKeyedMutex,
    },
    core::Interface,
};

pub use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D as Texture;

/// Hardware backend used by an encoder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HardwareBackend {
    /// NVIDIA encoder using D3D11 interop.
    Nvidia,
    /// Intel Quick Sync Video using D3D11 interop.
    Intel,
}

/// Failure while creating or using an encoder hardware device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum HardwareError {
    /// No adapter exists for the requested backend.
    #[error("no adapter is available for the requested hardware backend")]
    AdapterUnavailable,
    /// D3D11 device creation failed.
    #[error("failed to create the encoder hardware device")]
    CreateDevice,
    /// The texture is not NV12.
    #[error("hardware texture must use NV12")]
    UnsupportedTextureFormat,
    /// The texture dimensions or array index are invalid.
    #[error("hardware texture does not match the requested frame")]
    TextureMismatch,
    /// The texture cannot be opened on the encoder device.
    #[error("failed to open the shared hardware texture")]
    OpenSharedTexture,
    /// The texture could not be synchronized for reading.
    #[error("failed to acquire the shared hardware texture")]
    AcquireTexture,
}

/// Encoder-side D3D11 device.
pub struct HardwareDevice {
    device: ID3D11Device,
}

impl HardwareDevice {
    /// Returns a retained native device handle for transfer to FFmpeg.
    ///
    /// The caller owns one strong reference and must release it exactly once.
    /// FFmpeg's D3D11 hardware-device context satisfies this contract by
    /// releasing the device when the context is freed.
    pub fn retain_handle(&self) -> *mut c_void {
        // Cloning a COM interface retains it. ManuallyDrop transfers that
        // retained reference to the caller.
        let device = ManuallyDrop::new(self.device.clone());
        device.as_raw().cast()
    }

    /// Returns the D3D11 bind flags required by the encoder's device context.
    pub fn bind_flags(&self) -> u32 {
        D3D11_BIND_RENDER_TARGET.0 as u32
    }
}

/// Encoder hardware device and imported texture cache.
///
/// Create one instance for each stateful video encoder. The instance
/// serializes texture imports and is not intended to be shared between
/// encoders.
pub struct EncoderHardware {
    device: HardwareDevice,
    imported: HashMap<usize, ImportedTexture>,
}

impl EncoderHardware {
    /// Creates the encoder device for `backend`.
    pub fn new(backend: HardwareBackend) -> Result<Self, HardwareError> {
        Self::create(backend)
    }

    /// Returns the encoder-side device.
    pub fn device(&self) -> &HardwareDevice {
        &self.device
    }

    /// Imports one producer texture for reading by the encoder.
    ///
    /// The texture must be NV12, match `width` and `height`, and contain
    /// `array_index`. The returned lease releases the consumer-side keyed
    /// mutex when dropped.
    pub fn import(
        &mut self,
        texture: Arc<Texture>,
        array_index: u32,
        width: u32,
        height: u32,
    ) -> Result<Arc<TextureLease>, HardwareError> {
        self.import_texture(texture, array_index, width, height)
    }
}

/// A readable encoder texture that owns its producer and synchronization state.
pub struct TextureLease {
    _producer: Arc<Texture>,
    texture: Texture,
    keyed_mutex: Option<IDXGIKeyedMutex>,
}

impl TextureLease {
    /// Returns the encoder-side native texture handle.
    ///
    /// The handle remains valid while this lease is alive.
    pub fn raw_texture(&self) -> *mut c_void {
        self.texture.as_raw().cast()
    }
}

struct ImportedTexture {
    producer: Weak<Texture>,
    texture: Texture,
    keyed_mutex: Option<IDXGIKeyedMutex>,
}
