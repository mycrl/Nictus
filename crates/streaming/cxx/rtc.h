/**
 * rtc.h - public C API of librtc.
 *
 * Created by Mr.Panda on 2023/2/21.
 */

#ifndef LIBRTC_RTC_H
#define LIBRTC_RTC_H
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#if defined(_WIN32)
#if defined(LIBRTC_STATIC)
#define LIBRTC_API
#elif defined(LIBRTC_EXPORTS)
#define LIBRTC_API __declspec(dllexport)
#else
#define LIBRTC_API __declspec(dllimport)
#endif
#elif defined(__GNUC__) || defined(__clang__)
#define LIBRTC_API __attribute__((visibility("default")))
#else
#define LIBRTC_API
#endif

// ABI version reported by rtc_get_abi_version.
#define LIBRTC_ABI_VERSION 14

#ifdef __cplusplus
extern "C"
{
#endif

    // Result of adding one media track to a peer connection.
    typedef enum
    {
        RTCTrackAddErrorNone,
        RTCTrackAddErrorInvalidArgument,
        RTCTrackAddErrorPeerConnectionClosed,
        RTCTrackAddErrorAlreadyAttached,
        RTCTrackAddErrorSourceUnavailable,
        RTCTrackAddErrorCreateTrackFailed,
        RTCTrackAddErrorAddTrackFailed,
        RTCTrackAddErrorResourceExhausted,
    } RTCTrackAddError;

    // Result of removing one media track from a peer connection.
    typedef enum
    {
        RTCTrackRemoveErrorNone,
        RTCTrackRemoveErrorInvalidArgument,
        RTCTrackRemoveErrorPeerConnectionClosed,
        RTCTrackRemoveErrorNotAttached,
        RTCTrackRemoveErrorRemoveTrackFailed,
    } RTCTrackRemoveError;

    // Result of installing a frame handler on a media track.
    typedef enum
    {
        RTCTrackSinkErrorNone,
        RTCTrackSinkErrorInvalidArgument,
        RTCTrackSinkErrorPeerConnectionClosed,
        RTCTrackSinkErrorTrackUnavailable,
        RTCTrackSinkErrorResourceExhausted,
    } RTCTrackSinkError;

    // Result of creating an offer or answer.
    typedef enum
    {
        RTCCreateDescriptionErrorNone,
        RTCCreateDescriptionErrorPeerConnectionClosed,
        RTCCreateDescriptionErrorResourceExhausted,
        RTCCreateDescriptionErrorWebRtcFailure,
        RTCCreateDescriptionErrorSerializationFailed,
    } RTCCreateDescriptionError;

    // Result of applying a local or remote session description.
    typedef enum
    {
        RTCSetDescriptionErrorNone,
        RTCSetDescriptionErrorInvalidArgument,
        RTCSetDescriptionErrorPeerConnectionClosed,
        RTCSetDescriptionErrorResourceExhausted,
        RTCSetDescriptionErrorWebRtcFailure,
    } RTCSetDescriptionError;

    // Result of adding one remote ICE candidate.
    typedef enum
    {
        RTCAddIceCandidateErrorNone,
        RTCAddIceCandidateErrorInvalidArgument,
        RTCAddIceCandidateErrorPeerConnectionClosed,
        RTCAddIceCandidateErrorInvalidCandidate,
        RTCAddIceCandidateErrorRejected,
    } RTCAddIceCandidateError;

    // Result of creating a data channel.
    typedef enum
    {
        RTCDataChannelCreateErrorNone,
        RTCDataChannelCreateErrorInvalidArgument,
        RTCDataChannelCreateErrorPeerConnectionClosed,
        RTCDataChannelCreateErrorInvalidOptions,
        RTCDataChannelCreateErrorResourceExhausted,
        RTCDataChannelCreateErrorWebRtcFailure,
    } RTCDataChannelCreateError;

    // Session description type used by an offer/answer exchange.
    typedef enum
    {
        /**
         * The initial proposal in an offer/answer exchange. Negotiation begins
         * with an offer sent from the caller to the callee.
         */
        RTCSessionDescriptionTypeOffer,

        // An SDP answer that is not the final answer.
        RTCSessionDescriptionTypePrAnswer,

        /**
         * The agreed-upon configuration. This description is sent to finish
         * negotiation.
         */
        RTCSessionDescriptionTypeAnswer,

        /**
         * An empty description that rolls the connection back to the previous
         * stable state.
         */
        RTCSessionDescriptionTypeRollback,
    } RTCSessionDescriptionType;

    /**
     * One end of a connection, or a potential connection, and how it is
     * configured.
     *
     * `type` says which part of the offer/answer exchange this description
     * belongs to. `sdp` is the session descriptor.
     */
    typedef struct
    {
        // Offer, answer, provisional answer, or rollback.
        RTCSessionDescriptionType type;

        /**
         * SDP describing the session. librtc copies input SDP before the call
         * returns. SDP delivered to a callback is borrowed only for that
         * callback.
         */
        const char *sdp;
    } RTCSessionDescription;

    /**
     * How the ICE agent groups media onto DTLS transports.
     *
     * This controls negotiation when the remote peer is not compatible with
     * the SDP BUNDLE standard. A BUNDLE-aware peer ends negotiation on one
     * transport regardless of the policy, and transports created up front are
     * closed at that point. A BUNDLE carries all media across one 5-tuple:
     * one IP and port on each peer, using the same transport protocol.
     *
     * BundelPolicyDefault leaves librtc's built-in policy in place. The other
     * values are applied when the connection is created. The name preserves
     * librtc's spelling.
     */
    typedef enum
    {
        // Leaves librtc's built-in policy in place.
        BundelPolicyDefault = 0,

        /**
         * The ICE agent initially creates one RTCDtlsTransport for each type
         * of content: audio, video, and data channels. If the remote endpoint
         * is not BUNDLE-aware, each transport handles one type of data.
         */
        BundelPolicyBalanced = 1,

        /**
         * The ICE agent initially creates one RTCDtlsTransport per media track
         * and a separate one for data channels. If the remote endpoint is not
         * BUNDLE-aware, each track keeps its own transport.
         */
        BundelPolicyMaxCompat,

        /**
         * The ICE agent initially creates only a single RTCDtlsTransport to
         * carry all of the peer connection's data. If the remote endpoint is
         * not BUNDLE-aware, only one track is negotiated and the rest are
         * ignored.
         */
        BundelPolicyMaxBundle,
    } BundelPolicy;

    /**
     * Which ICE candidates the agent is allowed to use.
     *
     * If the policy is not specified, all candidates are considered.
     */
    typedef enum
    {
        // Leaves librtc's built-in policy in place.
        IceTransportPolicyDefault = 0,

        // Disables ICE candidates.
        IceTransportPolicyNone = 1,

        /**
         * Only ICE candidates whose IP addresses are being relayed, such as
         * those passed through a STUN or TURN server, are considered.
         */
        IceTransportPolicyRelay,

        /**
         * Only candidates with public IP addresses are considered. Removed
         * from the specification's May 13, 2016 working draft.
         */
        IceTransportPolicyPublic,

        // Every ICE candidate is considered.
        IceTransportPolicyAll,
    } IceTransportPolicy;

    /**
     * Whether RTCP is multiplexed on the RTP ICE candidates, so a peer that
     * cannot multiplex RTCP can still be negotiated.
     */
    typedef enum
    {
        /**
         * Leaves librtc's built-in policy in place. librtc's default is to
         * require multiplexing.
         */
        RtcpMuxPolicyDefault = 0,

        /**
         * Gather both RTP and RTCP candidates. RTCP is multiplexed onto the
         * RTP candidates when the remote peer supports it. Otherwise both
         * candidate sets are returned separately.
         */
        RtcpMuxPolicyNegotiate = 1,

        /**
         * Gather RTP candidates only, and multiplex RTCP onto them.
         * Negotiation fails when the remote peer cannot multiplex RTCP. This
         * is librtc's default value.
         */
        RtcpMuxPolicyRequire,
    } RtcpMuxPolicy;

    /**
     * One STUN or TURN server the ICE agent may use.
     *
     * Without a server, ICE can only connect peers that already share a
     * network path. Strings are borrowed for the call that reads this struct.
     */
    typedef struct
    {
        /**
         * Credential used to log into the server. Used only when this entry
         * is a TURN server.
         */
        const char *credential;

        // URLs that can be used to connect to the server.
        const char *const *urls;

        // Number of entries in `urls`.
        int urls_size;

        /**
         * Username used during TURN authentication. Ignored for a STUN
         * server.
         */
        const char *username;
    } RTCIceServer;

    /**
     * Configuration copied into a new peer connection.
     *
     * String fields are copied while rtc_create_peer_connection is executing.
     * The struct describes the local device's side of a connection to a
     * remote peer.
     */
    typedef struct
    {
        // How media is grouped onto DTLS transports.
        BundelPolicy bundle_policy;

        // Which ICE candidates the agent may use.
        IceTransportPolicy ice_transport_policy;

        /**
         * Target peer identity. Not enforced yet.
         *
         * When this is set, a future implementation will refuse to connect
         * unless the remote peer authenticates with this name. NULL leaves
         * the identity unset.
         */
        const char *peer_identity;

        // Whether RTCP is multiplexed onto RTP candidates.
        RtcpMuxPolicy rtcp_mux_policy;

        // STUN and TURN servers. NULL when `ice_servers_size` is zero.
        const RTCIceServer *ice_servers;

        // Number of entries in `ice_servers`.
        int ice_servers_size;

        /**
         * Number of ICE candidates to gather before the local description is
         * set. Zero, the default, does not prefetch. A larger pool can make
         * the first connection faster because candidates are already available
         * when the local description is applied.
         */
        int ice_candidate_pool_size;
    } RTCPeerConnectionConfigure;

    /**
     * Aggregate peer-connection state: new, connecting, connected,
     * disconnected, failed, and close.
     */
    typedef enum
    {
        // The connection has been created and is not connecting yet.
        PeerConnectionStateNew,

        // ICE and DTLS handshakes are in progress.
        PeerConnectionStateConnecting,

        // The connection can carry media and data.
        PeerConnectionStateConnected,

        // Connectivity was lost. The connection may recover.
        PeerConnectionStateDisconnected,

        // The connection has been closed.
        PeerConnectionStateClose,

        // The connection failed and will not recover on its own.
        PeerConnectionStateFailed,
    } PeerConnectionState;

    /**
     * Signaling state of a peer connection.
     *
     * Stable negotiation is SignalingStateStable. A local offer moves to
     * SignalingStateHaveLocalOffer, and a remote offer moves to
     * SignalingStateHaveRemoteOffer. Provisional answers use
     * SignalingStateHaveLocalPrAnswer and SignalingStateHaveRemotePrAnswer.
     * SignalingStateClosed means the connection is closed.
     */
    typedef enum
    {
        // No offer is outstanding.
        SignalingStateStable,

        // A local offer has been applied.
        SignalingStateHaveLocalOffer,

        // A local provisional answer has been applied.
        SignalingStateHaveLocalPrAnswer,

        // A remote offer has been applied.
        SignalingStateHaveRemoteOffer,

        // A remote provisional answer has been applied.
        SignalingStateHaveRemotePrAnswer,

        // The connection is closed.
        SignalingStateClosed,
    } SignalingState;

    /**
     * ICE candidate gathering state. Gathering moves from
     * IceGatheringStateNew to IceGatheringStateGathering and then
     * IceGatheringStateComplete.
     */
    typedef enum
    {
        // Gathering has not started.
        IceGatheringStateNew,

        // Candidates are being collected.
        IceGatheringStateGathering,

        // Every transport has finished gathering candidates.
        IceGatheringStateComplete,
    } IceGatheringState;

    /**
     * ICE connection state reported to the peer connection observer.
     *
     * The values move from IceConnectionStateNew through
     * IceConnectionStateChecking to IceConnectionStateConnected or
     * IceConnectionStateCompleted. IceConnectionStateDisconnected can recover.
     * IceConnectionStateFailed and IceConnectionStateClosed are terminal.
     * IceConnectionStateMax is not a state librtc reports to observers.
     */
    typedef enum
    {
        // Checking has not started.
        IceConnectionStateNew,

        // Candidate pairs are being checked.
        IceConnectionStateChecking,

        // A usable candidate pair has been found.
        IceConnectionStateConnected,

        // Checking has finished.
        IceConnectionStateCompleted,

        // Candidate checks failed. This state is terminal.
        IceConnectionStateFailed,

        // Connectivity was lost after a successful check. This can recover.
        IceConnectionStateDisconnected,

        // The connection is closed. This state is terminal.
        IceConnectionStateClosed,

        // Not a state librtc reports to observers.
        IceConnectionStateMax,
    } IceConnectionState;

    // Whether a media track carries video or audio.
    typedef enum
    {
        // A video track.
        MediaStreamTrackKindVideo,

        // An audio track.
        MediaStreamTrackKindAudio,
    } MediaStreamTrackKind;

    /**
     * A single media track within a stream.
     *
     * Tracks are normally audio or video. `kind` and `label` describe the
     * track. The remaining pointers are librtc implementation state.
     */
    typedef struct
    {
        /**
         * Media kind. This stays unchanged when the track is disconnected
         * from its source.
         */
        MediaStreamTrackKind kind;

        /**
         * User-agent label identifying the track source, such as "internal
         * microphone". Empty when no source has been connected, and unchanged
         * when the track is later disconnected. Library-owned and read-only.
         * Freed by rtc_free_media_stream_track.
         */
        const char *label;

        // Internal video source. Callers must not access this field.
        void *video_source;

        // Internal video sink. Callers must not access this field.
        void *video_sink;

        // Internal audio source. Callers must not access this field.
        void *audio_source;

        // Internal audio sink. Callers must not access this field.
        void *audio_sink;

        // Internal sender. Callers must not access this field.
        void *sender;
    } MediaStreamTrack;

    /**
     * One ICE candidate that may be used to establish a peer connection.
     *
     * A candidate describes the protocols and routing needed to reach the
     * remote device. Each side proposes candidates until both peers select
     * one. Strings in a callback are borrowed and must not be freed or
     * retained.
     */
    typedef struct
    {
        /**
         * Candidate line taken from the SDP "candidate" attribute. An empty
         * string marks the end of the candidate list. Borrowed callback data.
         * Do not free or retain this string.
         */
        const char *candidate;

        /**
         * Identification tag of the associated media stream, or NULL when
         * there is none. NULL is the default.
         */
        const char *sdp_mid;

        // Zero-based index of the associated media line in the SDP.
        int sdp_mline_index;
    } RTCIceCandidate;

    // Pixel format of a video frame. Values match webrtc::VideoFrameBuffer::Type.
    typedef enum
    {
        // An external hardware or texture-backed buffer.
        RTCVideoFrameBufferTypeNative = 0,

        // 8-bit planar 4:2:0.
        RTCVideoFrameBufferTypeI420 = 1,

        // 8-bit planar 4:2:0 with alpha.
        RTCVideoFrameBufferTypeI420A = 2,

        // 8-bit planar 4:2:2.
        RTCVideoFrameBufferTypeI422 = 3,

        // 8-bit planar 4:4:4.
        RTCVideoFrameBufferTypeI444 = 4,

        // 10-bit planar 4:2:0 stored in 16-bit samples.
        RTCVideoFrameBufferTypeI010 = 5,

        // 10-bit planar 4:2:2 stored in 16-bit samples.
        RTCVideoFrameBufferTypeI210 = 6,

        // 10-bit planar 4:4:4 stored in 16-bit samples.
        RTCVideoFrameBufferTypeI410 = 7,

        // 8-bit semi-planar NV12.
        RTCVideoFrameBufferTypeNV12 = 8,
    } RTCVideoFrameBufferType;

    // Which native storage a frame refers to.
    typedef enum
    {
        // Not a native frame. Planar buffers use this value.
        RTCNativeFrameKindNone = 0,

        // A Direct3D 11 texture, as produced by desktop capture.
        RTCNativeFrameKindD3D11Texture = 1,

        // A CUDA device pointer, as produced by NVDEC.
        RTCNativeFrameKindCudaBuffer = 2,
    } RTCNativeFrameKind;

    /**
     * A pushed native frame, described without callbacks.
     *
     * Rust describes the texture it already owns; librtc takes its own reference
     * and never calls back into Rust for the pixels. `object` is an
     * ID3D11Texture2D for RTCVideoFrameKindD3D11Texture and a CUdeviceptr for
     * RTCVideoFrameKindCudaBuffer. `device` is the ID3D11Device that created the
     * texture.
     *
     * The fields are borrowed for the duration of rtc_add_video_track_frame.
     * librtc retains the object before returning, so the caller may release its
     * own reference immediately afterwards.
     */
    typedef struct
    {
        // Native storage kind.
        RTCNativeFrameKind kind;

        // ID3D11Device that owns `object`. Required for D3D11 textures.
        void *device;

        // ID3D11Texture2D or CUdeviceptr.
        void *object;

        // Texture array slice to use as the frame.
        uint32_t array_index;

        // DXGI_FORMAT of the texture, or zero to derive it from `buffer_type`.
        uint32_t format;

        // Frame width in pixels.
        uint32_t width;

        // Frame height in pixels.
        uint32_t height;

        // Capture timestamp in microseconds.
        int64_t timestamp_us;

        // RTP clock timestamp. Video uses a 90 kHz clock.
        uint32_t rtp_timestamp;

        // Optional callback invoked after every librtc/WebRTC reference to the
        // texture has been released. NULL when the caller does not use a pool.
        void (*release)(void *ctx);

        // Context passed to `release`.
        void *release_ctx;
    } RTCNativeVideoFrame;

    /**
     * An opaque decoded native frame owned by librtc.
     *
     * Returned by rtc_video_frame_native() and released with
     * rtc_free_native_video_frame. Rust treats it as an opaque handle: it never
     * interprets the pixels, and passing the frame on to a renderer only
     * forwards the pointer.
     */
    typedef struct RTCNativeVideoHandle RTCNativeVideoHandle;

    /**
     * A borrowed video frame view.
     *
     * For planar formats, strides are measured in bytes. I420, I422, I444,
     * I010, I210 and I410 use three planes. I420A uses four planes. NV12 uses
     * two planes. Frames backed by hardware surfaces set `buffer_type` to
     * RTCVideoFrameBufferTypeNative and carry a handle in `native_handle`
     * instead of planes; obtain it with rtc_video_frame_native().
     */
    typedef struct
    {
        // Pixel format, or native storage.
        RTCVideoFrameBufferType buffer_type;

        // Width in pixels.
        uint32_t width;

        // Height in pixels.
        uint32_t height;

        // Capture timestamp in microseconds.
        int64_t timestamp;

        // RTP clock timestamp. Video uses a 90 kHz clock.
        uint32_t rtp_timestamp;

        // Number of valid entries in `planes` and `strides`.
        uint32_t plane_count;

        // Plane pointers. Unused entries are NULL. Borrowed.
        const uint8_t *planes[4];

        // Bytes from one row to the next in each plane. Unused entries are zero.
        uint32_t strides[4];

        /**
         * Native frame owned by librtc, or NULL for a planar frame.
         *
         * Valid only until the frame callback returns; take another reference
         * with rtc_retain_native_video_frame before keeping it.
         */
        RTCNativeVideoHandle *native_handle;
    } IVideoFrame;

    // One borrowed PCM frame of interleaved signed 16-bit samples.
    typedef struct
    {
        // Total PCM payload size in bytes.
        size_t size;

        // Number of samples per channel.
        size_t frames;

        // Number of interleaved channels.
        size_t channels;

        // Sample rate in hertz.
        int sample_rate;

        // Capture timestamp in milliseconds, using the same clock as TimeMillis().
        int64_t timestamp;

        // Interleaved samples. Borrowed. The packed length is `frames * channels`.
        const int16_t *data;
    } IAudioFrame;

    // One video sink registered with a media track.
    typedef struct
    {
        // Opaque context passed to `on_frame` and `destroy`.
        void *ctx;

        // Receives ownership of each frame wrapper.
        void (*on_frame)(void *ctx, IVideoFrame *frame);

        // Releases `ctx` after the native sink has stopped calling `on_frame`.
        void (*destroy)(void *ctx);
    } RTCVideoTrackSink;

    // One audio sink registered with a media track.
    typedef struct
    {
        // Opaque context passed to `on_frame` and `destroy`.
        void *ctx;

        // Receives ownership of each frame wrapper.
        void (*on_frame)(void *ctx, IAudioFrame *frame);

        // Releases `ctx` after the native sink has stopped calling `on_frame`.
        void (*destroy)(void *ctx);
    } RTCAudioTrackSink;

    // A native registration returned by rtc_add_video_track_sink or
    // rtc_add_audio_track_sink.
    typedef struct RTCTrackSinkRegistration RTCTrackSinkRegistration;

    /**
     * Connection state of a data channel.
     *
     * The channel opens, can send while open, and then closes.
     */
    typedef enum
    {
        // The channel is opening.
        DataStateConnecting,

        // The channel can send.
        DataStateOpen,

        // The channel is closing.
        DataStateClosing,

        // The channel can no longer send.
        DataStateClosed
    } DataState;

    /**
     * Outgoing packet priority of a data channel.
     *
     * PriorityDefault selects librtc's built-in priority. The remaining
     * values request very low, low, medium, or high priority.
     */
    typedef enum
    {
        // librtc's built-in priority.
        PriorityDefault = 0,

        // Lowest priority.
        PriorityVeryLow = 1,

        // Low priority.
        PriorityLow,

        // Medium priority.
        PriorityMedium,

        // High priority.
        PriorityHigh,
    } Priority;

    /**
     * Options for a data channel created with rtc_create_data_channel.
     *
     * `protocol` is borrowed and copied during channel creation. A non-zero
     * retransmission limit selects partial reliability. When both limits are
     * set, librtc applies `max_retransmit_time` and ignores `max_retransmits`.
     */
    typedef struct
    {
        /**
         * Deprecated. Reliability is assumed, and the channel is unreliable
         * when `max_retransmit_time` or `max_retransmits` is set.
         */
        bool reliable;

        // True when ordered delivery is required.
        bool ordered;

        /**
         * Maximum time in milliseconds during which retransmissions are sent.
         * After this time, no further retransmissions are sent.
         *
         * Cannot be set together with `max_retransmits`. This is called
         * maxPacketLifeTime in the WebRTC JS API. Negative values are ignored,
         * and positive values are clamped to 0-65535.
         */
        uint64_t max_retransmit_time;

        /**
         * Maximum number of retransmissions. Cannot be set together with
         * `max_retransmit_time`. Negative values are ignored, and positive
         * values are clamped to 0-65535.
         */
        uint64_t max_retransmits;

        /**
         * Application protocol name, opaque to WebRTC. Borrowed. librtc copies
         * it during channel creation.
         */
        const char *protocol;

        /**
         * True when the channel id was negotiated out of band and librtc must
         * not send an in-band "open" message. When true, `id` must be set.
         * When false, `id` is negotiated in band.
         */
        bool negotiated;

        // SCTP stream id. -1 when unset.
        int id;

        // Outgoing packet priority.
        Priority priority;
    } DataChannelOptions;

    /**
     * A channel for bidirectional peer-to-peer transfers of arbitrary data.
     *
     * Every data channel belongs to one peer connection. A connection can
     * have up to 65534 data channels. The practical limit can be lower.
     */
    typedef struct
    {
        // Library-owned and read-only. Freed by rtc_free_data_channel.
        const char *label;

        // Internal channel. Callers must not access this field.
        void *channel;
    } RTCDataChannel;

    /**
     * Reports a signaling-state change. `state` is the new state. `ctx` is
     * the observer context.
     */
    typedef void (*RTCSignalingChangeCallback)(void *ctx, SignalingState state);

    /**
     * Reports a data channel created by the remote peer. The callback receives
     * ownership of `channel` and releases it with rtc_free_data_channel.
     */
    typedef void (*RTCObserverDataChannelCallback)(void *ctx, RTCDataChannel *channel);

    // Reports a change in ICE candidate gathering.
    typedef void (*RTCIceGatheringChangeCallback)(void *ctx, IceGatheringState state);

    /**
     * Reports one local ICE candidate. `candidate` is borrowed and is invalid
     * after the callback returns.
     */
    typedef void (*RTCIceCandidateCallback)(void *ctx, RTCIceCandidate *candidate);

    // Reports that negotiation through the signaling channel is required.
    typedef void (*RTCRenegotiationNeededCallback)(void *ctx);

    // Reports a change in the ICE connection state.
    typedef void (*RTCIceConnectionChangeCallback)(void *ctx, IceConnectionState state);

    /**
     * Reports a remote media track. The callback receives ownership of `track`
     * and releases it with rtc_free_media_stream_track.
     */
    typedef void (*RTCTrackCallback)(void *ctx, MediaStreamTrack *track);

    // Reports a change in the aggregate peer-connection state.
    typedef void (*RTCConnectionChangeCallback)(void *ctx, PeerConnectionState state);

    /**
     * Callbacks for one peer connection.
     *
     * Every callback slot may be NULL. Callbacks run on WebRTC-owned threads.
     * Applications must not assume that this is the thread that called into
     * librtc. `ctx` is borrowed and must stay valid until
     * rtc_close_peer_connection returns.
     */
    typedef struct
    {
        // Borrowed application context passed to every callback.
        void *ctx;

        /**
         * The connection's signaling state changed. The new value is the
         * callback's state argument.
         */
        RTCSignalingChangeCallback on_signaling_change;

        /**
         * The remote peer created a data channel. The callback receives
         * ownership and releases it with rtc_free_data_channel.
         */
        RTCObserverDataChannelCallback on_datachannel;

        /**
         * ICE candidate gathering changed. The state moves from new to
         * gathering when collection starts, and to complete when every
         * transport has finished gathering.
         */
        RTCIceGatheringChangeCallback on_ice_gathering_change;

        /**
         * A local ICE candidate is ready to send to the remote peer. The
         * candidate is borrowed and is invalid after the callback returns.
         * An empty candidate marks the end of this gathering generation.
         */
        RTCIceCandidateCallback on_ice_candidate;

        /**
         * Negotiation through the signaling channel is required. This happens
         * during the initial setup and again when the session changes.
         */
        RTCRenegotiationNeededCallback on_renegotiation_needed;

        // The ICE connection state changed.
        RTCIceConnectionChangeCallback on_ice_connection_change;

        /**
         * A remote track was added. The callback receives ownership and
         * releases it with rtc_free_media_stream_track.
         */
        RTCTrackCallback on_track;

        /**
         * The aggregate connection state changed. The new state is new,
         * connecting, connected, disconnected, failed, or close.
         */
        RTCConnectionChangeCallback on_connection_change;
    } RTCObserver;

    // Video codec identifier. Values match webrtc::VideoCodecType.
    typedef enum
    {
        // A codec that is not one of the named values below.
        RTCVideoCodecTypeGeneric = 0,

        // VP8.
        RTCVideoCodecTypeVP8 = 1,

        // VP9.
        RTCVideoCodecTypeVP9 = 2,

        // AV1.
        RTCVideoCodecTypeAV1 = 3,

        // H.264.
        RTCVideoCodecTypeH264 = 4,

        // H.265.
        RTCVideoCodecTypeH265 = 5,
    } RTCVideoCodecType;

    /**
     * One video codec this build can encode and/or decode.
     *
     * Returned by rtc_get_video_codecs after probing the backends. Only codecs
     * with at least one available direction are reported.
     */
    typedef struct
    {
        // Codec identity.
        RTCVideoCodecType type;

        // SDP format name, for example "AV1" or "H264". Static storage; valid
        // for the process lifetime.
        const char *sdp_name;

        // Whether an encoder backend is available.
        bool encoder_available;

        // Whether a decoder backend is available.
        bool decoder_available;

        // Whether the encoder backend uses hardware acceleration.
        bool encoder_hardware;

        // Whether the decoder backend uses hardware acceleration.
        bool decoder_hardware;
    } RTCVideoCodecInfo;

    /**
     * Encoder and decoder codec selection for one peer connection.
     *
     * The two directions are selected independently. Set `encoder` to
     * RTCVideoCodecTypeGeneric to create a receive-only connection, and
     * `decoder` to RTCVideoCodecTypeGeneric for a send-only one.
     *
     * Pass a NULL selection when creating a peer connection to use the first
     * available codec for each direction.
     */
    typedef struct
    {
        // Must be sizeof(RTCVideoCodecSelection).
        size_t size;

        // Codec used to encode outgoing video.
        RTCVideoCodecType encoder;

        // Codec used to decode incoming video.
        RTCVideoCodecType decoder;
    } RTCVideoCodecSelection;

    // Returns the ABI version of the loaded librtc library.
    LIBRTC_API uint32_t rtc_get_abi_version(void);

    /**
     * Returns the video codecs this build can actually use.
     *
     * The list is probed from the compiled-in backends, so a codec appears only
     * when at least one direction is available. The result is static storage
     * that stays valid for the process lifetime; do not free it. `count` is
     * required and receives the number of entries. Returns NULL when no codec is
     * available.
     */
    LIBRTC_API const RTCVideoCodecInfo *rtc_get_video_codecs(size_t *count);

    /**
     * Initializes process-wide WebRTC facilities.
     *
     * Creating a peer connection does this lazily, so calling this function
     * is optional. Returns false on failure.
     */
    LIBRTC_API bool rtc_initialize(void);

    /**
     * Releases process-wide WebRTC facilities.
     *
     * Call only after every peer connection has been closed and no WebRTC
     * handle remains in use. No new connection may be created after this
     * function returns.
     */
    LIBRTC_API void rtc_shutdown(void);

    // Severity of one WebRTC log line.
    typedef enum
    {
        // Verbose diagnostic line.
        LoggingSeverityVerbose,

        // Informational line.
        LoggingSeverityInfo,

        // Warning.
        LoggingSeverityWarning,

        // Error.
        LoggingSeverityError,

        // No output. Used as a minimum severity that discards every line.
        LoggingSeverityNone,
    } LoggingSeverity;

    /**
     * Receives one WebRTC log line.
     *
     * The callback runs synchronously on a WebRTC-owned thread. `message` and
     * `file` are borrowed only for the callback. `file` may be NULL.
     */
    typedef void (
        *LoggingHandler)(const char *message, const char *file, int line, LoggingSeverity severity, void *ctx);

    /**
     * Installs one process-wide WebRTC log sink and suppresses the default
     * stderr output.
     *
     * Calling this again replaces the previous handler. Lines below
     * `min_severity` are discarded. `ctx` is passed through to `handler`.
     */
    LIBRTC_API void rtc_set_log_handler(LoggingHandler handler, LoggingSeverity min_severity, void *ctx);

    // Removes the process-wide log sink and restores stderr output.
    LIBRTC_API void rtc_remove_log_handler(void);

    /**
     * Creates a peer connection between the local device and a remote peer.
     *
     * `config`, `codecs` and `observer` are borrowed. String fields in `config`
     * are copied before this function returns. `codecs` selects the encoder and
     * decoder independently; a NULL `codecs` picks the first available codec for
     * each direction. The observer and its `ctx` must stay valid until
     * rtc_close_peer_connection returns. Returns NULL on failure. The caller
     * closes the connection with rtc_close_peer_connection.
     */
    LIBRTC_API void *rtc_create_peer_connection(const RTCPeerConnectionConfigure *config,
                                                const RTCVideoCodecSelection *codecs,
                                                const RTCObserver *observer);

    /**
     * Closes the peer connection and destroys the handle.
     *
     * This terminates the ICE agent, ends ongoing ICE processing and active
     * streams, and releases ICE resources including TURN permissions. Senders
     * are stopped once this returns. The handle must not be used afterwards.
     */
    LIBRTC_API void rtc_close_peer_connection(void *peer);

    /**
     * Completion callback for rtc_add_ice_candidate.
     *
     * Runs on a WebRTC-owned thread and must not block that thread.
     */
    typedef void (*AddIceCandidateCallback)(RTCAddIceCandidateError error, void *ctx);

    /**
     * Adds a remote ICE candidate to the peer connection.
     *
     * A missing candidate, a NULL candidate, or an empty candidate string is
     * an end-of-candidates marker. The completion callback runs on a
     * WebRTC-owned thread.
     */
    LIBRTC_API void rtc_add_ice_candidate(void *peer,
                                          RTCIceCandidate *icecandidate,
                                          AddIceCandidateCallback callback,
                                          void *ctx);

    /**
     * Completion callback for rtc_create_offer and rtc_create_answer.
     *
     * Runs on a WebRTC-owned thread and must not block that thread. `error`,
     * `desc` and `desc->sdp` are borrowed and only valid until the callback
     * returns.
     */
    typedef void (*CreateDescCallback)(RTCCreateDescriptionError error, RTCSessionDescription *desc, void *ctx);

    /**
     * Creates an SDP answer to an offer received from the remote peer.
     *
     * The answer describes attached media, supported codecs, and candidates
     * already gathered. Deliver it to the remote peer to continue negotiation.
     */
    LIBRTC_API void rtc_create_answer(void *peer, CreateDescCallback callback, void *ctx);

    /**
     * Creates an SDP offer for a new connection or a renegotiation.
     *
     * The offer describes attached media tracks, supported codecs, and
     * candidates already gathered.
     */
    LIBRTC_API void rtc_create_offer(void *peer, CreateDescCallback callback, void *ctx);

    /**
     * Completion callback for rtc_set_local_description and
     * rtc_set_remote_description.
     *
     * Runs on a WebRTC-owned thread and must not block that thread.
     */
    typedef void (*SetDescCallback)(RTCSetDescriptionError error, void *ctx);

    /**
     * Sets the local session description.
     *
     * The description specifies the local media format. Calling this during
     * an established connection starts renegotiation. The new configuration
     * takes effect only after both peers agree.
     */
    LIBRTC_API void rtc_set_local_description(void *peer,
                                              RTCSessionDescription *desc,
                                              SetDescCallback callback,
                                              void *ctx);

    /**
     * Sets the remote peer's offer or answer as the remote description.
     *
     * The description specifies the remote media format. Calling this during
     * an established connection continues renegotiation. The new configuration
     * takes effect only after both peers agree.
     */
    LIBRTC_API void rtc_set_remote_description(void *peer,
                                               RTCSessionDescription *desc,
                                               SetDescCallback callback,
                                               void *ctx);

    /**
     * Completion callback for adding a track.
     */
    typedef void (*TrackAddCallback)(RTCTrackAddError error, void *ctx);

    // Completion callback for removing a track.
    typedef void (*TrackRemoveCallback)(RTCTrackRemoveError error, void *ctx);

    // Completion callback for installing a track frame sink.
    typedef void (*TrackSinkCallback)(RTCTrackSinkError error, void *ctx);

    /**
     * Adds a media track to the set of tracks sent to the other peer.
     *
     * `track` must remain valid until the callback is invoked. `stream_id` is
     * copied before this function returns.
     */
    LIBRTC_API void rtc_add_media_stream_track(void *rtc,
                                               MediaStreamTrack *track,
                                               const char *stream_id,
                                               TrackAddCallback callback,
                                               void *ctx);

    /**
     * Stops sending media from `track` without removing its sender.
     *
     * The call has no effect when the track is already stopped or is not in
     * the connection's sender list.
     */
    LIBRTC_API void rtc_remove_media_stream_track(void *rtc,
                                                  MediaStreamTrack *track,
                                                  TrackRemoveCallback callback,
                                                  void *ctx);

    /**
     * Sets the minimum/maximum bitrate and frame rate for an attached video
     * track.
     *
     * WebRTC may reduce both values further based on network feedback. Returns
     * false when the track is not a video track, is not attached, or the
     * sender rejects the parameters.
     */
    LIBRTC_API bool rtc_set_video_track_sender_params(void *rtc,
                                                       MediaStreamTrack *track,
                                                       uint32_t min_bitrate_bps,
                                                       uint32_t max_bitrate_bps,
                                                       double max_framerate);

    /**
     * Releases the native sender for teardown.
     *
     * This is synchronous. The WebRTC sender proxy must be destroyed on its
     * signaling thread before the peer connection is closed.
     */
    LIBRTC_API void rtc_detach_media_stream_track(void *rtc, MediaStreamTrack *track);

    /**
     * Completion callback for rtc_create_data_channel.
     *
     * Runs on a WebRTC-owned thread. On success the callback receives
     * ownership of `channel`. On failure `channel` is NULL.
     */
    typedef void (*DataChannelCallback)(RTCDataChannelCreateError error, RTCDataChannel *channel, void *ctx);

    /**
     * Creates a data channel linked with the remote peer.
     *
     * Any kind of application data may be sent on the channel. If this is the
     * first data channel on the connection, renegotiation starts.
     * `label` and `options->protocol` are copied before this function returns.
     */
    LIBRTC_API void rtc_create_data_channel(void *rtc,
                                            const char *label,
                                            DataChannelOptions *options,
                                            DataChannelCallback callback,
                                            void *ctx);

    /**
     * Installs the handler invoked for each received data-channel message.
     *
     * A previous handler is replaced. The callback runs on a WebRTC-owned
     * thread. Message bytes are borrowed for the callback and must be copied
     * before it returns.
     */
    LIBRTC_API void rtc_set_data_channel_msg_h(RTCDataChannel *channel,
                                               void (*handler)(void *ctx, uint8_t *buf, uint64_t size),
                                               void *ctx);

    // Removes the data-channel message handler. Later messages are ignored.
    LIBRTC_API void rtc_remove_data_channel_msg_h(RTCDataChannel *channel);

    /**
     * Sends `size` bytes from `buf` on an open data channel.
     *
     * librtc ignores the call unless the channel state is DataStateOpen.
     */
    LIBRTC_API void rtc_send_data_channel_msg(RTCDataChannel *channel, uint8_t *buf, int size);

    // Returns the current data-channel connection state.
    LIBRTC_API DataState rtc_get_data_channel_state(RTCDataChannel *channel);

    // Releases a data channel the caller owns.
    LIBRTC_API void rtc_free_data_channel(RTCDataChannel *channel);

    // Frees a frame wrapper delivered to a track sink callback.
    LIBRTC_API void rtc_free_video_frame(IVideoFrame *frame);

    // Frees a frame wrapper delivered to a track sink callback.
    LIBRTC_API void rtc_free_audio_frame(IAudioFrame *frame);

    // Releases a media track the caller owns.
    LIBRTC_API void rtc_free_media_stream_track(MediaStreamTrack *track);

    /**
     * Creates a local video track.
     *
     * `label` is borrowed until this function returns. The caller owns the
     * result and releases it with rtc_free_media_stream_track. Returns NULL
     * on failure.
     */
    LIBRTC_API MediaStreamTrack *rtc_create_video_track(const char *label);

    /**
     * Registers one video sink with a media track.
     *
     * Every registration is an independent WebRTC sink. The callback owns the
     * frame wrapper and must call rtc_free_video_frame before returning.
     * `on_complete` reports whether this registration was installed and may run
     * on a WebRTC-owned thread. `sink` is copied before this function returns.
     * Ownership of `sink->ctx` is transferred to the registration, including
     * when this function returns NULL and invokes `sink->destroy`.
     *
     * The returned handle is released with rtc_free_track_sink.
     */
    LIBRTC_API RTCTrackSinkRegistration *rtc_add_video_track_sink(MediaStreamTrack *track,
                                                                  const RTCVideoTrackSink *sink,
                                                                  TrackSinkCallback callback,
                                                                  void *callback_ctx);

    /**
     * Sends one frame on a locally created video track.
     *
     * `frame` is borrowed only for this call.
     */
    LIBRTC_API void rtc_add_video_track_frame(MediaStreamTrack *track, IVideoFrame *frame);

    /**
     * Sends one captured native frame without a CPU copy.
     *
     * librtc takes its own reference to `frame->object` and hands the texture
     * straight to the encoder, scaling and converting on the GPU. The caller may
     * release its reference as soon as this returns. Returns false when the
     * frame is unusable, for example a zero-sized texture or a mismatched
     * device.
     */
    LIBRTC_API bool rtc_add_video_track_native_frame(MediaStreamTrack *track, const RTCNativeVideoFrame *frame);

    // Takes another reference on a decoded native frame for the caller to keep.
    LIBRTC_API void rtc_retain_native_video_frame(RTCNativeVideoHandle *handle);

    // Releases one reference on a decoded native frame.
    LIBRTC_API void rtc_free_native_video_frame(RTCNativeVideoHandle *handle);

    /**
     * Returns the native storage of a hardware-backed frame.
     *
     * Returns NULL for planar frames or frames that were not decoded on the
     * GPU. The returned handle stays owned by `frame`; use
     * rtc_retain_native_video_frame to keep it longer.
     */
    LIBRTC_API RTCNativeVideoHandle *rtc_video_frame_native(IVideoFrame *frame);

    /**
     * Creates a local audio track.
     *
     * `label` is borrowed until this function returns. The caller owns the
     * result and releases it with rtc_free_media_stream_track. Returns NULL
     * on failure.
     */
    LIBRTC_API MediaStreamTrack *rtc_create_audio_track(const char *label);

    /**
     * Registers one audio sink with a media track.
     *
     * Every registration is an independent WebRTC sink. The callback owns the
     * frame wrapper and must call rtc_free_audio_frame before returning.
     * `on_complete` reports whether this registration was installed and may run
     * on a WebRTC-owned thread. `sink` is copied before this function returns.
     * Ownership of `sink->ctx` is transferred to the registration, including
     * when this function returns NULL and invokes `sink->destroy`.
     *
     * The returned handle is released with rtc_free_track_sink.
     */
    LIBRTC_API RTCTrackSinkRegistration *rtc_add_audio_track_sink(MediaStreamTrack *track,
                                                                  const RTCAudioTrackSink *sink,
                                                                  TrackSinkCallback callback,
                                                                  void *callback_ctx);

    // Stops and releases one media-track sink registration. Do not call this
    // from the registration's on_frame callback.
    LIBRTC_API void rtc_free_track_sink(RTCTrackSinkRegistration *registration);

    /**
     * Sends one PCM frame on a locally created audio track.
     *
     * `frame` is borrowed only for this call.
     */
    LIBRTC_API void rtc_add_audio_track_frame(MediaStreamTrack *track, IAudioFrame *frame);

#ifdef __cplusplus
}
#endif

#endif // LIBRTC_RTC_H
