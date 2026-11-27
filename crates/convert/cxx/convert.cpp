#include "convert.h"

#include <algorithm>
#include <cstdlib>
#include <new>
#include <vector>

extern "C"
{
#include <libavutil/audio_fifo.h>
#include <libavutil/channel_layout.h>
#include <libavutil/mathematics.h>
#include <libavutil/samplefmt.h>
#include <libswresample/swresample.h>
}

#include <libplacebo/colorspace.h>
#include <libplacebo/d3d11.h>
#include <libplacebo/log.h>
#include <libplacebo/renderer.h>

// Owns the libplacebo objects required for repeated GPU conversions:
//
// - `log` receives libplacebo diagnostics.
// - `d3d11` owns the pl_gpu wrapper around the caller's ID3D11Device.
// - `renderer` owns shader and intermediate-resource caches.
//
// The objects are long-lived so texture conversion does not recreate the
// renderer or compile shaders for every frame.
struct plx_converter
{
    pl_log log;
    pl_d3d11 d3d11;
    pl_renderer renderer;
};

// Returns whether this bridge can wrap the format as a four-component RGB
// plane. Both formats have the same semantic component mapping; libplacebo's
// sampled format metadata handles the physical BGRA versus RGBA byte order.
static bool is_rgb(DXGI_FORMAT format)
{
    return format == DXGI_FORMAT_B8G8R8A8_UNORM || format == DXGI_FORMAT_R8G8B8A8_UNORM;
}

// Wraps one view of an existing D3D11 texture as a libplacebo texture.
//
// Passing DXGI_FORMAT_UNKNOWN with zero dimensions asks libplacebo to infer the
// complete texture metadata. NV12 is handled separately below because each
// plane needs a typed shader view over the same video resource.
static pl_tex wrap_texture(pl_gpu gpu, ID3D11Texture2D *texture, DXGI_FORMAT format, int width, int height)
{
    struct pl_d3d11_wrap_params params = {};
    params.tex = reinterpret_cast<ID3D11Resource *>(texture);
    params.array_slice = 0;
    params.fmt = format;
    params.w = width;
    params.h = height;
    return pl_d3d11_wrap(gpu, &params);
}

// Describes a single-plane RGBA/BGRA image to libplacebo.
//
// Component mapping is {0, 1, 2, 3} in both directions because it describes the
// semantic components R/G/B/A, not their storage order. The source capture
// surface is sRGB, full-range RGB. The same metadata is used for RGB targets so
// libplacebo performs color conversion only when the target is YCbCr.
static void set_rgb_frame(struct pl_frame *frame, pl_tex texture, int width, int height)
{
    frame->num_planes = 1;
    frame->planes[0].texture = texture;
    frame->planes[0].components = 4;
    frame->planes[0].component_mapping[0] = 0;
    frame->planes[0].component_mapping[1] = 1;
    frame->planes[0].component_mapping[2] = 2;
    frame->planes[0].component_mapping[3] = 3;
    frame->repr.sys = PL_COLOR_SYSTEM_RGB;
    frame->repr.levels = PL_COLOR_LEVELS_FULL;
    frame->color = pl_color_space_srgb;
    frame->crop.x0 = 0;
    frame->crop.y0 = 0;
    frame->crop.x1 = width;
    frame->crop.y1 = height;
}

// Describes an NV12 target as separate luma and interleaved-chroma planes.
//
// NV12 stores 4:2:0 BT.709 limited-range video. The luma view exposes R8 and the
// chroma view exposes R8G8. PL_CHROMA_LEFT is the chroma location used by
// H.264/HEVC and avoids shifting colour relative to NVENC's interpretation.
static void set_nv12_target(struct pl_frame *frame, pl_tex y_texture, pl_tex uv_texture, int width, int height)
{
    frame->num_planes = 2;
    frame->planes[0].texture = y_texture;
    frame->planes[0].components = 1;
    frame->planes[0].component_mapping[0] = 0;
    frame->planes[1].texture = uv_texture;
    frame->planes[1].components = 2;
    // libplacebo's encoded YCbCr vector is ordered as Y, Cr, Cb here.
    // DXGI NV12 exposes the interleaved chroma view as U/Cb, V/Cr.
    frame->planes[1].component_mapping[0] = 2;
    frame->planes[1].component_mapping[1] = 1;
    pl_frame_set_chroma_location(frame, PL_CHROMA_LEFT);
    frame->repr.sys = PL_COLOR_SYSTEM_BT_709;
    frame->repr.levels = PL_COLOR_LEVELS_LIMITED;
    frame->color = pl_color_space_bt709;
    frame->crop.x0 = 0;
    frame->crop.y0 = 0;
    frame->crop.x1 = width;
    frame->crop.y1 = height;
}

