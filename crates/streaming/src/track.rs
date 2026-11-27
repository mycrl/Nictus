//! Media tracks, track lifecycle, and frame sinks.
//!
//! Track types, peer-connection operations, and frame sinks live in this
//! module. A [`MediaStreamTrack`] is parameterized by [`VideoTrack`] or
//! [`AudioTrack`].

use std::{
    error::Error,
    ffi::{CStr, CString, NulError, c_char, c_void},
    fmt,
    marker::PhantomData,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr::NonNull,
    sync::Arc,
};

use futures::channel::oneshot::{Sender, channel};

use crate::{
    connection::{RTCError, RTCPeerConnection},
    frame::{AudioFrame, NativeVideoFrame, RawEncodedVideoFrame, VideoFrame},
};

mod private {
    pub trait Sealed {}
}

/// Selects video-specific behavior on a [`MediaStreamTrack`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VideoTrack;

/// Selects audio-specific behavior on a [`MediaStreamTrack`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioTrack;

/// A media kind accepted by [`MediaStreamTrack`].
///
/// This trait is sealed. The supported kinds are [`VideoTrack`] and
/// [`AudioTrack`].
pub trait MediaStreamTrackType: private::Sealed + Send + Sync + 'static {}

impl private::Sealed for VideoTrack {}
impl MediaStreamTrackType for VideoTrack {}

impl private::Sealed for AudioTrack {}
impl MediaStreamTrackType for AudioTrack {}

/// Failure while creating or configuring a track.
#[derive(Debug)]
pub enum MediaStreamError {
    /// The native track constructor returned null.
    CreateTrackFailed,
    /// A label contained an interior nul.
    NulError(NulError),
    /// The track handler callback registration failed.
    SetTrackHandlerFailed(TrackSinkError),
}

impl Error for MediaStreamError {}

impl fmt::Display for MediaStreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

/// Failure while adding a track to a peer connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackAddError {
    /// A required pointer or stream id was invalid.
    InvalidArgument,
    /// The peer connection has already been closed.
    PeerConnectionClosed,
    /// The track is already attached to the peer connection.
    AlreadyAttached,
    /// The native track has no usable source.
    SourceUnavailable,
    /// WebRTC could not create the native track.
    CreateTrackFailed,
    /// WebRTC could not add the track.
    AddTrackFailed,
    /// A required native resource could not be allocated.
    ResourceExhausted,
    /// The initial sender parameters were rejected.
    SenderParametersRejected,
}

macro_rules! impl_ffi_error {
    ($sys:ty, $rust:ty, $none:path, { $($from:path => $to:path),+ $(,)? }) => {
        impl From<$sys> for $rust {
            fn from(error: $sys) -> Self {
                match error {
                    $none => unreachable!("success is not a valid error"),
                    $($from => $to),+
                }
            }
        }
    };
}

impl_ffi_error!(crate::cxx::RTCTrackAddError, TrackAddError,
    crate::cxx::RTCTrackAddError::RTCTrackAddErrorNone,
    {
        crate::cxx::RTCTrackAddError::RTCTrackAddErrorInvalidArgument => Self::InvalidArgument,
        crate::cxx::RTCTrackAddError::RTCTrackAddErrorPeerConnectionClosed => Self::PeerConnectionClosed,
        crate::cxx::RTCTrackAddError::RTCTrackAddErrorAlreadyAttached => Self::AlreadyAttached,
        crate::cxx::RTCTrackAddError::RTCTrackAddErrorSourceUnavailable => Self::SourceUnavailable,
        crate::cxx::RTCTrackAddError::RTCTrackAddErrorCreateTrackFailed => Self::CreateTrackFailed,
        crate::cxx::RTCTrackAddError::RTCTrackAddErrorAddTrackFailed => Self::AddTrackFailed,
        crate::cxx::RTCTrackAddError::RTCTrackAddErrorResourceExhausted => Self::ResourceExhausted,
    }
);

impl Error for TrackAddError {}

impl fmt::Display for TrackAddError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

/// Failure while removing a track from a peer connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackRemoveError {
    /// A required pointer was invalid.
    InvalidArgument,
    /// The peer connection has already been closed.
    PeerConnectionClosed,
    /// The track is not attached to the peer connection.
    NotAttached,
    /// WebRTC could not remove the track.
    RemoveTrackFailed,
}

