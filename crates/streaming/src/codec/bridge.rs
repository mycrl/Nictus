use std::{
    ffi::c_char,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr, slice, str,
};

use anyhow::{Result, anyhow};
use codec::{
    RuntimeCodecProbe, VideoCodecType, VideoEncoderError, VideoFrame, VideoFramePayload,
    VideoFrameType,
};
use parking_lot::Mutex;

use crate::{
    cxx::{
        ICodecCodecSupport, ICodecEncodedImage, ICodecEncoderInfo, ICodecRateControlParameters,
        ICodecSdpVideoFormat, ICodecStatus, ICodecStatusInternal, ICodecStatusInvalidArgument,
        ICodecStatusOk, ICodecStatusPending, ICodecStatusResourceExhausted,
        ICodecStatusUnsupported, ICodecVideoCodecSettings, ICodecVideoDecoder,
        ICodecVideoDecoderFactory, ICodecVideoDecoderFactoryMethods, ICodecVideoDecoderMethods,
        ICodecVideoDecoderOptions, ICodecVideoDecoderSettings, ICodecVideoEncoder,
        ICodecVideoEncoderFactory, ICodecVideoEncoderFactoryMethods, ICodecVideoEncoderMethods,
        ICodecVideoEncoderOptions, ICodecVideoFormatList, ICodecVideoFrameType,
        ICodecVideoFrameTypeKey, IVideoFrame, RTCVideoFrameBufferType,
    },
    media::video_frame_from_raw,
};

use super::{
    IBridgeError, IEncodedImage, IRateControlParameters, ISdpVideoFormat, IVideoCodecSettings,
    IVideoDecoder, IVideoDecoderFactory, IVideoDecoderOptions, IVideoDecoderSettings,
    IVideoEncoder, IVideoEncoderFactory, IVideoEncoderOptions, VideoCodecId,
    decoder::IUnsupportedVideoDecoderFactory, encoder::INictusVideoEncoderFactory,
};

pub(super) struct IBridgeStatus;

impl IBridgeStatus {
    pub(super) fn guard(callback: impl FnOnce() -> ICodecStatus) -> ICodecStatus {
        catch_unwind(AssertUnwindSafe(callback)).unwrap_or(ICodecStatusInternal as ICodecStatus)
    }

    pub(super) fn from_error(error: &anyhow::Error) -> ICodecStatus {
        if let Some(error) = error.downcast_ref::<IBridgeError>() {
            return match error {
                IBridgeError::InvalidArgument(_) => ICodecStatusInvalidArgument as ICodecStatus,
                IBridgeError::Unsupported(_) => ICodecStatusUnsupported as ICodecStatus,
            };
        }

        if let Some(error) = error.downcast_ref::<VideoEncoderError>() {
            return match error {
                VideoEncoderError::CodecNotFound
                | VideoEncoderError::InvalidCodec
                | VideoEncoderError::UnsupportedFrame
                | VideoEncoderError::FrameKindMismatch
                | VideoEncoderError::UnsupportedTextureFormat
                | VideoEncoderError::OpenSharedTexture
                | VideoEncoderError::HardwareUnavailable => ICodecStatusUnsupported as ICodecStatus,
                VideoEncoderError::InvalidDimensions
                | VideoEncoderError::InvalidFrameRate
                | VideoEncoderError::InvalidBitrate
                | VideoEncoderError::InvalidSoftwareFrame
                | VideoEncoderError::TextureSizeMismatch
                | VideoEncoderError::UnexpectedHardwareDevice => {
                    ICodecStatusInvalidArgument as ICodecStatus
                }
                VideoEncoderError::CreateHardwareDevice
                | VideoEncoderError::InitHardwareDevice
                | VideoEncoderError::CreateHardwareFrames
                | VideoEncoderError::InitHardwareFrames
                | VideoEncoderError::CreateQsvDevice
                | VideoEncoderError::CreateQsvFrames
                | VideoEncoderError::CreateContext
                | VideoEncoderError::CreatePacket
                | VideoEncoderError::CreateFrame
                | VideoEncoderError::ReferenceHardwareFrames
                | VideoEncoderError::CreateFrameBuffer
                | VideoEncoderError::AcquireSharedTexture => {
                    ICodecStatusResourceExhausted as ICodecStatus
                }
                _ => ICodecStatusInternal as ICodecStatus,
            };
        }

        ICodecStatusInternal as ICodecStatus
    }
}

