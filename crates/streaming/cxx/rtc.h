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
#define LIBRTC_ABI_VERSION 17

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

        /**
         * Pacer burst interval in milliseconds. Zero keeps WebRTC's default.
         *
         * The pacer may send up to approximately one interval of media in a
         * burst. Shorter intervals reduce microbursts at the cost of finer
         * packet scheduling.
         */
        uint32_t pacer_burst_interval_ms;

        /**
         * Optional NUL-terminated WebRTC field trials string.
         *
         * The string is copied while rtc_create_peer_connection is executing.
         * Invalid field trials cause peer-connection creation to fail.
         */
        const char *field_trials;
    } RTCPeerConnectionConfigure;

    /**
     * Send-side bandwidth constraints.
     *
     * A negative value leaves that constraint unchanged. Values are bits per
     * second.
     */
    typedef struct
    {
        int32_t min_bitrate_bps;
        int32_t start_bitrate_bps;
        int32_t max_bitrate_bps;
    } RTCBitrateSettings;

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

    } RTCVideoFrameBufferType;

    // Which native storage a frame refers to.
    typedef enum
    {
        // Not a native frame. Planar buffers use this value.
        RTCNativeFrameKindNone = 0,

        // A Direct3D 11 texture, as produced by desktop capture.
        RTCNativeFrameKindD3D11Texture = 1,

    } RTCNativeFrameKind;

    /**
     * Keeps a pooled texture alive while WebRTC or a codec references it.
     *
     * `context` is an opaque Rust `Arc<ID3D11Texture2D>` token. `retain`
     * increments the strong count and `release` decrements it.
     */
    typedef struct
    {
        void *context;
        void (*retain)(void *context);
        void (*release)(void *context);
    } RTCVideoFrameLease;

    /**
     * A native frame backed by an `ID3D11Texture2D`.
     *
     * Rust describes the texture it already owns; librtc takes its own reference
     * and never reads the pixels. `device` and `object` are borrowed for the
     * call; every consumer retains `texture_lease` before keeping the frame.
     */
    typedef struct
    {
        // Native storage kind.
        RTCNativeFrameKind kind;

        // ID3D11Device that owns `object`. Required for D3D11 textures.
        void *device;

        // ID3D11Texture2D.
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

        // Pool lease shared by all consumers of this texture.
        RTCVideoFrameLease texture_lease;
    } RTCNativeVideoFrame;

    /**
     * A borrowed video frame view.
     *
     * The bridge accepts I420 and native D3D11 frames.
     *
     * For I420, strides are measured in bytes and `plane_count` must be three.
     * Native frames set `buffer_type` to RTCVideoFrameBufferTypeNative and use
     * `native_frame`.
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
         * Raw native frame view for codec bridges.
         *
         * Populated for D3D11 codec frames. Borrowed for the current call.
         */
        RTCNativeVideoFrame native_frame;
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

    /**
     * Status returned by every fallible bridge function.
     *
     * ICodecStatusOk is zero. Implementations must reject unknown status
     * values rather than treating them as success.
     */
    typedef int32_t ICodecStatus;
    enum
    {
        ICodecStatusOk = 0,
        ICodecStatusInvalidArgument = 1,
        ICodecStatusUnsupported = 2,
        ICodecStatusClosed = 3,
        ICodecStatusResourceExhausted = 4,
        ICodecStatusCallbackFailed = 5,
        ICodecStatusInternal = 6,
        ICodecStatusPending = 7,
    };

    /**
     * Stable codec identifiers used on the C ABI.
     *
     * These are bridge values, not Rust enum discriminants. The bridge maps
     * them to VideoCodecId and to the WebRTC SDP names "AV1" and "H264".
     */
    typedef int32_t ICodecVideoCodecId;
    enum
    {
        ICodecVideoCodecUnknown = 0,
        ICodecVideoCodecAV1 = 1,
        ICodecVideoCodecH264 = 2,
    };

    /** Frame classification used by codec::VideoFrameType. */
    typedef int32_t ICodecVideoFrameType;
    enum
    {
        ICodecVideoFrameTypeUnknown = 0,
        ICodecVideoFrameTypeKey = 1,
        ICodecVideoFrameTypeDelta = 2,
    };

    /** Media mode requested by WebRTC. */
    typedef int32_t ICodecVideoCodecMode;
    enum
    {
        ICodecVideoCodecModeUnknown = 0,
        ICodecVideoCodecModeRealtime = 1,
        ICodecVideoCodecModeScreenshare = 2,
    };

    /**
     * Minimal SDP format used by the factories.
     *
     * The current Rust contract carries only the selected codec. The C++
     * adapter creates webrtc::SdpVideoFormat from codec using:
     *
     *   ICodecVideoCodecAV1  -> "AV1"
     *   ICodecVideoCodecH264 -> "H264"
     *
     * Size: 4 bytes.
     */
    typedef struct ICodecSdpVideoFormat
    {
        ICodecVideoCodecId codec;
    } ICodecSdpVideoFormat;

    /**
     * Outcome of VideoEncoderFactory::query_codec_support.
     *
     * Size: 2 bytes.
     */
    typedef struct ICodecCodecSupport
    {
        uint8_t is_supported;
        uint8_t is_power_efficient;
    } ICodecCodecSupport;

    /**
     * Settings derived from WebRTC's webrtc::VideoCodec.
     *
     * Bitrates are bits per second. `mode` is ICodecVideoCodecMode.
     *
     * Windows x64 layout (natural alignment):
     *   offset  0: codec                 (int32)
     *   offset  4: width                 (uint16)
     *   offset  6: height                (uint16)
     *   offset  8: start_bitrate         (uint32)
     *   offset 12: max_bitrate           (uint32)
     *   offset 16: min_bitrate           (uint32)
     *   offset 20: max_framerate         (uint32)
     *   offset 24: active                (uint8)
     *   offset 25: reserved[7]
     *   offset 32: qp_max                (uint64)
     *   offset 40: mode                  (int32)
     *   offset 44: reserved2             (uint32)
     *   size: 48 bytes
     */
    typedef struct ICodecVideoCodecSettings
    {
        ICodecVideoCodecId codec;
        uint16_t width;
        uint16_t height;
        uint32_t start_bitrate;
        uint32_t max_bitrate;
        uint32_t min_bitrate;
        uint32_t max_framerate;
        uint8_t active;
        uint8_t reserved[7];
        uint64_t qp_max;
        ICodecVideoCodecMode mode;
        uint32_t reserved2;
    } ICodecVideoCodecSettings;

    /**
     * Compressed image passed to an encoder sink or decoder input.
     *
     * `data` is borrowed. It is valid only for the callback that receives an
     * instance, or for the duration of a decode call when supplied as input.
     *
     * Windows x64 layout:
     *   offset  0: data                  (const uint8_t*)
     *   offset  8: data_len              (size_t)
     *   offset 16: type                  (int32)
     *   offset 20: width                 (uint32)
     *   offset 24: height                (uint32)
     *   offset 28: rtp_timestamp         (uint32)
     *   offset 32: capture_timestamp_us  (int64)
     *   size: 40 bytes
     */
    typedef struct ICodecEncodedImage
    {
        const uint8_t *data;
        size_t data_len;
        ICodecVideoFrameType type;
        uint32_t width;
        uint32_t height;
        uint32_t rtp_timestamp;
        int64_t capture_timestamp_us;
    } ICodecEncodedImage;

    /** Maximum encoder implementation-name length. */
    enum
    {
        ICodecImplementationNameCapacity = 64,
    };

    /**
     * Encoder information returned to WebRTC.
     *
     * `implementation_name` is copied into this fixed-size, null-terminated
     * buffer.
     *
     * Size: 72 bytes on Windows x64.
     */
    typedef struct ICodecEncoderInfo
    {
        char implementation_name[ICodecImplementationNameCapacity];
        uint8_t is_hardware_accelerated;
        uint8_t supports_native_handle;
        uint8_t has_trusted_rate_controller;
        uint8_t reserved;
        uint32_t requested_resolution_alignment;
    } ICodecEncoderInfo;

    /**
     * Runtime rate-control update.
     *
     * Bitrates and bandwidth are bits per second. `fps` is frames per second.
     *
     * Size: 16 bytes.
     */
    typedef struct ICodecRateControlParameters
    {
        uint32_t target_bitrate;
        uint32_t bitrate;
        float fps;
        uint32_t bandwidth;
    } ICodecRateControlParameters;

    /**
     * Encoder initialization options.
     *
     * The Rust contract uses Option<u32> for the thread limit. Across the C ABI
     * it is represented by has_encoder_thread_limit:
     *
     *   0 -> encoder_thread_limit is ignored
     *   1 -> encoder_thread_limit contains the requested limit
     *
     * Size: 24 bytes on Windows x64.
     */
    typedef struct ICodecVideoEncoderOptions
    {
        uint32_t number_of_cores;
        uint8_t has_encoder_thread_limit;
        uint8_t reserved[3];
        uint32_t encoder_thread_limit;
        size_t max_payload_size;
    } ICodecVideoEncoderOptions;

    /**
     * Decoder settings and options.
     *
     * Size: 4 bytes.
     */
    typedef struct ICodecVideoDecoderSettings
    {
        ICodecVideoCodecId codec;
    } ICodecVideoDecoderSettings;

    /** Size: 16 bytes on Windows x64. */
    typedef struct ICodecVideoDecoderOptions
    {
        uint32_t number_of_cores;
        uint32_t reserved;
        size_t max_payload_size;
    } ICodecVideoDecoderOptions;

    /**
     * Caller-owned format buffer filled by a factory method.
     *
     * `items` and `capacity` are supplied by C++. Rust writes up to `capacity`
     * entries and stores the written count in `count`. No allocation ownership
     * crosses the ABI.
     */
    typedef struct ICodecVideoFormatList
    {
        ICodecSdpVideoFormat *items;
        size_t capacity;
        size_t count;
    } ICodecVideoFormatList;

    typedef struct ICodecVideoEncoderFactory ICodecVideoEncoderFactory;
    typedef struct ICodecVideoEncoder ICodecVideoEncoder;
    typedef struct ICodecVideoDecoderFactory ICodecVideoDecoderFactory;
    typedef struct ICodecVideoDecoder ICodecVideoDecoder;
    typedef struct ICodecVideoEncoderFactoryMethods ICodecVideoEncoderFactoryMethods;
    typedef struct ICodecVideoEncoderMethods ICodecVideoEncoderMethods;
    typedef struct ICodecVideoDecoderFactoryMethods ICodecVideoDecoderFactoryMethods;
    typedef struct ICodecVideoDecoderMethods ICodecVideoDecoderMethods;

    /** Encoder factory method table. */
    struct ICodecVideoEncoderFactoryMethods
    {
        ICodecStatus (*get_supported_formats)(ICodecVideoEncoderFactory *self, ICodecVideoFormatList *out_formats);
        ICodecStatus (*query_codec_support)(ICodecVideoEncoderFactory *self,
                                            const ICodecSdpVideoFormat *format,
                                            const char *scalability_mode,
                                            size_t scalability_mode_len,
                                            ICodecCodecSupport *out_support);
        ICodecStatus (*create)(ICodecVideoEncoderFactory *self,
                               const ICodecSdpVideoFormat *format,
                               ICodecVideoEncoder **out_encoder);
        void (*destroy)(ICodecVideoEncoderFactory *self);
    };

    /**
     * Encoder method table.
     *
     * `next_encoded_image` returns ICodecStatusPending when no packet is
     * available. `free_encoded_image` releases an image it returns.
     */
    struct ICodecVideoEncoderMethods
    {
        ICodecStatus (*get_encoder_info)(ICodecVideoEncoder *self, ICodecEncoderInfo *out_info);
        ICodecStatus (*init)(ICodecVideoEncoder *self,
                             const ICodecVideoCodecSettings *settings,
                             const ICodecVideoEncoderOptions *options);
        ICodecStatus (*encode)(ICodecVideoEncoder *self,
                               const IVideoFrame *frame,
                               const ICodecVideoFrameType *frame_types,
                               size_t frame_type_count);
        ICodecStatus (*next_encoded_image)(ICodecVideoEncoder *self, ICodecEncodedImage *out_image);
        void (*free_encoded_image)(ICodecEncodedImage *image);
        ICodecStatus (*set_rates)(ICodecVideoEncoder *self, const ICodecRateControlParameters *parameters);
        void (*release)(ICodecVideoEncoder *self);
        void (*destroy)(ICodecVideoEncoder *self);
    };

    /**
     * Decoder factory method table.
     */
    struct ICodecVideoDecoderFactoryMethods
    {
        ICodecStatus (*get_supported_formats)(ICodecVideoDecoderFactory *self, ICodecVideoFormatList *out_formats);
        ICodecStatus (*create)(ICodecVideoDecoderFactory *self,
                               const ICodecSdpVideoFormat *format,
                               ICodecVideoDecoder **out_decoder);
        void (*destroy)(ICodecVideoDecoderFactory *self);
    };

    /**
     * Decoder method table.
     *
     * `next_decoded_image` returns ICodecStatusPending when no frame is
     * available. `free_video_frame` releases a frame it returns.
     */
    struct ICodecVideoDecoderMethods
    {
        ICodecStatus (*init)(ICodecVideoDecoder *self,
                             const ICodecVideoDecoderSettings *settings,
                             const ICodecVideoDecoderOptions *options);
        ICodecStatus (*decode)(ICodecVideoDecoder *self,
                               const ICodecEncodedImage *input,
                               uint8_t missing_frames,
                               int64_t render_time_ms);
        ICodecStatus (*next_decoded_image)(ICodecVideoDecoder *self, IVideoFrame *out_frame);
        void (*free_video_frame)(IVideoFrame *frame);
        void (*release)(ICodecVideoDecoder *self);
        void (*destroy)(ICodecVideoDecoder *self);
    };

    /**
     * Interface header shared by every codec object.
     *
     * Rust allocates the concrete object and returns its address through an
     * existing bridge/setup API. C++ must never free these objects directly;
     * it calls the `destroy` entry in the method table.
     *
     * Windows x64 layout:
     *   offset 0: abi_version (uint32)
     *   offset 4: reserved    (uint32)
     *   offset 8: methods     (pointer)
     *   offset 16: context    (void*)
     *   size: 24 bytes
     */
    struct ICodecVideoEncoderFactory
    {
        uint32_t abi_version;
        uint32_t reserved;
        const ICodecVideoEncoderFactoryMethods *methods;
        void *context;
    };

    struct ICodecVideoEncoder
    {
        uint32_t abi_version;
        uint32_t reserved;
        const ICodecVideoEncoderMethods *methods;
        void *context;
    };

    struct ICodecVideoDecoderFactory
    {
        uint32_t abi_version;
        uint32_t reserved;
        const ICodecVideoDecoderFactoryMethods *methods;
        void *context;
    };

    struct ICodecVideoDecoder
    {
        uint32_t abi_version;
        uint32_t reserved;
        const ICodecVideoDecoderMethods *methods;
        void *context;
    };

    /**
     * Codec interfaces supplied by Rust to one peer connection.
     *
     * Ownership of every non-NULL interface transfers when the peer connection
     * creation function is called. librtc destroys each interface before
     * returning, including on failure.
     */
    typedef struct
    {
        // Must be sizeof(RTCVideoCodecImplementation).
        size_t size;

        // Optional outgoing video implementation. NULL leaves outgoing video
        // codecs unavailable.
        ICodecVideoEncoderFactory *encoder;

        // Optional incoming video implementation. NULL leaves incoming video
        // codecs unavailable.
        ICodecVideoDecoderFactory *decoder;
    } RTCVideoCodecImplementation;

    // Returns the ABI version of the loaded librtc library.
    LIBRTC_API uint32_t rtc_get_abi_version(void);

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
     * Creates a peer connection using codec interfaces supplied by Rust.
     *
     * The factory interfaces replace the compiled-in video encoder/decoder
     * implementations. Every non-NULL interface must be uniquely owned by the
     * caller. Ownership transfers when this function is called, including when
     * creation fails; librtc destroys each supplied interface before
     * returning. The caller must not use or destroy it afterwards.
     */
    LIBRTC_API void *rtc_create_peer_connection_with_codecs(const RTCPeerConnectionConfigure *config,
                                                            const RTCVideoCodecImplementation *codecs,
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
     * Updates WebRTC's send-side bandwidth constraints.
     *
     * The start rate is both an initial bandwidth-estimator prior and the
     * initial encoder rate. Returns false when the connection is closed or
     * WebRTC rejects the constraints.
     */
    LIBRTC_API bool rtc_set_peer_connection_bitrate(void *rtc, RTCBitrateSettings settings);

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
     * `frame` and its native texture lease are borrowed only for this call.
     * Returns false when the frame or lease is invalid.
     */
    LIBRTC_API bool rtc_add_video_track_frame(MediaStreamTrack *track, const IVideoFrame *frame);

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
