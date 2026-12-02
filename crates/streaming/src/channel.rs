//! Peer-to-peer data channels.
//!
//! Create a local channel with
//! [`RTCPeerConnection::create_data_channel`](crate::RTCPeerConnection::create_data_channel).
//! The remote peer receives it through
//! [`RTCPeerConnectionObserver::on_data_channel`](crate::observer::RTCPeerConnectionObserver::on_data_channel).

use std::{
    collections::HashMap,
    ffi::{CStr, CString, NulError, c_int, c_void},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

use futures::channel::oneshot::{Sender, channel};
use parking_lot::RwLock;

use crate::{
    connection::{RTCError, RTCPeerConnection},
    cxx::{DataState, Priority},
};

/// Failure while creating a data channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataChannelError {
    /// A label, protocol, or native pointer was invalid.
    InvalidArgument,
    /// The peer connection has already been closed.
    PeerConnectionClosed,
    /// The requested data channel options were invalid.
    InvalidOptions,
    /// A required native resource could not be allocated.
    ResourceExhausted,
    /// WebRTC could not create the data channel.
    WebRtcFailure,
}

impl From<crate::cxx::RTCDataChannelCreateError> for DataChannelError {
    fn from(error: crate::cxx::RTCDataChannelCreateError) -> Self {
        match error {
            crate::cxx::RTCDataChannelCreateError::RTCDataChannelCreateErrorNone => {
                unreachable!(
                    "RTCDataChannelCreateErrorNone is not a valid DataChannelError"
                )
            }
            crate::cxx::RTCDataChannelCreateError::RTCDataChannelCreateErrorInvalidArgument => {
                Self::InvalidArgument
            }
            crate::cxx::RTCDataChannelCreateError::RTCDataChannelCreateErrorPeerConnectionClosed => {
                Self::PeerConnectionClosed
            }
            crate::cxx::RTCDataChannelCreateError::RTCDataChannelCreateErrorInvalidOptions => {
                Self::InvalidOptions
            }
            crate::cxx::RTCDataChannelCreateError::RTCDataChannelCreateErrorResourceExhausted => {
                Self::ResourceExhausted
            }
            crate::cxx::RTCDataChannelCreateError::RTCDataChannelCreateErrorWebRtcFailure => {
                Self::WebRtcFailure
            }
        }
    }
}

impl std::error::Error for DataChannelError {}

impl std::fmt::Display for DataChannelError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{self:?}")
    }
}

/// Options for
/// [`RTCPeerConnection::create_data_channel`](crate::RTCPeerConnection::create_data_channel).
///
///
/// Build them with [`RTCDataChannelOptionsBuilder`]. The default keeps
/// ordered delivery, no partial-reliability limit, an empty protocol, in-band
/// negotiation, stream id `0`, and librtc's default priority. `reliable` is
/// deprecated: librtc assumes a reliable channel unless a retransmission
/// limit is set, and the flag is still forwarded.
///
/// A non-zero retransmission limit selects partial reliability. When both
/// limits are non-zero, librtc applies `max_retransmit_time` and ignores
/// `max_retransmits`. A value of `0` means that limit is unset. Values above
/// `65535` are clamped by librtc.
pub struct DataChannelOptions {
    id: i8,
    reliable: bool,
    ordered: bool,
    max_retransmit_time: Option<u64>,
    max_retransmits: Option<u64>,
    protocol: CString,
    negotiated: bool,
    priority: Option<Priority>,
}

impl Default for DataChannelOptions {
    fn default() -> Self {
        Self {
            id: 0,
            reliable: false,
            ordered: true,
            max_retransmit_time: None,
            max_retransmits: None,
            protocol: CString::new("").unwrap(),
            negotiated: false,
            priority: None,
        }
    }
}

/// Builder for [`DataChannelOptions`].
///
/// Setters borrow the builder, so several options can be changed before
/// [`Self::build`].
#[derive(Default)]
pub struct RTCDataChannelOptionsBuilder {
    options: DataChannelOptions,
}

impl RTCDataChannelOptionsBuilder {
    /// Sets the deprecated `reliable` flag forwarded to librtc.
    ///
    /// librtc assumes reliability. A non-zero
    /// [`set_max_retransmit_time`](Self::set_max_retransmit_time) or
    /// [`set_max_retransmits`](Self::set_max_retransmits) selects partial
    /// reliability. The default is `false`.
    pub fn set_reliable(&mut self, reliable: bool) -> &mut Self {
        self.options.reliable = reliable;
        self
    }