impl_ffi_error!(crate::cxx::RTCTrackRemoveError, TrackRemoveError,
    crate::cxx::RTCTrackRemoveError::RTCTrackRemoveErrorNone,
    {
        crate::cxx::RTCTrackRemoveError::RTCTrackRemoveErrorInvalidArgument => Self::InvalidArgument,
        crate::cxx::RTCTrackRemoveError::RTCTrackRemoveErrorPeerConnectionClosed => Self::PeerConnectionClosed,
        crate::cxx::RTCTrackRemoveError::RTCTrackRemoveErrorNotAttached => Self::NotAttached,
        crate::cxx::RTCTrackRemoveError::RTCTrackRemoveErrorRemoveTrackFailed => Self::RemoveTrackFailed,
    }
);

impl Error for TrackRemoveError {}

impl fmt::Display for TrackRemoveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

/// Failure while installing a frame sink on a track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackSinkError {
    /// The track or frame handler was invalid.
    InvalidArgument,
    /// The peer connection has already been closed.
    PeerConnectionClosed,
    /// The native track is no longer available.
    TrackUnavailable,
    /// A required native resource could not be allocated.
    ResourceExhausted,
    /// The native completion callback never ran.
    CallbackDropped,
}

impl_ffi_error!(crate::cxx::RTCTrackSinkError, TrackSinkError,
    crate::cxx::RTCTrackSinkError::RTCTrackSinkErrorNone,
    {
        crate::cxx::RTCTrackSinkError::RTCTrackSinkErrorInvalidArgument => Self::InvalidArgument,
        crate::cxx::RTCTrackSinkError::RTCTrackSinkErrorPeerConnectionClosed => Self::PeerConnectionClosed,
        crate::cxx::RTCTrackSinkError::RTCTrackSinkErrorTrackUnavailable => Self::TrackUnavailable,
        crate::cxx::RTCTrackSinkError::RTCTrackSinkErrorResourceExhausted => Self::ResourceExhausted,
    }
);

impl Error for TrackSinkError {}

impl fmt::Display for TrackSinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

struct MediaStreamTrackInner<T> {
    raw: *const crate::cxx::MediaStreamTrack,
    label: String,
    kind: PhantomData<T>,
}

impl<T> Drop for MediaStreamTrackInner<T> {
    fn drop(&mut self) {
        unsafe {
            crate::cxx::rtc_free_media_stream_track(self.raw.cast_mut());
        }
    }
}

/// A video or audio track that can be added to an [`RTCPeerConnection`].
///
/// Use [`MediaStreamTrack<VideoTrack>`] for video and
/// [`MediaStreamTrack<AudioTrack>`] for audio.
#[derive(Clone)]
pub struct MediaStreamTrack<T>(Arc<MediaStreamTrackInner<T>>);

/// Initial video sender parameters applied while adding a video track.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoSenderParameters {
    /// Minimum bitrate in bits per second.
    pub min_bitrate_bps: u32,
    /// Maximum bitrate in bits per second.
    pub max_bitrate_bps: u32,
    /// Maximum frame rate in frames per second.
    pub max_framerate: f64,
}

/// A video sender belonging to one peer connection.
///
/// The sender is tied to the lifetime of the [`RTCPeerConnection`] that
/// created it. It can be used to update sender parameters after the initial
/// configuration passed to [`RTCPeerConnection::add_video_track`].
pub struct VideoSender<'a> {
    peer: &'a RTCPeerConnection,
    track: MediaStreamTrack<VideoTrack>,
}

impl VideoSender<'_> {
    /// Updates the maximum bitrate and frame rate for this sender.
    ///
    /// Returns `false` when WebRTC rejects the parameters.
    pub fn set_parameters(&self, parameters: VideoSenderParameters) -> bool {
        self.peer.set_video_sender_parameters(
            &self.track,
            parameters.min_bitrate_bps,
            parameters.max_bitrate_bps,
            parameters.max_framerate,
        )
    }

    /// Returns the track owned by this sender.
    pub fn track(&self) -> &MediaStreamTrack<VideoTrack> {
        &self.track
    }
}

unsafe impl<T> Send for MediaStreamTrack<T> {}
unsafe impl<T> Sync for MediaStreamTrack<T> {}