// Creates the reusable conversion objects on the caller's D3D11 device.
//
// The existing device is required because D3D11 resources cannot be wrapped by
// a pl_gpu created from a different device. Software fallback is disabled so a
// conversion failure never silently moves the video path to WARP.
//
// Failure cleanup relies on plx_converter_destroy being safe while only a prefix
// of the objects has been initialized.
extern "C" int plx_converter_create(void *device, plx_converter **out_converter)
{
    if (!device || !out_converter)
    {
        return PLX_INVALID_ARGUMENT;
    }

    *out_converter = nullptr;
    auto *converter = static_cast<plx_converter *>(std::calloc(1, sizeof(plx_converter)));
    if (!converter)
    {
        return PLX_INVALID_ARGUMENT;
    }

    struct pl_log_params log_params = pl_log_default_params;
    log_params.log_level = PL_LOG_WARN;
    converter->log = pl_log_create(PL_API_VER, &log_params);
    if (!converter->log)
    {
        plx_converter_destroy(converter);
        return PLX_LOG_FAILED;
    }

    struct pl_d3d11_params d3d11_params = pl_d3d11_default_params;
    d3d11_params.device = static_cast<ID3D11Device *>(device);
    d3d11_params.allow_software = false;
    d3d11_params.force_software = false;
    converter->d3d11 = pl_d3d11_create(converter->log, &d3d11_params);
    if (!converter->d3d11 || !converter->d3d11->gpu)
    {
        plx_converter_destroy(converter);
        return PLX_D3D11_FAILED;
    }

    converter->renderer = pl_renderer_create(converter->log, converter->d3d11->gpu);
    if (!converter->renderer)
    {
        plx_converter_destroy(converter);
        return PLX_RENDERER_FAILED;
    }

    *out_converter = converter;
    return PLX_OK;
}

// Destroys the renderer before the GPU and the GPU before the log. This order is
// required because renderer caches reference the pl_gpu and every libplacebo
// object may emit diagnostics through the log while being released.
extern "C" void plx_converter_destroy(plx_converter *converter)
{
    if (!converter)
    {
        return;
    }

    if (converter->renderer)
    {
        pl_renderer_destroy(&converter->renderer);
    }
    if (converter->d3d11)
    {
        pl_d3d11_destroy(&converter->d3d11);
    }
    if (converter->log)
    {
        pl_log_destroy(&converter->log);
    }
    std::free(converter);
}