impl IVideoFrame {
    pub(super) fn from_codec_frame(frame: VideoFrame) -> Result<Self> {
        let VideoFramePayload::Software {
            data,
            strides: [stride_y, stride_u, stride_v],
        } = frame.payload
        else {
            return Err(anyhow!(IBridgeError::Unsupported(
                "decoded native frames are not implemented"
            )));
        };

        let data_len = data.len();
        let height = frame.height as usize;
        let chroma_height = height.div_ceil(2);

        let offset_u = (stride_y as usize)
            .checked_mul(height)
            .filter(|offset| *offset <= data_len)
            .ok_or_else(|| anyhow!(IBridgeError::InvalidArgument("invalid chroma offset")))?;

        let offset_v = offset_u
            .checked_add(
                (stride_u as usize)
                    .checked_mul(chroma_height)
                    .ok_or_else(|| anyhow!(IBridgeError::InvalidArgument("invalid chroma size")))?,
            )
            .filter(|offset| *offset <= data_len)
            .ok_or_else(|| anyhow!(IBridgeError::InvalidArgument("invalid chroma offset")))?;

        let _data_end = offset_v
            .checked_add(
                (stride_v as usize)
                    .checked_mul(chroma_height)
                    .ok_or_else(|| anyhow!(IBridgeError::InvalidArgument("invalid chroma size")))?,
            )
            .filter(|end| *end <= data_len)
            .ok_or_else(|| anyhow!(IBridgeError::InvalidArgument("invalid I420 frame size")))?;

        let data: Box<[u8]> = data.as_ref().into();
        let data = Box::into_raw(data).cast::<u8>();

        let mut output = unsafe { std::mem::zeroed::<Self>() };

        output.buffer_type = RTCVideoFrameBufferType::RTCVideoFrameBufferTypeI420;
        output.width = frame.width;
        output.height = frame.height;
        output.timestamp = frame.timestamp_us.min(i64::MAX as u64) as i64;
        output.rtp_timestamp = frame.rtp_timestamp;
        output.plane_count = 3;
        output.planes[0] = data;
        output.planes[1] = unsafe { data.add(offset_u) };
        output.planes[2] = unsafe { data.add(offset_v) };
        output.strides[0] = stride_y;
        output.strides[1] = stride_u;
        output.strides[2] = stride_v;

        Ok(output)
    }

    pub(super) unsafe fn release_decoded(frame: *mut Self) {
        let Some(frame) = (unsafe { frame.as_mut() }) else {
            return;
        };
        if frame.buffer_type == RTCVideoFrameBufferType::RTCVideoFrameBufferTypeI420
            && !frame.planes[0].is_null()
        {
            let height = frame.height as usize;
            let chroma_height = height.div_ceil(2);
            let total = (frame.strides[0] as usize)
                .saturating_mul(height)
                .saturating_add((frame.strides[1] as usize).saturating_mul(chroma_height))
                .saturating_add((frame.strides[2] as usize).saturating_mul(chroma_height));

            if total != 0 {
                let data = ptr::slice_from_raw_parts_mut(frame.planes[0].cast_mut(), total);
                unsafe {
                    drop(Box::from_raw(data));
                }
            }
        }

        unsafe {
            *frame = std::mem::zeroed();
        }
    }
}

static ENCODER_FACTORY_METHODS: ICodecVideoEncoderFactoryMethods =
    ICodecVideoEncoderFactoryMethods {
        get_supported_formats: Some(encoder_factory_get_supported_formats),
        query_codec_support: Some(encoder_factory_query_codec_support),
        create: Some(encoder_factory_create),
        destroy: Some(encoder_factory_destroy),
    };

static ENCODER_METHODS: ICodecVideoEncoderMethods = ICodecVideoEncoderMethods {
    get_encoder_info: Some(encoder_get_info),
    init: Some(encoder_init),
    encode: Some(encoder_encode),
    next_encoded_image: Some(encoder_next_image),
    free_encoded_image: Some(encoded_image_free),
    set_rates: Some(encoder_set_rates),
    release: Some(encoder_release),
    destroy: Some(encoder_destroy),
};

#[repr(C)]
pub(crate) struct IEncoderFactoryHandle {
    interface: ICodecVideoEncoderFactory,
    factory: Box<dyn IVideoEncoderFactory>,
}