impl<T> MediaStreamTrack<T> {
    /// Returns the native media stream track pointer.
    ///
    /// The pointer stays valid until this value is dropped.
    pub fn as_ptr(&self) -> *const crate::cxx::MediaStreamTrack {
        self.0.raw
    }

    /// Label passed to the constructor or assigned by the remote peer.
    pub fn label(&self) -> &str {
        &self.0.label
    }

    fn create(
        label: &str,
        create: impl FnOnce(*const c_char) -> *const crate::cxx::MediaStreamTrack,
        expected_kind: crate::cxx::MediaStreamTrackKind,
    ) -> Result<Self, MediaStreamError> {
        let label_pointer = CString::new(label).map_err(MediaStreamError::NulError)?;
        let raw = create(label_pointer.as_ptr());
        Self::from_raw_parts(raw, label.to_owned(), expected_kind)
            .ok_or(MediaStreamError::CreateTrackFailed)
    }

    fn from_raw_parts(
        raw: *const crate::cxx::MediaStreamTrack,
        label: String,
        expected_kind: crate::cxx::MediaStreamTrackKind,
    ) -> Option<Self> {
        if raw.is_null() {
            tracing::error!(target: "rtc", "media stream track pointer is null");

            return None;
        }

        if unsafe { (*raw).kind } != expected_kind {
            tracing::error!(
                target: "rtc",
                "media stream track kind does not match its Rust type"
            );

            return None;
        }

        Some(Self(Arc::new(MediaStreamTrackInner {
            raw,
            label,
            kind: PhantomData,
        })))
    }

    fn label_from_raw(raw: *const crate::cxx::MediaStreamTrack) -> Option<String> {
        if raw.is_null() {
            tracing::error!(target: "rtc", "media stream track pointer is null");

            return None;
        }

        let label = unsafe { (*raw).label };
        if label.is_null() {
            tracing::error!(target: "rtc", "media stream track label pointer is null");

            return None;
        }

        Some(
            unsafe { CStr::from_ptr(label) }
                .to_string_lossy()
                .to_string(),
        )
    }

    async fn add_sink_with<F, S>(
        &self,
        sink: S,
        register: TrackSinkRegistrar<F>,
    ) -> Result<TrackSinkListener, MediaStreamError>
    where
        F: MediaFrame,
        S: MediaStreamTrackSink<Frame = F> + 'static,
    {
        let sink: Box<FrameSink<F>> = Box::new(sink);
        let sink = Box::into_raw(Box::new(sink));
        let (sender, receiver) = channel();
        let completion = Box::into_raw(Box::new(SinkCompletion {
            sender: Some(sender),
        }));

        let registration = unsafe {
            register(
                self.0.raw.cast_mut(),
                frame_callback::<F>,
                destroy_frame_sink::<F>,
                sink.cast(),
                add_sink_callback,
                completion.cast(),
            )
        };

        let listener =
            NonNull::new(registration).map(|registration| TrackSinkListener { registration });

        let error = receiver.await.map_err(|_| {
            MediaStreamError::SetTrackHandlerFailed(TrackSinkError::CallbackDropped)
        })?;

        if let Some(error) = error {
            return Err(MediaStreamError::SetTrackHandlerFailed(error));
        }

        listener.ok_or(MediaStreamError::SetTrackHandlerFailed(
            TrackSinkError::InvalidArgument,
        ))
    }
}

/// Receives frames from a [`MediaStreamTrack`].
///
/// `add_sink` calls [`sink`](Self::sink) on a WebRTC thread. The method must
/// not block or call back into the track's peer connection. The adapter
/// ignores the return value.
pub trait MediaStreamTrackSink: Sync + Send {
    /// Frame type produced by the track.
    type Frame;

    /// Handles one frame.
    ///
    /// The return value is ignored.
    fn sink(&self, frame: Self::Frame) -> bool;
}

pub(crate) trait MediaFrame: Send + Sync + 'static {
    type Raw;

    unsafe fn from_raw(raw: &Self::Raw) -> Option<Self>
    where
        Self: Sized;

    unsafe fn free(raw: *mut Self::Raw);
}

type TrackSinkRegistrar<F> = unsafe fn(
    *mut crate::cxx::MediaStreamTrack,
    unsafe extern "C" fn(*mut c_void, *mut <F as MediaFrame>::Raw),
    unsafe extern "C" fn(*mut c_void),
    *mut c_void,
    unsafe extern "C" fn(crate::cxx::RTCTrackSinkError, *mut c_void),
    *mut c_void,
) -> *mut crate::cxx::RTCTrackSinkRegistration;