    /// Sets whether messages must arrive in send order.
    ///
    /// The default is `true`.
    pub fn set_ordered(&mut self, ordered: bool) -> &mut Self {
        self.options.ordered = ordered;
        self
    }

    /// Limits retransmission to `max_retransmit_time` milliseconds.
    ///
    /// This is `maxPacketLifeTime` in the WebRTC JavaScript API. `0` clears
    /// the limit. librtc clamps larger values to `65535`. When this limit and
    /// [`set_max_retransmits`](Self::set_max_retransmits) are both non-zero,
    /// librtc uses this time limit.
    pub fn set_max_retransmit_time(&mut self, max_retransmit_time: u64) -> &mut Self {
        self.options.max_retransmit_time = Some(max_retransmit_time);
        self
    }

    /// Limits how many times a message is retransmitted.
    ///
    /// `0` clears the limit. librtc clamps larger values to `65535`. A
    /// non-zero [`set_max_retransmit_time`](Self::set_max_retransmit_time)
    /// takes precedence over this count.
    pub fn set_max_retransmits(&mut self, max_retransmits: u64) -> &mut Self {
        self.options.max_retransmits = Some(max_retransmits);
        self
    }

    /// Sets the application protocol name.
    ///
    /// librtc treats the string as opaque. The default is empty.
    ///
    /// # Errors
    ///
    /// Returns [`NulError`] when `protocol` contains an interior nul.
    pub fn set_protocol(&mut self, protocol: String) -> Result<&mut Self, NulError> {
        self.options.protocol = CString::new(protocol)?;
        Ok(self)
    }

    /// Sets whether the channel id was negotiated out of band.
    ///
    /// When `negotiated` is `true`, both peers must use the same
    /// [`set_id`](Self::set_id). librtc rejects a negotiated id outside
    /// `0..=65534`. When it is `false`, librtc negotiates the id and ignores
    /// the configured value.
    pub fn set_negotiated(&mut self, negotiated: bool) -> &mut Self {
        self.options.negotiated = negotiated;
        self
    }

    /// Sets the SCTP stream id.
    ///
    /// The value is an `i8`, so the largest id this builder can request is
    /// `127`. The default is `0`. A negative id is the unset value. The id is
    /// sent to librtc only when [`set_negotiated`](Self::set_negotiated) is
    /// `true`.
    pub fn set_id(&mut self, id: i8) -> &mut Self {
        self.options.id = id;
        self
    }

    /// Sets the outgoing packet priority.
    ///
    /// `None` selects [`Priority::PriorityDefault`].
    pub fn set_priority(&mut self, priority: Option<Priority>) -> &mut Self {
        self.options.priority = priority;
        self
    }

    /// Returns the options.
    pub fn build(self) -> DataChannelOptions {
        self.options
    }
}

/// Receives bytes from an [`RTCDataChannel`].
///
/// [`RTCDataChannel::register_sink`] calls [`sink`](Self::sink) on a WebRTC
/// thread for each message. The method must not block or call back into the
/// channel. The return value is ignored.
///
/// [`close`](Self::close) runs when that registration ends, either because
/// its [`SinkListener`] is dropped or because the channel is dropped.
pub trait Sink: Send + Sync {
    /// Handles one received message.
    ///
    /// `bytes` is borrowed only for this call. An empty slice is a message
    /// with no payload. The return value is ignored.
    fn sink(&self, bytes: &[u8]) -> bool;

    /// Notifies the sink that it will receive no further messages.
    ///
    /// Called while the channel's sink list is locked. Do not register or
    /// drop another sink on the same channel from this method.
    fn close(&self);
}

unsafe extern "C" fn create_data_channel_callback(
    error: crate::cxx::RTCDataChannelCreateError,
    raw: *mut crate::cxx::RTCDataChannel,
    ctx: *mut c_void,
) {
    if !ctx.is_null() {
        if let Some(sender) =
            unsafe { &mut *ctx.cast::<Option<Sender<Result<RTCDataChannel, DataChannelError>>>>() }
                .take()
        {
            let _ = sender.send(
                if !matches!(
                    error,
                    crate::cxx::RTCDataChannelCreateError::RTCDataChannelCreateErrorNone
                ) {
                    Err(error.into())
                } else if raw.is_null() {
                    Err(DataChannelError::WebRtcFailure)
                } else {
                    RTCDataChannel::from_raw(raw).ok_or(DataChannelError::WebRtcFailure)
                },
            );
        }
    } else {
        tracing::error!(
            target: "rtc",
            "create data channel callback received a null context"
        );
    }
}