#[repr(C)]
struct IEncoderHandle {
    interface: ICodecVideoEncoder,
    encoder: Mutex<Box<dyn IVideoEncoder>>,
}

unsafe extern "C" fn encoder_factory_get_supported_formats(
    interface: *mut ICodecVideoEncoderFactory,
    output: *mut ICodecVideoFormatList,
) -> ICodecStatus {
    unsafe { IEncoderFactoryHandle::get_supported_formats(interface, output) }
}

unsafe extern "C" fn encoder_factory_query_codec_support(
    interface: *mut ICodecVideoEncoderFactory,
    format: *const ICodecSdpVideoFormat,
    scalability_mode: *const c_char,
    scalability_mode_len: usize,
    output: *mut ICodecCodecSupport,
) -> ICodecStatus {
    unsafe {
        IEncoderFactoryHandle::query_codec_support(
            interface,
            format,
            scalability_mode,
            scalability_mode_len,
            output,
        )
    }
}

unsafe extern "C" fn encoder_factory_create(
    interface: *mut ICodecVideoEncoderFactory,
    format: *const ICodecSdpVideoFormat,
    output: *mut *mut ICodecVideoEncoder,
) -> ICodecStatus {
    unsafe { IEncoderFactoryHandle::create_encoder(interface, format, output) }
}

unsafe extern "C" fn encoder_factory_destroy(interface: *mut ICodecVideoEncoderFactory) {
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        IEncoderFactoryHandle::destroy(interface);
    }));
}

unsafe extern "C" fn encoder_get_info(
    interface: *mut ICodecVideoEncoder,
    output: *mut ICodecEncoderInfo,
) -> ICodecStatus {
    unsafe { IEncoderHandle::get_info(interface, output) }
}

unsafe extern "C" fn encoder_init(
    interface: *mut ICodecVideoEncoder,
    settings: *const ICodecVideoCodecSettings,
    options: *const ICodecVideoEncoderOptions,
) -> ICodecStatus {
    unsafe { IEncoderHandle::init(interface, settings, options) }
}

unsafe extern "C" fn encoder_encode(
    interface: *mut ICodecVideoEncoder,
    frame: *const IVideoFrame,
    frame_types: *const ICodecVideoFrameType,
    frame_type_count: usize,
) -> ICodecStatus {
    unsafe { IEncoderHandle::encode(interface, frame, frame_types, frame_type_count) }
}

unsafe extern "C" fn encoder_next_image(
    interface: *mut ICodecVideoEncoder,
    output: *mut ICodecEncodedImage,
) -> ICodecStatus {
    unsafe { IEncoderHandle::next_image(interface, output) }
}

unsafe extern "C" fn encoded_image_free(image: *mut ICodecEncodedImage) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        unsafe { ICodecEncodedImage::release_encoded(image) };
    }));
}

unsafe extern "C" fn encoder_set_rates(
    interface: *mut ICodecVideoEncoder,
    parameters: *const ICodecRateControlParameters,
) -> ICodecStatus {
    unsafe { IEncoderHandle::set_rates(interface, parameters) }
}

unsafe extern "C" fn encoder_release(interface: *mut ICodecVideoEncoder) {
    unsafe { IEncoderHandle::release(interface) };
}

unsafe extern "C" fn encoder_destroy(interface: *mut ICodecVideoEncoder) {
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        IEncoderHandle::destroy(interface);
    }));
}

impl IEncoderFactoryHandle {
    pub(crate) fn create(
        codec_id: VideoCodecId,
        implementation: Option<codec::VideoCodec>,
    ) -> Option<*mut ICodecVideoEncoderFactory> {
        let codec = match implementation {
            Some(codec) if codec.ty() == VideoCodecType::Encoder(codec_id) => {
                let available = RuntimeCodecProbe::probe(VideoCodecType::Encoder(codec_id));
                available.contains(&codec).then_some(codec)?
            }
            Some(_) => return None,
            None => RuntimeCodecProbe::probe(VideoCodecType::Encoder(codec_id))
                .into_iter()
                .next()?,
        };

        let mut handle = Box::new(Self {
            interface: ICodecVideoEncoderFactory {
                abi_version: crate::ABI_VERSION,
                reserved: 0,
                methods: &ENCODER_FACTORY_METHODS,
                context: ptr::null_mut(),
            },
            factory: Box::new(INictusVideoEncoderFactory::new(codec, codec_id)),
        });

        let interface = ptr::from_mut(&mut handle.interface).cast();
        handle.interface.context = interface;

        Some(Box::into_raw(handle).cast())
    }