unsafe fn register_video_sink(
    track: *mut crate::cxx::MediaStreamTrack,
    on_frame: unsafe extern "C" fn(*mut c_void, *mut crate::cxx::IVideoFrame),
    destroy: unsafe extern "C" fn(*mut c_void),
    frame_ctx: *mut c_void,
    on_complete: unsafe extern "C" fn(crate::cxx::RTCTrackSinkError, *mut c_void),
    complete_ctx: *mut c_void,
) -> *mut crate::cxx::RTCTrackSinkRegistration {
    let sink = crate::cxx::RTCVideoTrackSink {
        ctx: frame_ctx,
        on_frame: Some(on_frame),
        destroy: Some(destroy),
    };

    unsafe { crate::cxx::rtc_add_video_track_sink(track, &sink, Some(on_complete), complete_ctx) }
}

unsafe fn register_audio_sink(
    track: *mut crate::cxx::MediaStreamTrack,
    on_frame: unsafe extern "C" fn(*mut c_void, *mut crate::cxx::IAudioFrame),
    destroy: unsafe extern "C" fn(*mut c_void),
    frame_ctx: *mut c_void,
    on_complete: unsafe extern "C" fn(crate::cxx::RTCTrackSinkError, *mut c_void),
    complete_ctx: *mut c_void,
) -> *mut crate::cxx::RTCTrackSinkRegistration {
    let sink = crate::cxx::RTCAudioTrackSink {
        ctx: frame_ctx,
        on_frame: Some(on_frame),
        destroy: Some(destroy),
    };

    unsafe { crate::cxx::rtc_add_audio_track_sink(track, &sink, Some(on_complete), complete_ctx) }
}

type FrameSink<F> = dyn MediaStreamTrackSink<Frame = F>;

/// Keeps one Rust sink registered with the native WebRTC track.
///
/// Dropping the listener unregisters the sink. Native WebRTC performs frame
/// delivery for all listeners; this value only owns one registration and does
/// not participate in broadcasting. Drop it from a thread other than the sink
/// callback.
#[must_use = "the sink is unregistered as soon as the listener is dropped"]
pub struct TrackSinkListener {
    registration: NonNull<crate::cxx::RTCTrackSinkRegistration>,
}

unsafe impl Send for TrackSinkListener {}
unsafe impl Sync for TrackSinkListener {}

impl Drop for TrackSinkListener {
    fn drop(&mut self) {
        unsafe {
            crate::cxx::rtc_free_track_sink(self.registration.as_ptr());
        }
    }
}

impl MediaStreamTrack<VideoTrack> {
    /// Creates a local video track.
    ///
    /// # Errors
    ///
    /// Returns [`MediaStreamError::NulError`] when `label` contains an interior
    /// nul, and [`MediaStreamError::CreateTrackFailed`] when librtc returns a
    /// null track.
    pub fn new(label: &str) -> Result<Self, MediaStreamError> {
        Self::create(
            label,
            |label| unsafe { crate::cxx::rtc_create_video_track(label).cast() },
            crate::cxx::MediaStreamTrackKind::MediaStreamTrackKindVideo,
        )
    }

    pub(crate) fn from_raw(raw: *const crate::cxx::MediaStreamTrack) -> Option<Self> {
        let label = Self::label_from_raw(raw)?;
        Self::from_raw_parts(
            raw,
            label,
            crate::cxx::MediaStreamTrackKind::MediaStreamTrackKindVideo,
        )
    }

    /// Sends one YUV frame on a locally created track.
    ///
    /// `frame` is borrowed only for this call. A frame with a zero dimension,
    /// or planar data that does not cover its strides, is not sent.
    pub fn add_frame(&self, frame: &VideoFrame) {
        let Ok(raw) = RawEncodedVideoFrame::try_from(frame) else {
            return;
        };

        unsafe {
            crate::cxx::rtc_add_video_track_frame(
                self.0.raw.cast_mut(),
                std::ptr::from_ref(&raw.raw).cast_mut().cast(),
            );
        }
    }

