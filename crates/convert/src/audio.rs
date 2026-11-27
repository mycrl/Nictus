//! Audio resampling and S16 chunking through FFmpeg `libswresample`.

use std::{
    ffi::{c_int, c_void},
    ptr::NonNull,
};

/// Errors returned by [`AudioConverter`].
#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    /// The converter could not be created.
    #[error("audio converter creation failed")]
    Create,

    /// FFmpeg failed while converting or queueing samples.
    #[error("audio conversion failed")]
    Process,
}

/// One fixed-size interleaved S16 output chunk.
pub struct AudioFrame<'a> {
    samples: &'a [i16],
    frames: u32,
    timestamp_us: i64,
}

impl AudioFrame<'_> {
    /// Interleaved output samples.
    pub fn samples(&self) -> &[i16] {
        self.samples
    }

    /// Number of PCM frames in each channel.
    pub fn frames(&self) -> u32 {
        self.frames
    }

    /// Timestamp reported for this chunk, in microseconds.
    pub fn timestamp_us(&self) -> i64 {
        self.timestamp_us
    }
}

/// Whether the callback wants to continue receiving chunks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessResult {
    /// The callback accepted every produced chunk.
    Continue,
    /// The callback returned `false`, or the converter rejected a chunk.
    Stopped,
}

/// Reusable FFmpeg audio converter.
///
/// Input is interleaved `f32`. Output is interleaved S16, resampled to the
/// requested rate and channel count. The callback receives exactly
/// `frame_frames` PCM frames at a time.
pub struct AudioConverter {
    raw: NonNull<crate::sys::NictusAudioConverter>,
    input_channels: usize,
    output_channels: usize,
}

unsafe impl Send for AudioConverter {}

impl AudioConverter {
    /// Creates a converter from interleaved f32 audio to fixed S16 chunks.
    pub fn new(
        input_rate: u32,
        input_channels: u16,
        output_rate: u32,
        output_channels: u16,
        frame_frames: u32,
    ) -> Result<Self, AudioError> {
        let input_rate = i32::try_from(input_rate).map_err(|_| AudioError::Create)?;
        let output_rate = i32::try_from(output_rate).map_err(|_| AudioError::Create)?;
        let frame_frames = i32::try_from(frame_frames).map_err(|_| AudioError::Create)?;
        if input_rate <= 0
            || i32::from(input_channels) <= 0
            || output_rate <= 0
            || i32::from(output_channels) <= 0
            || frame_frames <= 0
        {
            return Err(AudioError::Create);
        }

        let mut raw = std::ptr::null_mut();
        let status = unsafe {
            crate::sys::audio_converter_create(
                input_rate,
                i32::from(input_channels),
                output_rate,
                i32::from(output_channels),
                frame_frames,
                &mut raw,
            )
        };

        if status != 0 {
            return Err(AudioError::Create);
        }

        let raw = NonNull::new(raw).ok_or(AudioError::Create)?;

        Ok(Self {
            raw,
            input_channels: usize::from(input_channels),
            output_channels: usize::from(output_channels),
        })
    }

    /// Converts one interleaved f32 input block.
    ///
    /// `timestamp_us` belongs to the start of the input block. Every emitted
    /// chunk receives a monotonically increasing timestamp.
    pub fn process<F>(
        &mut self,
        samples: &[f32],
        timestamp_us: i64,
        mut callback: F,
    ) -> Result<ProcessResult, AudioError>
    where
        F: FnMut(AudioFrame<'_>) -> bool,
    {
        if !samples.len().is_multiple_of(self.input_channels) {
            return Err(AudioError::Process);
        }

        let frames = samples.len() / self.input_channels;
        let frames = i32::try_from(frames).map_err(|_| AudioError::Process)?;
        let mut context = CallbackContext {
            callback: &mut callback,
            output_channels: self.output_channels,
        };

        let status = unsafe {
            crate::sys::audio_converter_process(
                self.raw.as_ptr(),
                samples.as_ptr(),
                frames,
                timestamp_us,
                Some(dispatch::<F>),
                std::ptr::from_mut(&mut context).cast(),
            )
        };

        match status {
            0 => Ok(ProcessResult::Continue),
            1 => Ok(ProcessResult::Stopped),
            _ => Err(AudioError::Process),
        }
    }
}

impl Drop for AudioConverter {
    fn drop(&mut self) {
        unsafe {
            crate::sys::audio_converter_destroy(self.raw.as_ptr());
        }
    }
}

struct CallbackContext<'a, F> {
    callback: &'a mut F,
    output_channels: usize,
}

unsafe extern "C" fn dispatch<F>(
    context: *mut c_void,
    samples: *const i16,
    frames: u32,
    timestamp_us: i64,
) -> c_int
where
    F: FnMut(AudioFrame<'_>) -> bool,
{
    if context.is_null() || samples.is_null() {
        return 0;
    }

    let context = unsafe { &mut *context.cast::<CallbackContext<'_, F>>() };
    let sample_count = frames as usize * context.output_channels;
    let samples = unsafe { std::slice::from_raw_parts(samples, sample_count) };
    if (context.callback)(AudioFrame {
        samples,
        frames,
        timestamp_us,
    }) {
        1
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resamples_to_fixed_s16_chunks() {
        let mut converter = AudioConverter::new(44_100, 2, 48_000, 2, 480).unwrap();
        let mut chunks = Vec::<(Vec<i16>, i64)>::new();
        let mut samples = vec![0.0_f32; 441 * 2];

        for block in 0..110 {
            for frame in 0..441 {
                let value = ((frame + block) as f32 * 0.01).sin() * 0.25;
                samples[frame * 2] = value;
                samples[frame * 2 + 1] = value;
            }

            let result = converter
                .process(&samples, block as i64 * 10_000, |frame| {
                    chunks.push((frame.samples().to_vec(), frame.timestamp_us()));
                    true
                })
                .unwrap();

            assert_eq!(result, ProcessResult::Continue);
        }

        assert!(chunks.len() >= 100);
        assert!(chunks.iter().all(|(samples, _)| samples.len() == 480 * 2));
        assert!(
            chunks
                .windows(2)
                .all(|pair| pair[1].1 - pair[0].1 == 10_000)
        );
    }
}