    unsafe fn from_interface<'a>(interface: *mut ICodecVideoEncoderFactory) -> Option<&'a Self> {
        let context = unsafe { interface.as_ref() }?.context;
        (!context.is_null()).then(|| unsafe { &*context.cast() })
    }

    unsafe fn destroy(interface: *mut ICodecVideoEncoderFactory) {
        let Some(handle) = (unsafe { Self::from_interface(interface) }) else {
            return;
        };

        unsafe {
            drop(Box::from_raw(ptr::from_ref(handle).cast_mut()));
        }
    }

    unsafe fn get_supported_formats(
        interface: *mut ICodecVideoEncoderFactory,
        output: *mut ICodecVideoFormatList,
    ) -> ICodecStatus {
        IBridgeStatus::guard(|| {
            let Some(handle) = (unsafe { Self::from_interface(interface) }) else {
                return ICodecStatusInvalidArgument as ICodecStatus;
            };

            unsafe { ISdpVideoFormat::write_list(&handle.factory.get_supported_formats(), output) }
        })
    }

    unsafe fn query_codec_support(
        interface: *mut ICodecVideoEncoderFactory,
        format: *const ICodecSdpVideoFormat,
        scalability_mode: *const c_char,
        scalability_mode_len: usize,
        output: *mut ICodecCodecSupport,
    ) -> ICodecStatus {
        IBridgeStatus::guard(|| {
            let Some(handle) = (unsafe { Self::from_interface(interface) }) else {
                return ICodecStatusInvalidArgument as ICodecStatus;
            };

            let format = match unsafe { ISdpVideoFormat::read(format) } {
                Ok(format) => format,
                Err(error) => return IBridgeStatus::from_error(&error),
            };

            let scalability_mode = if scalability_mode.is_null() {
                if scalability_mode_len != 0 {
                    return ICodecStatusInvalidArgument as ICodecStatus;
                }

                None
            } else {
                let bytes = unsafe {
                    slice::from_raw_parts(scalability_mode.cast::<u8>(), scalability_mode_len)
                };

                match str::from_utf8(bytes) {
                    Ok(mode) => Some(mode),
                    Err(_) => return ICodecStatusInvalidArgument as ICodecStatus,
                }
            };

            let Some(output) = (unsafe { output.as_mut() }) else {
                return ICodecStatusInvalidArgument as ICodecStatus;
            };

            let support = handle
                .factory
                .query_codec_support(&format, scalability_mode);

            *output = ICodecCodecSupport {
                is_supported: u8::from(support.is_supported),
                is_power_efficient: u8::from(support.is_power_efficient),
            };

            ICodecStatusOk as ICodecStatus
        })
    }

    unsafe fn create_encoder(
        interface: *mut ICodecVideoEncoderFactory,
        format: *const ICodecSdpVideoFormat,
        output: *mut *mut ICodecVideoEncoder,
    ) -> ICodecStatus {
        IBridgeStatus::guard(|| {
            let Some(handle) = (unsafe { Self::from_interface(interface) }) else {
                return ICodecStatusInvalidArgument as ICodecStatus;
            };

            let Some(output) = (unsafe { output.as_mut() }) else {
                return ICodecStatusInvalidArgument as ICodecStatus;
            };

            *output = ptr::null_mut();

            let format = match unsafe { ISdpVideoFormat::read(format) } {
                Ok(format) => format,
                Err(error) => return IBridgeStatus::from_error(&error),
            };

            let encoder = match handle.factory.create(&format) {
                Ok(encoder) => encoder,
                Err(error) => return IBridgeStatus::from_error(&error),
            };

            *output = IEncoderHandle::create(encoder);

            ICodecStatusOk as ICodecStatus
        })
    }
}

impl IEncoderHandle {
    fn create(encoder: Box<dyn IVideoEncoder>) -> *mut ICodecVideoEncoder {
        let mut handle = Box::new(Self {
            interface: ICodecVideoEncoder {
                abi_version: crate::ABI_VERSION,
                reserved: 0,
                methods: &ENCODER_METHODS,
                context: ptr::null_mut(),
            },
            encoder: Mutex::new(encoder),
        });

        let interface = ptr::from_mut(&mut handle.interface).cast();
        handle.interface.context = interface;

        Box::into_raw(handle).cast()
    }