// Performs one GPU-only scale and format conversion.
//
// Both textures must be single-mip, single-sample, D3D11_USAGE_DEFAULT
// resources created by the converter's device. The source needs
// D3D11_BIND_SHADER_RESOURCE. RGB and NV12 targets need
// D3D11_BIND_RENDER_TARGET so libplacebo can render directly into the supplied
// resource.
//
// Each texture is wrapped only for this call and released afterwards. The
// underlying D3D11 resources are owned by the caller. No CPU transfer occurs.
extern "C" int plx_convert(plx_converter *converter, void *source, void *target)
{
    if (!converter || !source || !target)
    {
        return PLX_INVALID_ARGUMENT;
    }

    auto *source_texture = static_cast<ID3D11Texture2D *>(source);
    auto *target_texture = static_cast<ID3D11Texture2D *>(target);
    D3D11_TEXTURE2D_DESC source_desc = {};
    D3D11_TEXTURE2D_DESC target_desc = {};
    source_texture->GetDesc(&source_desc);
    target_texture->GetDesc(&target_desc);

    // Reject unsupported resources up front. This prevents libplacebo from
    // creating partially initialized wrappers and gives Rust a deterministic
    // error instead of a driver-specific rendering failure.
    if (source_desc.Width == 0 || source_desc.Height == 0 || target_desc.Width == 0 || target_desc.Height == 0 ||
        source_desc.MipLevels != 1 || target_desc.MipLevels != 1 || source_desc.SampleDesc.Count != 1 ||
        target_desc.SampleDesc.Count != 1 || source_desc.Usage != D3D11_USAGE_DEFAULT ||
        target_desc.Usage != D3D11_USAGE_DEFAULT || !is_rgb(source_desc.Format))
    {
        return PLX_UNSUPPORTED_TEXTURE;
    }

    pl_gpu gpu = converter->d3d11->gpu;
    pl_tex source_plane = wrap_texture(gpu, source_texture, DXGI_FORMAT_UNKNOWN, 0, 0);
    if (!source_plane)
    {
        return PLX_WRAP_SOURCE_FAILED;
    }

    // Keep all wrappers in one scope so every error path releases whatever was
    // created. libplacebo takes references to the D3D11 resources through these
    // wrappers; leaking them would also keep the capture resources alive.
    pl_tex target_y = nullptr;
    pl_tex target_uv = nullptr;
    pl_tex target_rgb = nullptr;
    struct pl_frame source_frame = {};
    struct pl_frame target_frame = {};

    set_rgb_frame(&source_frame, source_plane, source_desc.Width, source_desc.Height);

    if (is_rgb(target_desc.Format))
    {
        // A regular RGB target is a single renderable texture.
        target_rgb = wrap_texture(gpu, target_texture, DXGI_FORMAT_UNKNOWN, 0, 0);
        if (!target_rgb)
        {
            pl_tex_destroy(gpu, &source_plane);
            return PLX_WRAP_TARGET_FAILED;
        }
        set_rgb_frame(&target_frame, target_rgb, target_desc.Width, target_desc.Height);
    }
    else if (target_desc.Format == DXGI_FORMAT_NV12)
    {
        // NV12 has no independent plane resources. Wrap the same video texture
        // twice using two typed shader views for the Y and interleaved UV data.
        if ((target_desc.Width & 1) || (target_desc.Height & 1))
        {
            pl_tex_destroy(gpu, &source_plane);
            return PLX_UNSUPPORTED_TEXTURE;
        }

        target_y = wrap_texture(gpu, target_texture, DXGI_FORMAT_R8_UNORM, target_desc.Width, target_desc.Height);
        target_uv =
            wrap_texture(gpu, target_texture, DXGI_FORMAT_R8G8_UNORM, target_desc.Width / 2, target_desc.Height / 2);
        if (!target_y || !target_uv)
        {
            if (target_y)
            {
                pl_tex_destroy(gpu, &target_y);
            }
            if (target_uv)
            {
                pl_tex_destroy(gpu, &target_uv);
            }
            pl_tex_destroy(gpu, &source_plane);
            return PLX_WRAP_TARGET_FAILED;
        }
        set_nv12_target(&target_frame, target_y, target_uv, target_desc.Width, target_desc.Height);
    }
    else
    {
        pl_tex_destroy(gpu, &source_plane);
        return PLX_UNSUPPORTED_TEXTURE;
    }

    // `pl_render_fast_params` favors a low-latency path over advanced scaling,
    // debanding and tone-mapping. Scaling is still performed by the GPU shader
    // pipeline and the target crop maps the complete source frame into the
    // complete target frame, which is the stretching behavior needed by RTC.
    bool rendered = pl_render_image(converter->renderer, &source_frame, &target_frame, &pl_render_fast_params);

    // The render call records all work on the D3D11 immediate context, so the
    // transient views can be released immediately after it returns.
    if (target_rgb)
    {
        pl_tex_destroy(gpu, &target_rgb);
    }
    if (target_y)
    {
        pl_tex_destroy(gpu, &target_y);
    }
    if (target_uv)
    {
        pl_tex_destroy(gpu, &target_uv);
    }
    pl_tex_destroy(gpu, &source_plane);

    return rendered ? PLX_OK : PLX_RENDER_FAILED;
}

// Maps internal failures to static messages. The returned pointers remain valid
// for the process lifetime, so Rust can safely borrow them until the callback
// returns.
extern "C" const char *plx_status_string(int status)
{
    switch (status)
    {
    case PLX_OK:
        return "success";
    case PLX_INVALID_ARGUMENT:
        return "invalid argument";
    case PLX_LOG_FAILED:
        return "failed to create libplacebo log";
    case PLX_D3D11_FAILED:
        return "failed to create libplacebo D3D11 context";
    case PLX_RENDERER_FAILED:
        return "failed to create libplacebo renderer";
    case PLX_UNSUPPORTED_TEXTURE:
        return "unsupported texture format or texture flags";
    case PLX_WRAP_SOURCE_FAILED:
        return "failed to wrap source texture";
    case PLX_WRAP_TARGET_FAILED:
        return "failed to wrap target texture";
    case PLX_RENDER_FAILED:
        return "libplacebo render failed";
    default:
        return "unknown libplacebo error";
    }
}

// Owns the state required to convert arbitrary interleaved float audio into
// fixed-size interleaved S16 chunks. SwrContext handles sample-rate and channel
// conversion, while AVAudioFifo absorbs variable callback sizes from WASAPI.
struct NictusAudioConverter
{
    SwrContext *swr = nullptr;
    AVAudioFifo *fifo = nullptr;
    int input_rate = 0;
    int output_rate = 0;
    int output_channels = 0;
    int frame_frames = 0;
    bool timestamp_initialized = false;
    int64_t next_timestamp_us = 0;
    std::vector<int16_t> converted;
    std::vector<int16_t> frame;
};

namespace
{
constexpr int kAudioOk = 0;
constexpr int kAudioStopped = 1;
constexpr int kAudioInvalid = -1;
constexpr int kAudioResample = -2;

// Converts a PCM frame count to microseconds without floating-point rounding.
int64_t frames_to_us(int frames, int sample_rate)
{
    return av_rescale_q(frames, AVRational{1, sample_rate}, AVRational{1, 1000000});
}
} // namespace

