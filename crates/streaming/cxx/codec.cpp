//
//  codec.cpp
//  rtc
//

#include "codec.h"

extern "C"
{
#include <libavcodec/avcodec.h>
}

#include <array>
#include <string>

namespace librtc
{
namespace
{

// Encoder names in preference order, hardware first.
constexpr const char *kAv1Encoders[] = {"av1_nvenc"};
constexpr const char *kH264Encoders[] = {"h264_nvenc"};

// Decoder names in preference order, hardware first.
constexpr const char *kAv1Decoders[] = {"av1_cuvid"};
constexpr const char *kH264Decoders[] = {"h264_cuvid"};

// Every codec this build can reason about. Availability is filled in by probe().
struct CodecDefinition
{
    RTCVideoCodecType type;
    const char *sdp_name;
    const char *const *encoders;
    size_t encoder_count;
    const char *const *decoders;
    size_t decoder_count;
};

constexpr std::array<CodecDefinition, 2> kCodecs = {{
    {
        RTCVideoCodecTypeAV1,
        "AV1",
        kAv1Encoders,
        std::size(kAv1Encoders),
        kAv1Decoders,
        std::size(kAv1Decoders),
    },
    {
        RTCVideoCodecTypeH264,
        "H264",
        kH264Encoders,
        std::size(kH264Encoders),
        kH264Decoders,
        std::size(kH264Decoders),
    },
}};

bool name_is_hardware(const char *name)
{
    if (!name)
    {
        return false;
    }

    const std::string value(name);
    return value.find("nvenc") != std::string::npos || value.find("cuvid") != std::string::npos ||
           value.find("qsv") != std::string::npos || value.find("amf") != std::string::npos;
}

// Returns the first name FFmpeg resolves, or nullptr when none is present.
const char *first_available(const char *const *names, size_t count, bool encoder)
{
    for (size_t i = 0; i < count; ++i)
    {
        const char *name = names[i];
        if (!name)
        {
            continue;
        }

        const AVCodec *codec = encoder ? avcodec_find_encoder_by_name(name) : avcodec_find_decoder_by_name(name);
        if (codec)
        {
            return name;
        }
    }

    return nullptr;
}

// The probed result, computed once. The backend set cannot change at runtime.
struct ProbedCatalog
{
    // Entries that survived probing, in table order.
    std::array<VideoCodecEntry, kCodecs.size()> entries{};

    // Number of valid entries in `entries`.
    size_t count = 0;

    // C view returned to callers through the ABI, parallel to `entries`.
    std::array<RTCVideoCodecInfo, kCodecs.size()> view{};
};

const ProbedCatalog &probe()
{
    static const ProbedCatalog probed = []
    {
        ProbedCatalog result;

        for (const CodecDefinition &definition : kCodecs)
        {
            const char *encoder = first_available(definition.encoders, definition.encoder_count, true);
            const char *decoder = first_available(definition.decoders, definition.decoder_count, false);
            if (!encoder && !decoder)
            {
                continue;
            }

            VideoCodecEntry &entry = result.entries[result.count];
            entry.type = definition.type;
            entry.sdp_name = definition.sdp_name;
            entry.encoders = definition.encoders;
            entry.encoder_count = definition.encoder_count;
            entry.decoders = definition.decoders;
            entry.decoder_count = definition.decoder_count;
            entry.encoder_available = encoder != nullptr;
            entry.decoder_available = decoder != nullptr;
            entry.encoder_hardware = name_is_hardware(encoder);
            entry.decoder_hardware = name_is_hardware(decoder);

            RTCVideoCodecInfo &view = result.view[result.count];
            view.type = definition.type;
            view.sdp_name = definition.sdp_name;
            view.encoder_available = entry.encoder_available;
            view.decoder_available = entry.decoder_available;
            view.encoder_hardware = entry.encoder_hardware;
            view.decoder_hardware = entry.decoder_hardware;

            ++result.count;
        }

        return result;
    }();

    return probed;
}

std::optional<VideoCodecEntry> resolve(RTCVideoCodecType requested, bool encoder)
{
    const ProbedCatalog &probed = probe();

    // RTCVideoCodecTypeGeneric means "no preference", not "no codec".
    if (requested != RTCVideoCodecTypeGeneric)
    {
        for (size_t i = 0; i < probed.count; ++i)
        {
            const VideoCodecEntry &entry = probed.entries[i];
            const bool usable = encoder ? entry.encoder_available : entry.decoder_available;
            if (entry.type == requested && usable)
            {
                return entry;
            }
        }

        return std::nullopt;
    }

    for (size_t i = 0; i < probed.count; ++i)
    {
        const VideoCodecEntry &entry = probed.entries[i];
        const bool usable = encoder ? entry.encoder_available : entry.decoder_available;
        if (usable)
        {
            return entry;
        }
    }

    return std::nullopt;
}

} // namespace

std::optional<VideoCodecEntry> find_codec(RTCVideoCodecType type)
{
    for (const CodecDefinition &definition : kCodecs)
    {
        if (definition.type != type)
        {
            continue;
        }

        VideoCodecEntry entry;
        entry.type = definition.type;
        entry.sdp_name = definition.sdp_name;
        entry.encoders = definition.encoders;
        entry.encoder_count = definition.encoder_count;
        entry.decoders = definition.decoders;
        entry.decoder_count = definition.decoder_count;
        entry.encoder_available = first_available(definition.encoders, definition.encoder_count, true) != nullptr;
        entry.decoder_available = first_available(definition.decoders, definition.decoder_count, false) != nullptr;
        entry.encoder_hardware = name_is_hardware(first_available(definition.encoders, definition.encoder_count, true));
        entry.decoder_hardware =
            name_is_hardware(first_available(definition.decoders, definition.decoder_count, false));
        return entry;
    }

    return std::nullopt;
}

const RTCVideoCodecInfo *available_codecs(size_t *count)
{
    if (!count)
    {
        return nullptr;
    }

    const ProbedCatalog &probed = probe();
    *count = probed.count;
    return probed.count ? probed.view.data() : nullptr;
}

std::optional<VideoCodecEntry> resolve_encoder(RTCVideoCodecType requested)
{
    return resolve(requested, true);
}

std::optional<VideoCodecEntry> resolve_decoder(RTCVideoCodecType requested)
{
    return resolve(requested, false);
}

} // namespace librtc

const RTCVideoCodecInfo *rtc_get_video_codecs(size_t *count)
{
    if (!count)
    {
        return nullptr;
    }

    return librtc::available_codecs(count);
}