    unsafe fn from_interface<'a>(interface: *mut ICodecVideoEncoder) -> Option<&'a Self> {
        let context = unsafe { interface.as_ref() }?.context;
        (!context.is_null()).then(|| unsafe { &*context.cast() })
    }

    unsafe fn destroy(interface: *mut ICodecVideoEncoder) {
        let Some(handle) = (unsafe { Self::from_interface(interface) }) else {
            return;
        };

        unsafe {
            drop(Box::from_raw(ptr::from_ref(handle).cast_mut()));
        }
    }

    unsafe fn get_info(
        interface: *mut ICodecVideoEncoder,
        output: *mut ICodecEncoderInfo,
    ) -> ICodecStatus {
        IBridgeStatus::guard(|| {
            let Some(handle) = (unsafe { Self::from_interface(interface) }) else {
                return ICodecStatusInvalidArgument as ICodecStatus;
            };

            let Some(output) = (unsafe { output.as_mut() }) else {
                return ICodecStatusInvalidArgument as ICodecStatus;
            };

            let info = handle.encoder.lock().get_encoder_info();
            unsafe {
                *output = std::mem::zeroed();
                info.write_abi(output);
            }

            ICodecStatusOk as ICodecStatus
        })
    }

    unsafe fn init(
        interface: *mut ICodecVideoEncoder,
        settings: *const ICodecVideoCodecSettings,
        options: *const ICodecVideoEncoderOptions,
    ) -> ICodecStatus {
        IBridgeStatus::guard(|| {
            let Some(handle) = (unsafe { Self::from_interface(interface) }) else {
                return ICodecStatusInvalidArgument as ICodecStatus;
            };

            let Some(settings) = (unsafe { settings.as_ref() }) else {
                return ICodecStatusInvalidArgument as ICodecStatus;
            };

            let Some(options) = (unsafe { options.as_ref() }) else {
                return ICodecStatusInvalidArgument as ICodecStatus;
            };

            let settings = match unsafe { IVideoCodecSettings::from_raw(settings) } {
                Ok(settings) => settings,
                Err(error) => return IBridgeStatus::from_error(&error),
            };

            let options = unsafe { IVideoEncoderOptions::from_raw(options) };
            match handle.encoder.lock().init(settings, options) {
                Ok(()) => ICodecStatusOk as ICodecStatus,
                Err(error) => IBridgeStatus::from_error(&error),
            }
        })
    }

    unsafe fn encode(
        interface: *mut ICodecVideoEncoder,
        frame: *const IVideoFrame,
        frame_types: *const ICodecVideoFrameType,
        frame_type_count: usize,
    ) -> ICodecStatus {
        IBridgeStatus::guard(|| {
            let Some(handle) = (unsafe { Self::from_interface(interface) }) else {
                return ICodecStatusInvalidArgument as ICodecStatus;
            };

            let Some(frame) = (unsafe { frame.as_ref() }) else {
                return ICodecStatusInvalidArgument as ICodecStatus;
            };

            let frame_types = if frame_type_count == 0 {
                &[][..]
            } else if frame_types.is_null() {
                return ICodecStatusInvalidArgument as ICodecStatus;
            } else {
                unsafe { slice::from_raw_parts(frame_types, frame_type_count) }
            };

            let ty = if frame_types.contains(&(ICodecVideoFrameTypeKey as ICodecVideoFrameType)) {
                VideoFrameType::Key
            } else {
                VideoFrameType::Delta
            };

            let frame = match video_frame_from_raw(frame, ty) {
                Ok(frame) => frame,
                Err(error) => {
                    tracing::warn!(
                        target: "codec",
                        ?error,
                        buffer_type = frame.buffer_type as i32,
                        width = frame.width,
                        height = frame.height,
                        "failed to convert WebRTC frame for Rust codec"
                    );
                    return ICodecStatusInvalidArgument as ICodecStatus;
                }
            };

            let requested_types = [frame.ty];
            match handle.encoder.lock().encode(frame, &requested_types) {
                Ok(()) => ICodecStatusOk as ICodecStatus,
                Err(error) => IBridgeStatus::from_error(&error),
            }
        })
    }