extern "C" int audio_converter_create(int input_rate,
                                      int input_channels,
                                      int output_rate,
                                      int output_channels,
                                      int frame_frames,
                                      NictusAudioConverter **out_converter)
{
    if (!out_converter || input_rate <= 0 || input_channels <= 0 || output_rate <= 0 || output_channels <= 0 ||
        frame_frames <= 0)
    {
        return kAudioInvalid;
    }

    *out_converter = nullptr;
    auto *converter = new (std::nothrow) NictusAudioConverter();
    if (!converter)
    {
        return kAudioInvalid;
    }

    converter->input_rate = input_rate;
    converter->output_rate = output_rate;
    converter->output_channels = output_channels;
    converter->frame_frames = frame_frames;

    AVChannelLayout input_layout{};
    AVChannelLayout output_layout{};
    av_channel_layout_default(&input_layout, input_channels);
    av_channel_layout_default(&output_layout, output_channels);

    const int create_result = swr_alloc_set_opts2(&converter->swr,
                                                  &output_layout,
                                                  AV_SAMPLE_FMT_S16,
                                                  output_rate,
                                                  &input_layout,
                                                  AV_SAMPLE_FMT_FLT,
                                                  input_rate,
                                                  0,
                                                  nullptr);
    av_channel_layout_uninit(&input_layout);
    av_channel_layout_uninit(&output_layout);
    if (create_result < 0 || !converter->swr || swr_init(converter->swr) < 0)
    {
        audio_converter_destroy(converter);
        return kAudioResample;
    }

    converter->fifo = av_audio_fifo_alloc(AV_SAMPLE_FMT_S16, output_channels, frame_frames * 4);
    if (!converter->fifo)
    {
        audio_converter_destroy(converter);
        return kAudioResample;
    }

    converter->frame.resize(static_cast<size_t>(frame_frames) * output_channels);
    *out_converter = converter;
    return kAudioOk;
}

extern "C" int audio_converter_process(NictusAudioConverter *converter,
                                       const float *samples,
                                       int input_frames,
                                       int64_t timestamp_us,
                                       NictusAudioFrameCallback callback,
                                       void *ctx)
{
    if (!converter || !samples || input_frames < 0 || !callback)
    {
        return kAudioInvalid;
    }
    if (!input_frames)
    {
        return kAudioOk;
    }

    const int64_t delay = swr_get_delay(converter->swr, converter->input_rate);
    const int max_output_frames = static_cast<int>(
        av_rescale_rnd(delay + input_frames, converter->output_rate, converter->input_rate, AV_ROUND_UP));
    if (max_output_frames <= 0)
    {
        return kAudioResample;
    }

    converter->converted.resize(static_cast<size_t>(max_output_frames) * converter->output_channels);
    uint8_t *output_data[1] = {
        reinterpret_cast<uint8_t *>(converter->converted.data()),
    };
    const uint8_t *input_data[1] = {
        reinterpret_cast<const uint8_t *>(samples),
    };
    const int output_frames = swr_convert(converter->swr, output_data, max_output_frames, input_data, input_frames);
    if (output_frames < 0)
    {
        return kAudioResample;
    }
    if (output_frames > 0)
    {
        void *write_data[1] = {
            converter->converted.data(),
        };
        if (av_audio_fifo_write(converter->fifo, write_data, output_frames) < 0)
        {
            return kAudioResample;
        }
    }

    if (!converter->timestamp_initialized)
    {
        converter->next_timestamp_us =
            std::max<int64_t>(0, timestamp_us - frames_to_us(input_frames, converter->input_rate));
        converter->timestamp_initialized = true;
    }

    const int64_t frame_duration_us = frames_to_us(converter->frame_frames, converter->output_rate);
    while (av_audio_fifo_size(converter->fifo) >= converter->frame_frames)
    {
        void *read_data[1] = {
            converter->frame.data(),
        };
        if (av_audio_fifo_read(converter->fifo, read_data, converter->frame_frames) < converter->frame_frames)
        {
            return kAudioResample;
        }

        if (!callback(ctx,
                      converter->frame.data(),
                      static_cast<uint32_t>(converter->frame_frames),
                      converter->next_timestamp_us))
        {
            return kAudioStopped;
        }

        converter->next_timestamp_us += frame_duration_us;
    }

    return kAudioOk;
}

extern "C" void audio_converter_destroy(NictusAudioConverter *converter)
{
    if (!converter)
    {
        return;
    }

    if (converter->fifo)
    {
        av_audio_fifo_free(converter->fifo);
    }
    if (converter->swr)
    {
        swr_free(&converter->swr);
    }

    delete converter;
}