impl RTCPeerConnection {
    /// Creates a data channel and waits until the native channel exists.
    ///
    /// The returned channel accepts [`RTCDataChannel::send`] once
    /// [`RTCDataChannel::get_state`] reports [`DataState::DataStateOpen`].
    /// The remote peer receives the channel through
    /// [`RTCPeerConnectionObserver::on_data_channel`](crate::observer::RTCPeerConnectionObserver::on_data_channel).
    ///
    /// # Errors
    ///
    /// Returns [`RTCError::NulError`] when `label` contains an interior nul.
    /// Returns [`RTCError::CallbackDropped`] when the completion callback does
    /// not run, and [`RTCError::CreateDataChannelFailed`] when librtc rejects
    /// the channel. The wrapped [`DataChannelError`] is an invalid argument, a
    /// closed peer connection, invalid options, an allocation failure, or a
    /// WebRTC failure. A negotiated id outside the range librtc accepts is an
    /// invalid-options failure.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use nictus_streaming::{
    ///     channel::DataChannelOptions,
    ///     connection::{RTCError, RTCPeerConnection},
    /// };
    ///
    /// async fn open(pc: &RTCPeerConnection) -> Result<(), RTCError> {
    ///     let channel = pc
    ///         .create_data_channel("chat", &DataChannelOptions::default())
    ///         .await?;
    ///     channel.send(b"hello");
    ///     Ok(())
    /// }
    /// ```
    pub async fn create_data_channel(
        &self,
        label: &str,
        options: &DataChannelOptions,
    ) -> Result<RTCDataChannel, RTCError> {
        let label = CString::new(label).map_err(RTCError::NulError)?;

        let options = crate::cxx::DataChannelOptions {
            id: options.id as c_int,
            reliable: options.reliable,
            ordered: options.ordered,
            negotiated: options.negotiated,
            protocol: options.protocol.as_ptr(),
            max_retransmits: options.max_retransmits.unwrap_or(0),
            max_retransmit_time: options.max_retransmit_time.unwrap_or(0),
            priority: options.priority.unwrap_or(Priority::PriorityDefault),
        };

        let (sender, receiver) = channel::<Result<RTCDataChannel, DataChannelError>>();
        let mut context = Some(sender);

        unsafe {
            crate::cxx::rtc_create_data_channel(
                self.as_ptr().cast_mut(),
                label.as_ptr(),
                std::ptr::from_ref(&options).cast_mut().cast(),
                Some(create_data_channel_callback),
                std::ptr::from_mut(&mut context).cast(),
            )
        };

        receiver
            .await
            .map_err(|_| RTCError::CallbackDropped)?
            .map_err(RTCError::CreateDataChannelFailed)
    }
}

unsafe extern "C" fn on_data_channel_message(ctx: *mut c_void, bytes: *mut u8, size: u64) {
    if !ctx.is_null() {
        let bytes = if !bytes.is_null() {
            unsafe { std::slice::from_raw_parts(bytes, size as usize) }
        } else {
            &[]
        };

        // Native owns only an opaque integer id. Looking the sink set up in a
        // registry makes late callbacks harmless even if they race with the
        // channel being destroyed.
        let callback_id = ctx as usize;
        let sinks = callback_contexts().lock().get(&callback_id).cloned();
        if let Some(sinks) = sinks {
            for sink in sinks.read().values() {
                sink.sink(bytes);
            }
        }
    } else {
        tracing::error!(
            target: "rtc",
            "data channel message callback received a null context"
        );
    }
}

type Sinks = Arc<RwLock<HashMap<usize, Box<dyn Sink>>>>;
type CallbackContexts = parking_lot::Mutex<HashMap<usize, Sinks>>;

static CALLBACK_CONTEXTS: OnceLock<CallbackContexts> = OnceLock::new();
static NEXT_CALLBACK_ID: AtomicUsize = AtomicUsize::new(1);

fn callback_contexts() -> &'static CallbackContexts {
    CALLBACK_CONTEXTS.get_or_init(Default::default)
}