    unsafe fn next_image(
        interface: *mut ICodecVideoEncoder,
        output: *mut ICodecEncodedImage,
    ) -> ICodecStatus {
        IBridgeStatus::guard(|| {
            let Some(handle) = (unsafe { Self::from_interface(interface) }) else {
                return ICodecStatusInvalidArgument as ICodecStatus;
            };

            let Some(output) = (unsafe { output.as_mut() }) else {
                return ICodecStatusInvalidArgument as ICodecStatus;
            };

            unsafe {
                *output = std::mem::zeroed();
            }

            let image = match handle.encoder.lock().next_encoded_image() {
                Ok(Some(image)) => image,
                Ok(None) => return ICodecStatusPending as ICodecStatus,
                Err(error) => return IBridgeStatus::from_error(&error),
            };

            *output = image.into_raw();

            ICodecStatusOk as ICodecStatus
        })
    }

    unsafe fn set_rates(
        interface: *mut ICodecVideoEncoder,
        parameters: *const ICodecRateControlParameters,
    ) -> ICodecStatus {
        IBridgeStatus::guard(|| {
            let Some(handle) = (unsafe { Self::from_interface(interface) }) else {
                return ICodecStatusInvalidArgument as ICodecStatus;
            };

            let Some(parameters) = (unsafe { parameters.as_ref() }) else {
                return ICodecStatusInvalidArgument as ICodecStatus;
            };

            match handle
                .encoder
                .lock()
                .set_rates(unsafe { IRateControlParameters::from_raw(parameters) })
            {
                Ok(()) => ICodecStatusOk as ICodecStatus,
                Err(error) => IBridgeStatus::from_error(&error),
            }
        })
    }

    unsafe fn release(interface: *mut ICodecVideoEncoder) {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            if let Some(handle) = unsafe { Self::from_interface(interface) } {
                handle.encoder.lock().release();
            }
        }));
    }
}

// SAFETY: Each handle owns its Rust state, and mutable encoder access is
// serialized by the embedded mutex.
unsafe impl Send for IEncoderFactoryHandle {}
unsafe impl Sync for IEncoderFactoryHandle {}
unsafe impl Send for IEncoderHandle {}
unsafe impl Sync for IEncoderHandle {}

static DECODER_FACTORY_METHODS: ICodecVideoDecoderFactoryMethods =
    ICodecVideoDecoderFactoryMethods {
        get_supported_formats: Some(decoder_factory_get_supported_formats),
        create: Some(decoder_factory_create),
        destroy: Some(decoder_factory_destroy),
    };

static DECODER_METHODS: ICodecVideoDecoderMethods = ICodecVideoDecoderMethods {
    init: Some(decoder_init),
    decode: Some(decoder_decode),
    next_decoded_image: Some(decoder_next_image),
    free_video_frame: Some(decoded_frame_free),
    release: Some(decoder_release),
    destroy: Some(decoder_destroy),
};

#[repr(C)]
pub(crate) struct IDecoderFactoryHandle {
    interface: ICodecVideoDecoderFactory,
    factory: Box<dyn IVideoDecoderFactory>,
}

#[repr(C)]
struct IDecoderHandle {
    interface: ICodecVideoDecoder,
    decoder: Mutex<Box<dyn IVideoDecoder>>,
}

impl IDecoderFactoryHandle {
    pub(crate) fn create(codec_id: VideoCodecId) -> *mut ICodecVideoDecoderFactory {
        let mut handle = Box::new(Self {
            interface: ICodecVideoDecoderFactory {
                abi_version: crate::ABI_VERSION,
                reserved: 0,
                methods: &DECODER_FACTORY_METHODS,
                context: ptr::null_mut(),
            },
            factory: Box::new(IUnsupportedVideoDecoderFactory::new(codec_id)),
        });

        let interface = ptr::from_mut(&mut handle.interface).cast();
        handle.interface.context = interface;

        Box::into_raw(handle).cast()
    }

    unsafe fn from_interface<'a>(interface: *mut ICodecVideoDecoderFactory) -> Option<&'a Self> {
        let context = unsafe { interface.as_ref() }?.context;
        (!context.is_null()).then(|| unsafe { &*context.cast() })
    }

    unsafe fn destroy(interface: *mut ICodecVideoDecoderFactory) {
        let Some(handle) = (unsafe { Self::from_interface(interface) }) else {
            return;
        };

        unsafe {
            drop(Box::from_raw(ptr::from_ref(handle).cast_mut()));
        }
    }

