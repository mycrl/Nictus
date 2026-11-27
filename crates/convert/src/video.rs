//! D3D11 texture scaling and format conversion through libplacebo.
//!
//! The crate intentionally exposes only two operations: create a reusable
//! converter for a D3D11 device, and render one texture into another. No CPU
//! transfer or intermediate queue is involved.

#![cfg(windows)]

use std::{
    ffi::{CStr, c_int},
    ptr::NonNull,
};

pub use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::core::Interface;

/// Errors returned by the libplacebo D3D11 wrapper.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Converter or renderer creation failed.
    #[error("libplacebo converter creation failed: {0}")]
    Create(&'static str),

    /// Texture validation, wrapping, or rendering failed.
    #[error("libplacebo conversion failed: {0}")]
    Convert(&'static str),
}

/// Result type used by this crate.
pub type Result<T> = std::result::Result<T, Error>;

/// Reusable D3D11 scaling and format converter.
///
/// Supported input formats:
/// - `DXGI_FORMAT_B8G8R8A8_UNORM`
/// - `DXGI_FORMAT_R8G8B8A8_UNORM`
///
/// Supported output formats:
/// - `DXGI_FORMAT_B8G8R8A8_UNORM`
/// - `DXGI_FORMAT_R8G8B8A8_UNORM`
/// - `DXGI_FORMAT_NV12`
///
/// Textures must be single-mip, single-sample `D3D11_USAGE_DEFAULT`
/// resources. Source textures need shader-resource binding and target textures
/// need render-target binding.
///
/// A converter may move between threads while idle, but it is intentionally
/// not `Sync`. Call [`Converter::convert`] from only one thread at a time.
///
/// # Example
///
/// ```no_run
/// use convert::Converter;
/// # use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
/// # fn convert(
/// #     device: &ID3D11Device,
/// #     source: &ID3D11Texture2D,
/// #     target: &ID3D11Texture2D,
/// # ) -> Result<(), Box<dyn std::error::Error>> {
/// let mut converter = Converter::new(device)?;
/// converter.convert(source, target)?;
/// # Ok(())
/// # }
/// ```
pub struct Converter {
    raw: NonNull<crate::sys::plx_converter>,
}

// The converter can move to another thread as long as it is not used
// concurrently. It remains intentionally not `Sync`.
unsafe impl Send for Converter {}

impl Converter {
    /// Creates a reusable converter around an existing D3D11 device.
    ///
    /// libplacebo takes its own reference to the device.
    pub fn new(device: &ID3D11Device) -> Result<Self> {
        let mut raw = std::ptr::null_mut();
        let status = unsafe {
            crate::sys::plx_converter_create(device.as_raw(), std::ptr::from_mut(&mut raw))
        };

        if status != 0 {
            return Err(Error::Create(Self::status_message(status)));
        }

        NonNull::new(raw)
            .map(|raw| Self { raw })
            .ok_or(Error::Create("converter returned a null handle"))
    }

    /// Scales and converts `source` into `target`.
    ///
    /// Target dimensions and format are taken from `target`'s D3D11 descriptor,
    /// so a single call performs both scaling and format conversion.
    pub fn convert(&mut self, source: &ID3D11Texture2D, target: &ID3D11Texture2D) -> Result<()> {
        let status =
            unsafe { crate::sys::plx_convert(self.raw.as_ptr(), source.as_raw(), target.as_raw()) };
        if status == 0 {
            Ok(())
        } else {
            Err(Error::Convert(Self::status_message(status)))
        }
    }

    fn status_message(status: c_int) -> &'static str {
        let message = unsafe { crate::sys::plx_status_string(status) };
        if message.is_null() {
            return "unknown libplacebo error";
        }

        unsafe { CStr::from_ptr(message) }
            .to_str()
            .unwrap_or("unknown libplacebo error")
    }
}

impl Drop for Converter {
    fn drop(&mut self) {
        unsafe {
            crate::sys::plx_converter_destroy(self.raw.as_ptr());
        }
    }
}
