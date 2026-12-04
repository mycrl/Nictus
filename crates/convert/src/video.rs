//! Video format conversion.
//!
//! [`Converter`] performs D3D11 scaling and format conversion through
//! libplacebo. [`SoftwareConverter`] turns row-padded NV12 into FFmpeg I420
//! frames in system memory.

#![cfg(windows)]

use std::{
    ffi::{CStr, c_int},
    ptr::{NonNull, null_mut},
};

use ffmpeg_sys_next::{
    AVFrame,
    AVPixelFormat::{AV_PIX_FMT_NV12, AV_PIX_FMT_YUV420P},
    SwsContext, av_frame_get_buffer, sws_freeContext, sws_getContext, sws_scale,
};

// pub use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::{
    Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D},
    core::Interface,
};

const SWS_BILINEAR: i32 = 2;

/// Errors returned by the libplacebo D3D11 wrapper.
#[derive(Debug, thiserror::Error)]
pub enum HardwareConverterError {
    /// Converter or renderer creation failed.
    #[error("libplacebo converter creation failed: {0}")]
    Create(&'static str),

    /// Texture validation, wrapping, or rendering failed.
    #[error("libplacebo conversion failed: {0}")]
    Convert(&'static str),
}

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
/// use nictus_convert::Converter;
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
pub struct HardwareConverter {
    raw: NonNull<crate::sys::plx_converter>,
}

// The converter can move to another thread as long as it is not used
// concurrently. It remains intentionally not `Sync`.
unsafe impl Send for HardwareConverter {}

impl HardwareConverter {
    /// Creates a reusable converter around an existing D3D11 device.
    ///
    /// libplacebo takes its own reference to the device.
    pub fn new(device: &ID3D11Device) -> Result<Self, HardwareConverterError> {
        let mut raw = std::ptr::null_mut();
        let status = unsafe {
            crate::sys::plx_converter_create(device.as_raw(), std::ptr::from_mut(&mut raw))
        };

        if status != 0 {
            return Err(HardwareConverterError::Create(Self::status_message(status)));
        }

        NonNull::new(raw)
            .map(|raw| Self { raw })
            .ok_or(HardwareConverterError::Create(
                "converter returned a null handle",
            ))
    }

    /// Scales and converts `source` into `target`.
    ///
    /// Target dimensions and format are taken from `target`'s D3D11 descriptor,
    /// so a single call performs both scaling and format conversion.
    pub fn convert(
        &mut self,
        source: &ID3D11Texture2D,
        target: &ID3D11Texture2D,
    ) -> Result<(), HardwareConverterError> {
        let status =
            unsafe { crate::sys::plx_convert(self.raw.as_ptr(), source.as_raw(), target.as_raw()) };
        if status == 0 {
            Ok(())
        } else {
            Err(HardwareConverterError::Convert(Self::status_message(
                status,
            )))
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

impl Drop for HardwareConverter {
    fn drop(&mut self) {
        unsafe {
            crate::sys::plx_converter_destroy(self.raw.as_ptr());
        }
    }
}

/// Failure while creating or using a [`SoftwareConverter`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SoftwareConverterError {
    /// The dimensions are not valid 4:2:0 geometry, or FFmpeg could not create
    /// the pixel converter.
    #[error("failed to create the software pixel converter")]
    Create,

    /// FFmpeg could not allocate the destination frame.
    #[error("failed to allocate the destination frame")]
    Frame,

    /// The source pitch or length is invalid, or FFmpeg rejected the
    /// conversion.
    #[error("failed to convert NV12 to I420")]
    Convert,
}

/// Reusable CPU-side NV12 to I420 converter for one fixed frame size.
///
/// This is the software-encoder path for frames that originate as D3D11 NV12
/// textures. Construct one converter per stream and reuse it for every frame
/// with the same dimensions; the wrapped FFmpeg `SwsContext` is retained until
/// the converter is dropped.
///
/// The input is tightly arranged as one NV12 image:
///
/// - the Y plane has `height` rows;
/// - the interleaved U/V plane immediately follows the Y plane and has
///   `height / 2` rows;
/// - each row occupies `row_pitch` bytes, so the required source length is
///   `row_pitch * (height + height / 2)`;
/// - `row_pitch` may exceed the visible width and is preserved while sampling.
///
/// The destination [`AVFrame`] is allocated with I420 planes and 32-byte
/// alignment by [`Self::convert`]. The converter does not retain either the
/// source buffer or the destination frame.
///
/// The converter is intentionally not `Sync`. Call [`Self::convert`] from only
/// one thread at a time.
pub struct SoftwareConverter {
    context: *mut SwsContext,
    width: i32,
    height: i32,
}

impl SoftwareConverter {
    /// Creates a converter for frames with `width` and `height`.
    ///
    /// Both dimensions must be non-zero, even, and representable as `i32`,
    /// because NV12 is a 4:2:0 format.
    ///
    /// ```no_run
    /// use nictus_convert::SoftwareConverter;
    ///
    /// let converter = SoftwareConverter::new(1920, 1080)?;
    /// # Ok::<(), nictus_convert::SoftwareConverterError>(())
    /// ```
    pub fn new(width: u32, height: u32) -> Result<Self, SoftwareConverterError> {
        if width == 0
            || height == 0
            || width > i32::MAX as u32
            || height > i32::MAX as u32
            || !width.is_multiple_of(2)
            || !height.is_multiple_of(2)
        {
            return Err(SoftwareConverterError::Create);
        }

        let width = width as i32;
        let height = height as i32;
        let context = unsafe {
            sws_getContext(
                width,
                height,
                AV_PIX_FMT_NV12,
                width,
                height,
                AV_PIX_FMT_YUV420P,
                SWS_BILINEAR,
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };

        if context.is_null() {
            return Err(SoftwareConverterError::Create);
        }

        Ok(Self {
            context,
            width,
            height,
        })
    }

    /// Converts one NV12 image into `frame` as I420.
    ///
    /// `data` must contain at least
    /// `row_pitch * (height + height / 2)` bytes, and `row_pitch` must be at
    /// least the configured width. FFmpeg allocates new destination planes in
    /// `frame`; the caller owns that allocation through [`AVFrame`] and must
    /// release the frame with its normal ownership rule.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use nictus_convert::SoftwareConverter;
    /// use ffmpeg_sys_next::AVFrame;
    ///
    /// fn convert_frame(
    ///     converter: &mut SoftwareConverter,
    ///     frame: &mut AVFrame,
    ///     nv12: &[u8],
    /// ) -> Result<(), nictus_convert::SoftwareConverterError> {
    ///     converter.convert(frame, nv12, 1920)
    /// }
    /// ```
    pub fn convert(
        &mut self,
        frame: &mut AVFrame,
        data: &[u8],
        row_pitch: u32,
    ) -> Result<(), SoftwareConverterError> {
        let row_pitch = i32::try_from(row_pitch).map_err(|_| SoftwareConverterError::Convert)?;
        let luma_size = (row_pitch as usize)
            .checked_mul(self.height as usize)
            .ok_or(SoftwareConverterError::Convert)?;

        let required = luma_size
            .checked_add(luma_size / 2)
            .ok_or(SoftwareConverterError::Convert)?;

        if row_pitch < self.width || data.len() < required {
            return Err(SoftwareConverterError::Convert);
        }

        let source_data = [
            data.as_ptr(),
            unsafe { data.as_ptr().add(luma_size) },
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
        ];

        let source_strides = [row_pitch, row_pitch, 0, 0, 0, 0, 0, 0];

        self.convert_planes(frame, &source_data, &source_strides)
    }

    /// Converts an FFmpeg NV12 frame into `frame` as I420.
    ///
    /// The source frame may use separate Y and interleaved-U/V pointers, as
    /// returned by software and hardware-frame transfers in FFmpeg. Its
    /// dimensions must match this converter.
    pub fn convert_frame(
        &mut self,
        frame: &mut AVFrame,
        source: &AVFrame,
    ) -> Result<(), SoftwareConverterError> {
        if source.format != AV_PIX_FMT_NV12 as i32
            || source.width != self.width
            || source.height != self.height
            || source.data[0].is_null()
            || source.data[1].is_null()
            || source.linesize[0] < self.width
            || source.linesize[1] < self.width
        {
            return Err(SoftwareConverterError::Convert);
        }

        let source_data = [
            source.data[0].cast_const(),
            source.data[1].cast_const(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
        ];

        self.convert_planes(frame, &source_data, &source.linesize)
    }

    fn convert_planes(
        &mut self,
        frame: &mut AVFrame,
        source_data: &[*const u8; 8],
        source_strides: &[i32; 8],
    ) -> Result<(), SoftwareConverterError> {
        frame.format = AV_PIX_FMT_YUV420P as i32;
        frame.width = self.width;
        frame.height = self.height;
        if unsafe { av_frame_get_buffer(frame, 32) } < 0 {
            return Err(SoftwareConverterError::Frame);
        }

        if unsafe {
            sws_scale(
                self.context,
                source_data.as_ptr(),
                source_strides.as_ptr(),
                0,
                self.height,
                frame.data.as_mut_ptr(),
                frame.linesize.as_mut_ptr(),
            )
        } != self.height
        {
            return Err(SoftwareConverterError::Convert);
        }

        Ok(())
    }
}

impl Drop for SoftwareConverter {
    fn drop(&mut self) {
        unsafe {
            sws_freeContext(self.context);
        }
    }
}