    unsafe fn get_supported_formats(
        interface: *mut ICodecVideoDecoderFactory,
        output: *mut ICodecVideoFormatList,
    ) -> ICodecStatus {
        IBridgeStatus::guard(|| {
            let Some(handle) = (unsafe { Self::from_interface(interface) }) else {
                return ICodecStatusInvalidArgument as ICodecStatus;
            };

            unsafe { ISdpVideoFormat::write_list(&handle.factory.get_supported_formats(), output) }
        })
    }

    unsafe fn create_decoder(
        interface: *mut ICodecVideoDecoderFactory,
        format: *const ICodecSdpVideoFormat,
        output: *mut *mut ICodecVideoDecoder,
    ) -> ICodecStatus {
        IBridgeStatus::guard(|| {
            let Some(handle) = (unsafe { Self::from_interface(interface) }) else {
                return ICodecStatusInvalidArgument as ICodecStatus;
            };

            let Some(output) = (unsafe { output.as_mut() }) else {
                return ICodecStatusInvalidArgument as ICodecStatus;
            };

            *output = ptr::null_mut();

            let format = match unsafe { ISdpVideoFormat::read(format) } {
                Ok(format) => format,
                Err(error) => return IBridgeStatus::from_error(&error),
            };

            let decoder = match handle.factory.create(&format) {
                Ok(decoder) => decoder,
                Err(error) => return IBridgeStatus::from_error(&error),
            };

            *output = IDecoderHandle::create(decoder);

            ICodecStatusOk as ICodecStatus
        })
    }
}

impl IDecoderHandle {
    fn create(decoder: Box<dyn IVideoDecoder>) -> *mut ICodecVideoDecoder {
        let mut handle = Box::new(Self {
            interface: ICodecVideoDecoder {
                abi_version: crate::ABI_VERSION,
                reserved: 0,
                methods: &DECODER_METHODS,
                context: ptr::null_mut(),
            },
            decoder: Mutex::new(decoder),
        });

        let interface = ptr::from_mut(&mut handle.interface).cast();
        handle.interface.context = interface;

        Box::into_raw(handle).cast()
    }

    unsafe fn from_interface<'a>(interface: *mut ICodecVideoDecoder) -> Option<&'a Self> {
        let context = unsafe { interface.as_ref() }?.context;
        (!context.is_null()).then(|| unsafe { &*context.cast() })
    }

    unsafe fn destroy(interface: *mut ICodecVideoDecoder) {
        let Some(handle) = (unsafe { Self::from_interface(interface) }) else {
            return;
        };

        unsafe {
            drop(Box::from_raw(ptr::from_ref(handle).cast_mut()));
        }
    }

    unsafe fn init(
        interface: *mut ICodecVideoDecoder,
        settings: *const ICodecVideoDecoderSettings,
        options: *const ICodecVideoDecoderOptions,
    ) -> ICodecStatus {
        IBridgeStatus::guard(|| {
            let Some(handle) = (unsafe { Self::from_interface(interface) }) else {
                return ICodecStatusInvalidArgument as ICodecStatus;
            };

            let Some(settings) = (unsafe { settings.as_ref() }) else {
                return ICodecStatusInvalidArgument as ICodecStatus;
            };

            let Some(options) = (unsafe { options.as_ref() }) else {
                return ICodecStatusInvalidArgument as ICodecStatus;
            };

            let settings = match unsafe { IVideoDecoderSettings::from_raw(settings) } {
                Ok(settings) => settings,
                Err(error) => return IBridgeStatus::from_error(&error),
            };

            let options = unsafe { IVideoDecoderOptions::from_raw(options) };
            match handle.decoder.lock().init(settings, options) {
                Ok(()) => ICodecStatusOk as ICodecStatus,
                Err(error) => IBridgeStatus::from_error(&error),
            }
        })
    }