/// A peer-to-peer channel for arbitrary bytes.
///
/// [`send`](Self::send) forwards bytes to the remote peer.
/// [`register_sink`](Self::register_sink) receives messages from that peer.
/// Several sinks can listen at once. Dropping the channel frees the native
/// object and closes every sink that is still registered.
pub struct RTCDataChannel {
    raw: *const crate::cxx::RTCDataChannel,
    label: String,
    sinks: Sinks,
    sequence: AtomicUsize,
    callback_id: usize,
}

unsafe impl Send for RTCDataChannel {}
unsafe impl Sync for RTCDataChannel {}

impl RTCDataChannel {
    /// Label assigned by the peer that created the channel.
    pub fn label(&self) -> &str {
        &self.label
    }

    /// Sends `bytes` to the remote peer.
    ///
    /// An empty slice is ignored. librtc also ignores the call unless
    /// [`get_state`](Self::get_state) is [`DataState::DataStateOpen`].
    ///
    /// # Panics
    ///
    /// Panics if `bytes.len()` does not fit in a C `int`.
    pub fn send(&self, bytes: &[u8]) {
        assert!(
            bytes.len() <= c_int::MAX as usize,
            "bytes length must fit in a C int"
        );

        unsafe {
            crate::cxx::rtc_send_data_channel_msg(
                self.raw.cast_mut().cast(),
                bytes.as_ptr().cast_mut(),
                bytes.len() as c_int,
            )
        }
    }

    /// Returns the current connection state.
    pub fn get_state(&self) -> DataState {
        unsafe { crate::cxx::rtc_get_data_channel_state(self.raw.cast_mut().cast()) }
    }

    /// Create data channel from raw type ptr.
    pub(crate) fn from_raw(raw: *const crate::cxx::RTCDataChannel) -> Option<Self> {
        if !raw.is_null() {
            let label = unsafe { (*raw).label };
            if !label.is_null() {
                match unsafe { CStr::from_ptr(label) }.to_str() {
                    Ok(label) => {
                        let sinks: Sinks = Default::default();
                        let callback_id = NEXT_CALLBACK_ID.fetch_add(1, Ordering::Relaxed);
                        callback_contexts()
                            .lock()
                            .insert(callback_id, sinks.clone());

                        unsafe {
                            crate::cxx::rtc_set_data_channel_msg_h(
                                raw.cast_mut().cast(),
                                Some(on_data_channel_message),
                                callback_id as *mut c_void,
                            )
                        }

                        Some(Self {
                            raw,
                            sinks,
                            callback_id,
                            sequence: AtomicUsize::new(0),
                            label: label.to_string(),
                        })
                    }
                    Err(_) => {
                        tracing::error!(target: "rtc", "data channel label is not valid UTF-8");

                        None
                    }
                }
            } else {
                tracing::error!(target: "rtc", "data channel label pointer is null");

                None
            }
        } else {
            tracing::error!(target: "rtc", "data channel pointer is null");

            None
        }
    }

    /// Registers another sink for messages from the remote peer.
    ///
    /// Every registered sink receives each message. `sink` is called on a
    /// WebRTC thread and must not block. Drop the returned [`SinkListener`]
    /// to unregister this sink and run [`Sink::close`].
    pub fn register_sink<T>(&self, sink: T) -> SinkListener
    where
        T: Sink + 'static,
    {
        let id = self.sequence.fetch_add(1, Ordering::Relaxed);

        self.sinks.write().insert(id, Box::new(sink));

        SinkListener {
            id,
            sinks: self.sinks.clone(),
        }
    }
}

impl Drop for RTCDataChannel {
    fn drop(&mut self) {
        unsafe {
            crate::cxx::rtc_remove_data_channel_msg_h(self.raw.cast_mut().cast());
            crate::cxx::rtc_free_data_channel(self.raw.cast_mut().cast());
        }
        callback_contexts().lock().remove(&self.callback_id);

        while let Some((_, sink)) = self.sinks.write().drain().next() {
            sink.close();
        }
    }
}

/// Unregisters one sink installed by [`RTCDataChannel::register_sink`].
///
/// Dropping the listener removes that sink and calls [`Sink::close`]. Other
/// sinks on the same channel stay registered.
pub struct SinkListener {
    id: usize,
    sinks: Sinks,
}

impl Drop for SinkListener {
    fn drop(&mut self) {
        if let Some(sink) = self.sinks.write().remove(&self.id) {
            sink.close();
        }
    }
}
