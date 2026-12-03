#![cfg(windows)]
#![warn(missing_docs)]
#![warn(unsafe_op_in_unsafe_fn)]

//! Windows hardware interop for Nictus video components.
//!
//! One [`Graphics`] value owns the D3D11 device shared by capture, conversion,
//! and encoding. [`Texture`] values retain that device through an [`Arc`], so
//! texture lifetime does not depend on capture-frame callbacks.
//!
//! ```no_run
//! use std::sync::Arc;
//!
//! use nictus_hal::Graphics;
//!
//! let graphics = Arc::new(Graphics::new()?);
//! let _device = graphics.device();
//! # Ok::<(), nictus_hal::GraphicsError>(())
//! ```

mod texture_slots;

pub use texture_slots::{DEFAULT_VIDEO_SLOT_COUNT, TextureSlots};
pub use windows;

use std::{ffi::c_void, mem::ManuallyDrop, sync::Arc};

use convert::Converter;
use parking_lot::Mutex;
use thiserror::Error;
use windows::{
    Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::{
                D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_11_0,
                D3D_FEATURE_LEVEL_11_1,
            },
            Direct3D11::{
                D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
                D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device,
                ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
            },
            Dxgi::{
                Common::{
                    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12,
                    DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC,
                },
                IDXGIDevice,
            },
        },
    },
    core::Interface,
};

/// Failure while creating or using shared D3D11 graphics resources.
#[derive(Debug, Error)]
pub enum GraphicsError {
    /// A Windows or Direct3D API call failed.
    #[error(transparent)]
    Windows(#[from] windows::core::Error),

    /// Direct3D returned no texture after a successful creation call.
    #[error("D3D11 texture creation returned no texture")]
    TextureCreationFailed,

    /// Direct3D returned no device or immediate context.
    #[error("D3D11 device creation returned no device or context")]
    DeviceCreationFailed,

    /// The GPU image converter failed.
    #[error(transparent)]
    Converter(#[from] convert::VideoError),

    /// A source and target texture use different D3D11 devices.
    #[error("D3D11 textures belong to different devices")]
    DeviceMismatch,

    /// A software frame cannot be produced for the requested texture.
    #[error("texture cannot be converted to an I420 software frame")]
    InvalidSoftwareFrame,

    /// Texture-slot dimensions, format, or count are invalid.
    #[error("invalid texture-slot configuration")]
    InvalidTextureSlotConfiguration,
}

/// The single D3D11 device shared by capture, conversion, and encoding.
///
/// The immediate context is protected for use from multiple threads. GPU
/// conversion remains serialized by the internal converter mutex.
pub struct Graphics {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    converter: Mutex<Converter>,
}

impl Graphics {
    /// Creates the default hardware D3D11 device with capture and video support.
    ///
    /// ```no_run
    /// use nictus_hal::Graphics;
    ///
    /// let graphics = Graphics::new()?;
    /// let _device = graphics.device();
    /// # Ok::<(), nictus_hal::GraphicsError>(())
    /// ```
    pub fn new() -> Result<Self, GraphicsError> {
        let (device, context) = unsafe {
            let (mut device, mut context, mut feature_level) =
                (None, None, D3D_FEATURE_LEVEL::default());

            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                Some(&mut feature_level),
                Some(&mut context),
            )?;

            (
                device.ok_or(GraphicsError::DeviceCreationFailed)?,
                context.ok_or(GraphicsError::DeviceCreationFailed)?,
            )
        };

        unsafe {
            let _ = device
                .cast::<ID3D11Multithread>()?
                .SetMultithreadProtected(true);
        }

        {
            let dxgi_device = device.cast::<IDXGIDevice>()?;
            let adapter = unsafe { dxgi_device.GetAdapter()? };
            let description = unsafe { adapter.GetDesc()? };
            let name_len = description
                .Description
                .iter()
                .position(|character| *character == 0)
                .unwrap_or(description.Description.len());

            tracing::info!(
                target: "graphics",
                adapter = %String::from_utf16_lossy(&description.Description[..name_len]),
                vendor_id = format_args!("0x{:04x}", description.VendorId),
                device_id = format_args!("0x{:04x}", description.DeviceId),
                luid = ?description.AdapterLuid,
                "created shared D3D11 graphics"
            );
        }

        Ok(Self {
            converter: Converter::new(&device)?.into(),
            device,
            context,
        })
    }

    /// Returns the shared D3D11 device.
    pub fn device(&self) -> &ID3D11Device {
        &self.device
    }

    /// Returns the shared immediate D3D11 context.
    pub fn context(&self) -> &ID3D11DeviceContext {
        &self.context
    }

    /// Returns a retained native device handle for transfer to FFmpeg.
    ///
    /// The caller owns one strong reference and must release it exactly once.
    /// FFmpeg's D3D11 hardware-device context releases the device when freed.
    pub fn retain_device_handle(&self) -> *mut c_void {
        let device = ManuallyDrop::new(self.device.clone());
        device.as_raw().cast()
    }

    /// Returns a retained native immediate-context handle for transfer to
    /// FFmpeg.
    ///
    /// The caller owns one strong reference and must release it exactly once.
    /// FFmpeg's D3D11 hardware-device context releases the context when freed.
    pub fn retain_context_handle(&self) -> *mut c_void {
        let context = ManuallyDrop::new(self.context.clone());
        context.as_raw().cast()
    }
}

impl Drop for Graphics {
    fn drop(&mut self) {
        tracing::info!(
            target: "graphics",
            "dropping shared D3D11 graphics, immediate context, and conversion resources"
        );

        // The COM device/context and converter are released by their own
        // fields immediately after this Drop implementation returns.
    }
}

/// Pixel format accepted or produced by [`Texture`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureFormat {
    /// 8-bit RGBA.
    RGBA,
    /// 8-bit BGRA.
    BGRA,
    /// 8-bit semi-planar NV12.
    NV12,
}