    unsafe fn decode(
        interface: *mut ICodecVideoDecoder,
        input: *const ICodecEncodedImage,
        missing_frames: u8,
        render_time_ms: i64,
    ) -> ICodecStatus {
        IBridgeStatus::guard(|| {
            let Some(handle) = (unsafe { Self::from_interface(interface) }) else {
                return ICodecStatusInvalidArgument as ICodecStatus;
            };

            let Some(input) = (unsafe { input.as_ref() }) else {
                return ICodecStatusInvalidArgument as ICodecStatus;
            };

            let image = match unsafe { IEncodedImage::from_raw(input) } {
                Ok(image) => image,
                Err(error) => return IBridgeStatus::from_error(&error),
            };

            match handle
                .decoder
                .lock()
                .decode(image, missing_frames != 0, render_time_ms)
            {
                Ok(()) => ICodecStatusOk as ICodecStatus,
                Err(error) => IBridgeStatus::from_error(&error),
            }
        })
    }

    unsafe fn next_image(
        interface: *mut ICodecVideoDecoder,
        output: *mut IVideoFrame,
    ) -> ICodecStatus {
        IBridgeStatus::guard(|| {
            let Some(handle) = (unsafe { Self::from_interface(interface) }) else {
                return ICodecStatusInvalidArgument as ICodecStatus;
            };

            let Some(output) = (unsafe { output.as_mut() }) else {
                return ICodecStatusInvalidArgument as ICodecStatus;
            };

            unsafe {
                *output = std::mem::zeroed();
            }

            match handle.decoder.lock().next_decoded_image() {
                Ok(Some(frame)) => match IVideoFrame::from_codec_frame(frame) {
                    Ok(frame) => {
                        *output = frame;
                        ICodecStatusOk as ICodecStatus
                    }
                    Err(error) => IBridgeStatus::from_error(&error),
                },
                Ok(None) => ICodecStatusPending as ICodecStatus,
                Err(error) => IBridgeStatus::from_error(&error),
            }
        })
    }

    unsafe fn release(interface: *mut ICodecVideoDecoder) {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            if let Some(handle) = unsafe { Self::from_interface(interface) } {
                handle.decoder.lock().release();
            }
        }));
    }
}

unsafe extern "C" fn decoder_factory_get_supported_formats(
    interface: *mut ICodecVideoDecoderFactory,
    output: *mut ICodecVideoFormatList,
) -> ICodecStatus {
    unsafe { IDecoderFactoryHandle::get_supported_formats(interface, output) }
}

unsafe extern "C" fn decoder_factory_create(
    interface: *mut ICodecVideoDecoderFactory,
    format: *const ICodecSdpVideoFormat,
    output: *mut *mut ICodecVideoDecoder,
) -> ICodecStatus {
    unsafe { IDecoderFactoryHandle::create_decoder(interface, format, output) }
}

unsafe extern "C" fn decoder_factory_destroy(interface: *mut ICodecVideoDecoderFactory) {
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        IDecoderFactoryHandle::destroy(interface);
    }));
}

unsafe extern "C" fn decoder_init(
    interface: *mut ICodecVideoDecoder,
    settings: *const ICodecVideoDecoderSettings,
    options: *const ICodecVideoDecoderOptions,
) -> ICodecStatus {
    unsafe { IDecoderHandle::init(interface, settings, options) }
}

unsafe extern "C" fn decoder_decode(
    interface: *mut ICodecVideoDecoder,
    input: *const ICodecEncodedImage,
    missing_frames: u8,
    render_time_ms: i64,
) -> ICodecStatus {
    unsafe { IDecoderHandle::decode(interface, input, missing_frames, render_time_ms) }
}

unsafe extern "C" fn decoder_next_image(
    interface: *mut ICodecVideoDecoder,
    output: *mut IVideoFrame,
) -> ICodecStatus {
    unsafe { IDecoderHandle::next_image(interface, output) }
}

unsafe extern "C" fn decoded_frame_free(frame: *mut IVideoFrame) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        unsafe { IVideoFrame::release_decoded(frame) };
    }));
}

unsafe extern "C" fn decoder_release(interface: *mut ICodecVideoDecoder) {
    unsafe { IDecoderHandle::release(interface) };
}

unsafe extern "C" fn decoder_destroy(interface: *mut ICodecVideoDecoder) {
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        IDecoderHandle::destroy(interface);
    }));
}

// SAFETY: Each handle owns its Rust state, and mutable decoder access is
// serialized by the embedded mutex.
unsafe impl Send for IDecoderFactoryHandle {}
unsafe impl Sync for IDecoderFactoryHandle {}
unsafe impl Send for IDecoderHandle {}
unsafe impl Sync for IDecoderHandle {}