    /// Sends one captured native frame without copying it to the CPU.
    ///
    /// `librtc` takes its own reference to the texture, so the caller may
    /// release the texture as soon as this returns. Returns `false` when the
    /// frame is unusable, for example a zero-sized texture or a D3D11 frame
    /// without a device.
    pub fn add_native_frame(&self, frame: &NativeVideoFrame) -> bool {
        let raw = frame.to_sys();
        unsafe { crate::cxx::rtc_add_video_track_native_frame(self.0.raw.cast_mut(), &raw) }
    }

    /// Registers an additional video sink with the native WebRTC track.
    ///
    /// Every listener receives each frame directly from WebRTC's broadcaster.
    /// Keep the returned listener alive for as long as the sink should receive
    /// frames. Drop the listener from a thread other than the sink callback.
    pub async fn add_sink<S>(&self, sink: S) -> Result<TrackSinkListener, MediaStreamError>
    where
        S: MediaStreamTrackSink<Frame = VideoFrame> + 'static,
    {
        self.add_sink_with::<VideoFrame, S>(sink, register_video_sink)
            .await
    }
}

impl MediaStreamTrack<AudioTrack> {
    /// Creates a local audio track.
    ///
    /// # Errors
    ///
    /// Returns [`MediaStreamError::NulError`] when `label` contains an interior
    /// nul, and [`MediaStreamError::CreateTrackFailed`] when librtc returns a
    /// null track.
    pub fn new(label: &str) -> Result<Self, MediaStreamError> {
        Self::create(
            label,
            |label| unsafe { crate::cxx::rtc_create_audio_track(label).cast() },
            crate::cxx::MediaStreamTrackKind::MediaStreamTrackKindAudio,
        )
    }

    pub(crate) fn from_raw(raw: *const crate::cxx::MediaStreamTrack) -> Option<Self> {
        let label = Self::label_from_raw(raw)?;
        Self::from_raw_parts(
            raw,
            label,
            crate::cxx::MediaStreamTrackKind::MediaStreamTrackKindAudio,
        )
    }

    /// Sends one PCM frame on a locally created track.
    ///
    /// `frame` is borrowed only for this call. The samples pointer passed to
    /// librtc is [`AudioFrame::samples`]; `frames`, `channels`, and
    /// `sample_rate` are forwarded unchanged.
    pub fn add_frame(&self, frame: &AudioFrame) {
        let raw = crate::cxx::IAudioFrame::from(frame);

        unsafe {
            crate::cxx::rtc_add_audio_track_frame(
                self.0.raw.cast_mut(),
                std::ptr::from_ref(&raw).cast_mut().cast(),
            );
        }
    }

    /// Registers an additional PCM sink with the native WebRTC track.
    ///
    /// Every listener receives each frame directly from WebRTC's sink set.
    /// Keep the returned listener alive for as long as the sink should receive
    /// frames. Drop the listener from a thread other than the sink callback.
    pub async fn add_sink<S>(&self, sink: S) -> Result<TrackSinkListener, MediaStreamError>
    where
        S: MediaStreamTrackSink<Frame = AudioFrame> + 'static,
    {
        self.add_sink_with::<AudioFrame, S>(sink, register_audio_sink)
            .await
    }
}

impl MediaFrame for VideoFrame {
    type Raw = crate::cxx::IVideoFrame;

    unsafe fn from_raw(raw: &Self::Raw) -> Option<Self> {
        VideoFrame::try_from(raw).ok()
    }

    unsafe fn free(raw: *mut Self::Raw) {
        unsafe {
            crate::cxx::rtc_free_video_frame(raw);
        }
    }
}

impl MediaFrame for AudioFrame {
    type Raw = crate::cxx::IAudioFrame;

    unsafe fn from_raw(raw: &Self::Raw) -> Option<Self> {
        AudioFrame::try_from(raw).ok()
    }

    unsafe fn free(raw: *mut Self::Raw) {
        unsafe {
            crate::cxx::rtc_free_audio_frame(raw);
        }
    }
}

pub(crate) trait TrackOwner: Send + Sync {
    fn raw(&self) -> *const crate::cxx::MediaStreamTrack;
}

impl<T: MediaStreamTrackType> TrackOwner for MediaStreamTrack<T> {
    fn raw(&self) -> *const crate::cxx::MediaStreamTrack {
        self.0.raw
    }
}

struct SinkCompletion {
    sender: Option<Sender<Option<TrackSinkError>>>,
}