impl From<TextureFormat> for DXGI_FORMAT {
    fn from(format: TextureFormat) -> Self {
        match format {
            TextureFormat::BGRA => DXGI_FORMAT_B8G8R8A8_UNORM,
            TextureFormat::RGBA => DXGI_FORMAT_R8G8B8A8_UNORM,
            TextureFormat::NV12 => DXGI_FORMAT_NV12,
        }
    }
}

/// One CPU-readable, row-pitch-aligned NV12 frame buffer produced from a
/// [`Texture`].
#[derive(Clone)]
pub struct FrameBuffer {
    /// Mapped NV12 bytes, including D3D11 row padding.
    pub data: Arc<[u8]>,
    /// Byte pitch of each luma and interleaved-chroma row.
    pub row_pitch: u32,
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
}

/// A lease on one texture owned by a [`TextureSlots`] pool.
pub struct Texture {
    slot: Arc<texture_slots::Slot>,
}

impl Texture {
    /// Returns the shared graphics device that owns this texture.
    pub fn graphics(&self) -> &Arc<Graphics> {
        &self.slot.graphics
    }

    /// Returns the underlying D3D11 texture.
    pub fn as_raw(&self) -> &ID3D11Texture2D {
        &self.slot.texture
    }

    /// Returns the native D3D11 texture pointer.
    pub fn raw_handle(&self) -> *mut std::ffi::c_void {
        self.slot.texture.as_raw().cast()
    }

    /// Converts this texture directly into a D3D11 texture borrowed through a
    /// raw COM pointer.
    ///
    /// # Safety
    ///
    /// `target` must point to a writable `ID3D11Texture2D` on this texture's
    /// device. Ownership remains with the caller.
    pub unsafe fn convert_to_raw(&self, target: *mut c_void) -> Result<(), GraphicsError> {
        if target.is_null() {
            return Err(GraphicsError::TextureCreationFailed);
        }

        let target = ManuallyDrop::new(unsafe { ID3D11Texture2D::from_raw(target) });
        if unsafe { target.GetDevice()? }.as_raw() != self.slot.graphics.device().as_raw() {
            return Err(GraphicsError::DeviceMismatch);
        }

        self.slot
            .graphics
            .converter
            .lock()
            .convert(&self.slot.texture, &target)?;

        unsafe {
            self.slot.graphics.context.Flush();
        }

        Ok(())
    }

