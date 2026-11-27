//
//  codec.h
//  rtc
//
//  The video codec catalog. Maps the codec identities librtc exposes over the C
//  ABI onto the WebRTC SDP formats and FFmpeg backends actually available in
//  this build.
//

#ifndef LIBRTC_CODEC_H
#define LIBRTC_CODEC_H
#pragma once

#include "rtc.h"

#include <optional>

namespace librtc
{

// One codec this build knows about.
struct VideoCodecEntry
{
    // Identity reported through the C ABI.
    RTCVideoCodecType type = RTCVideoCodecTypeGeneric;

    // SDP format name WebRTC uses, for example "AV1" or "H264".
    const char *sdp_name = nullptr;

    // FFmpeg encoder names, hardware first. Empty when no encoder exists.
    const char *const *encoders = nullptr;

    // Number of entries in `encoders`.
    size_t encoder_count = 0;

    // FFmpeg decoder names, hardware first. Empty when no decoder exists.
    const char *const *decoders = nullptr;

    // Number of entries in `decoders`.
    size_t decoder_count = 0;

    // Whether an encoder backend for this codec exists in this build.
    bool encoder_available = false;

    // Whether a decoder backend for this codec exists in this build.
    bool decoder_available = false;

    // Whether the chosen encoder backend is hardware accelerated.
    bool encoder_hardware = false;

    // Whether the chosen decoder backend is hardware accelerated.
    bool decoder_hardware = false;
};

// Looks up a codec by identity. Returns nullopt for RTCVideoCodecTypeGeneric and
// for codecs this build does not know about.
std::optional<VideoCodecEntry> find_codec(RTCVideoCodecType type);

// Returns the codec list with availability probed from the compiled-in
// backends. Only codecs with at least one usable direction are included. The
// returned storage is static and valid for the process lifetime.
const RTCVideoCodecInfo *available_codecs(size_t *count);

// Resolves the encoder codec: an explicit selection wins, otherwise the first
// codec with an available encoder is used. Returns nullopt when the requested
// codec has no encoder, or when nothing is available.
std::optional<VideoCodecEntry> resolve_encoder(RTCVideoCodecType requested);

// Resolves the decoder codec under the same rules as resolve_encoder.
std::optional<VideoCodecEntry> resolve_decoder(RTCVideoCodecType requested);

} // namespace librtc

#endif // LIBRTC_CODEC_H