unsafe extern "C" fn add_sink_callback(error: crate::cxx::RTCTrackSinkError, ctx: *mut c_void) {
    if !ctx.is_null() {
        let mut completion = unsafe { Box::from_raw(ctx.cast::<SinkCompletion>()) };
        if let Some(sender) = completion.sender.take() {
            let error = match error {
                crate::cxx::RTCTrackSinkError::RTCTrackSinkErrorNone => None,
                error => Some(error.into()),
            };
            let _ = sender.send(error);
        }
    } else {
        tracing::error!(
            target: "rtc",
            "add track sink callback received a null context"
        );
    }
}

unsafe extern "C" fn frame_callback<F: MediaFrame>(ctx: *mut c_void, raw: *mut F::Raw) {
    if !ctx.is_null() && !raw.is_null() {
        let result = catch_unwind(AssertUnwindSafe(|| {
            if let Some(frame) = unsafe { F::from_raw(&*raw) } {
                unsafe { &*ctx.cast::<Box<FrameSink<F>>>() }.sink(frame);
            }
        }));

        if result.is_err() {
            tracing::error!(target: "rtc", "track frame sink panicked");
        }

        unsafe {
            F::free(raw);
        }
    } else if ctx.is_null() {
        tracing::error!(
            target: "rtc",
            "track frame callback received a null sink context"
        );

        if !raw.is_null() {
            unsafe {
                F::free(raw);
            }
        }
    } else {
        tracing::error!(target: "rtc", "track frame callback received a null frame");
    }
}

unsafe extern "C" fn destroy_frame_sink<F: MediaFrame>(ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }

    let result = catch_unwind(AssertUnwindSafe(|| {
        drop(unsafe { Box::from_raw(ctx.cast::<Box<FrameSink<F>>>()) });
    }));

    if result.is_err() {
        tracing::error!(
            target: "rtc",
            "track frame sink panicked while being destroyed"
        );
    }
}

type TrackResult<E> = (Option<E>, Arc<dyn TrackOwner>);

struct TrackCallbackContext<E> {
    sender: Option<Sender<TrackResult<E>>>,
    track: Option<Arc<dyn TrackOwner>>,
}

macro_rules! track_callback {
    ($name:ident, $callback_error:ty, $rust_error:ty, $none:path, $label:literal) => {
        unsafe extern "C" fn $name(error: $callback_error, ctx: *mut c_void) {
            if ctx.is_null() {
                tracing::error!(
                    target: "rtc",
                    concat!($label, " callback received a null context")
                );
                return;
            }
            let mut context =
                unsafe { Box::from_raw(ctx.cast::<TrackCallbackContext<$rust_error>>()) };
            if let (Some(sender), Some(track)) = (context.sender.take(), context.track.take()) {
                let error = (!matches!(error, $none)).then(|| error.into());
                let _ = sender.send((error, track));
            }
        }
    };
}

track_callback!(
    add_track_callback,
    crate::cxx::RTCTrackAddError,
    TrackAddError,
    crate::cxx::RTCTrackAddError::RTCTrackAddErrorNone,
    "add track"
);
track_callback!(
    remove_track_callback,
    crate::cxx::RTCTrackRemoveError,
    TrackRemoveError,
    crate::cxx::RTCTrackRemoveError::RTCTrackRemoveErrorNone,
    "remove track"
);

impl RTCPeerConnection {
    /// Adds `track` to the connection under `stream_id`.
    ///
    /// `stream_id` is copied into the session description and is not retained
    /// by the Rust wrapper. The connection keeps `track` alive until
    /// [`remove_track`](Self::remove_track) or until the connection is dropped.
    ///
    /// # Errors
    ///
    /// Returns [`RTCError::NulError`] when the stream id contains an interior
    /// nul, and [`RTCError::CallbackDropped`] when the completion callback does
    /// not run. [`RTCError::AddTrackFailed`] carries a [`TrackAddError`]: an
    /// invalid argument, a closed peer connection, a track that is already
    /// attached, a missing source, a native create or add failure, or an
    /// allocation failure.
    pub async fn add_track<T>(
        &self,
        track: MediaStreamTrack<T>,
        stream_id: &str,
    ) -> Result<(), RTCError>
    where
        T: MediaStreamTrackType,
    {
        let raw_track = track.raw();
        let stream_id = CString::new(stream_id).map_err(RTCError::NulError)?;
        let (sender, receiver) = channel();
        let context = Box::into_raw(Box::new(TrackCallbackContext::<TrackAddError> {
            sender: Some(sender),
            track: Some(Arc::new(track)),
        }));

        unsafe {
            crate::cxx::rtc_add_media_stream_track(
                self.as_ptr().cast_mut(),
                raw_track.cast_mut().cast(),
                stream_id.as_ptr(),
                Some(add_track_callback),
                context.cast(),
            )
        };

        let (error, track) = receiver.await.map_err(|_| RTCError::CallbackDropped)?;
        if let Some(error) = error {
            return Err(RTCError::AddTrackFailed(error));
        }

        self.tracks().lock().push(track);

        Ok(())
    }