    /// Converts this texture into a CPU-readable NV12 frame buffer.
    ///
    /// RGB input is scaled and converted to NV12 on the GPU. The mapped bytes
    /// are copied once while preserving D3D11 row and depth pitch. NV12 input
    /// can only be mapped at its existing dimensions.
    pub fn to_buffer(&self, width: u32, height: u32) -> Result<FrameBuffer, GraphicsError> {
        if width == 0 || height == 0 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
            return Err(GraphicsError::InvalidSoftwareFrame);
        }

        let graphics = &self.slot.graphics;
        let source = match self.texture_format() {
            TextureFormat::BGRA | TextureFormat::RGBA => {
                let target = {
                    let mut texture = None;
                    unsafe {
                        graphics.device.CreateTexture2D(
                            &D3D11_TEXTURE2D_DESC {
                                Width: width,
                                Height: height,
                                MipLevels: 1,
                                ArraySize: 1,
                                Format: DXGI_FORMAT_NV12,
                                SampleDesc: DXGI_SAMPLE_DESC {
                                    Count: 1,
                                    Quality: 0,
                                },
                                Usage: D3D11_USAGE_DEFAULT,
                                BindFlags: (D3D11_BIND_RENDER_TARGET.0
                                    | D3D11_BIND_SHADER_RESOURCE.0)
                                    as u32,
                                CPUAccessFlags: 0,
                                MiscFlags: 0,
                            },
                            None,
                            Some(&mut texture),
                        )?;
                    }

                    texture.ok_or(GraphicsError::TextureCreationFailed)?
                };

                graphics
                    .converter
                    .lock()
                    .convert(&self.slot.texture, &target)?;

                unsafe {
                    graphics.context.Flush();
                }

                target
            }
            TextureFormat::NV12
                if self.slot.description.Width == width
                    && self.slot.description.Height == height =>
            {
                self.slot.texture.clone()
            }
            TextureFormat::NV12 => return Err(GraphicsError::InvalidSoftwareFrame),
        };

        let staging = {
            let mut texture = None;
            unsafe {
                graphics.device.CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: width,
                        Height: height,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_NV12,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_STAGING,
                        BindFlags: 0,
                        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                        MiscFlags: 0,
                    },
                    None,
                    Some(&mut texture),
                )?;
            }

            texture.ok_or(GraphicsError::TextureCreationFailed)?
        };

        unsafe {
            graphics.context.CopyResource(&staging, &source);
        }

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            graphics
                .context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        }

        let row_pitch = mapped.RowPitch as usize;
        let width_usize = width as usize;
        let height_usize = height as usize;
        if row_pitch < width_usize || mapped.pData.is_null() {
            unsafe {
                graphics.context.Unmap(&staging, 0);
            }

            return Err(GraphicsError::InvalidSoftwareFrame);
        }

        let required = row_pitch
            .checked_mul(height_usize)
            .and_then(|size| size.checked_add(row_pitch.checked_mul(height_usize / 2)?))
            .ok_or(GraphicsError::InvalidSoftwareFrame)?;

        let mapped_len = (mapped.DepthPitch as usize).max(required);
        let data = unsafe {
            let data = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), mapped_len).to_vec();

            graphics.context.Unmap(&staging, 0);

            data
        };

        Ok(FrameBuffer {
            data: Arc::from(data.into_boxed_slice()),
            row_pitch: row_pitch as u32,
            width,
            height,
        })
    }

    /// Returns the texture width in pixels.
    pub fn width(&self) -> u32 {
        self.slot.description.Width
    }

    /// Returns the texture height in pixels.
    pub fn height(&self) -> u32 {
        self.slot.description.Height
    }

    /// Returns the texture DXGI format.
    pub fn format(&self) -> DXGI_FORMAT {
        self.slot.description.Format
    }

    /// Returns the recognized Nictus texture format.
    pub fn texture_format(&self) -> TextureFormat {
        match self.slot.description.Format {
            DXGI_FORMAT_NV12 => TextureFormat::NV12,
            DXGI_FORMAT_R8G8B8A8_UNORM => TextureFormat::RGBA,
            DXGI_FORMAT_B8G8R8A8_UNORM => TextureFormat::BGRA,
            _ => unimplemented!("unsupported texture format"),
        }
    }
}

impl Drop for Texture {
    fn drop(&mut self) {
        self.slot
            .occupied
            .store(false, std::sync::atomic::Ordering::Release);
    }
}
