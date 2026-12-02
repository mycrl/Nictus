//! Audio and video conversion for the Nictus media pipeline.
//!
//! GPU video conversion uses libplacebo and D3D11. Software conversion turns
//! row-padded NV12 into FFmpeg I420 frames. Audio conversion uses FFmpeg
//! `libswresample` and emits fixed-size S16 chunks.

#![cfg(windows)]

mod sys {
    #![allow(
        dead_code,
        non_camel_case_types,
        non_snake_case,
        non_upper_case_globals,
        unsafe_op_in_unsafe_fn
    )]

    include!(concat!(env!("OUT_DIR"), "/bindings.rs"));
}

pub mod audio;
pub mod video;

pub use crate::{
    audio::{AudioConverter, AudioError, AudioFrame, ProcessResult},
    video::{
        Converter, Error as VideoError, ID3D11Device, ID3D11Texture2D, Result as VideoResult,
        SoftwareConverter, SoftwareConverterError,
    },
};