    /// Adds a video track and applies its initial sender parameters.
    ///
    /// If the sender rejects the parameters, the added track is removed before
    /// the error is returned.
    ///
    /// The returned [`VideoSender`] can update the same parameters later when
    /// network conditions change.
    pub async fn add_video_track(
        &self,
        track: MediaStreamTrack<VideoTrack>,
        stream_id: &str,
        parameters: VideoSenderParameters,
    ) -> Result<VideoSender<'_>, RTCError> {
        self.add_track(track.clone(), stream_id).await?;
        if !self.set_video_sender_parameters(
            &track,
            parameters.min_bitrate_bps,
            parameters.max_bitrate_bps,
            parameters.max_framerate,
        ) {
            let _ = self.remove_track(Arc::new(track.clone())).await;

            return Err(RTCError::AddTrackFailed(
                TrackAddError::SenderParametersRejected,
            ));
        }

        Ok(VideoSender { peer: self, track })
    }

    fn set_video_sender_parameters(
        &self,
        track: &MediaStreamTrack<VideoTrack>,
        min_bitrate_bps: u32,
        max_bitrate_bps: u32,
        max_framerate: f64,
    ) -> bool {
        unsafe {
            crate::cxx::rtc_set_video_track_sender_params(
                self.as_ptr().cast_mut(),
                track.as_ptr().cast_mut().cast(),
                min_bitrate_bps,
                max_bitrate_bps,
                max_framerate,
            )
        }
    }

    /// Stops sending media from `track`.
    ///
    /// The connection drops its stored handle when librtc reports success.
    /// After the signaling state is stable, stopping a track requires another
    /// offer/answer exchange.
    /// [`RTCPeerConnectionObserver::on_renegotiation_needed`](crate::observer::RTCPeerConnectionObserver::on_renegotiation_needed)
    /// reports that.
    ///
    /// # Errors
    ///
    /// Returns [`RTCError::CallbackDropped`] when the completion callback does
    /// not run. [`RTCError::RemoveTrackFailed`] carries a [`TrackRemoveError`]:
    /// an invalid argument, a closed peer connection, a track that is not
    /// attached, or a native remove failure.
    pub async fn remove_track<T>(&self, track: Arc<MediaStreamTrack<T>>) -> Result<(), RTCError>
    where
        T: MediaStreamTrackType,
    {
        let track: Arc<dyn TrackOwner> = track;
        let raw_track = track.raw();
        let raw_track_address = raw_track.addr();
        let (sender, receiver) = channel();
        let context = Box::into_raw(Box::new(TrackCallbackContext::<TrackRemoveError> {
            sender: Some(sender),
            track: Some(track),
        }));

        unsafe {
            crate::cxx::rtc_remove_media_stream_track(
                self.as_ptr().cast_mut(),
                raw_track.cast_mut().cast(),
                Some(remove_track_callback),
                context.cast(),
            )
        };

        let (error, _track) = receiver.await.map_err(|_| RTCError::CallbackDropped)?;
        if let Some(error) = error {
            return Err(RTCError::RemoveTrackFailed(error));
        }

        self.tracks()
            .lock()
            .retain(|registered| registered.raw().addr() != raw_track_address);

        Ok(())
    }

    pub(crate) fn clear_tracks(&mut self) {
        for track in self.take_tracks() {
            unsafe {
                crate::cxx::rtc_detach_media_stream_track(
                    self.as_ptr().cast_mut(),
                    track.raw().cast_mut().cast(),
                )
            };
        }
    }
}
