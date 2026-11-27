#ifndef NICTUS_CONVERT_H
#define NICTUS_CONVERT_H

#include <stdint.h>

#ifdef __cplusplus
extern "C"
{
#endif

    // Opaque converter owned by Rust. The structure lives in shim.cpp so neither
    // Rust nor downstream C++ code depends on libplacebo's internal object layout.
    typedef struct plx_converter plx_converter;

    // Stable status values crossing the Rust/C++ ABI. Keep the numeric values in
    // sync with the status mapping in lib.rs.
    enum plx_status
    {
        PLX_OK = 0,
        PLX_INVALID_ARGUMENT = 1,
        PLX_LOG_FAILED = 2,
        PLX_D3D11_FAILED = 3,
        PLX_RENDERER_FAILED = 4,
        PLX_UNSUPPORTED_TEXTURE = 5,
        PLX_WRAP_SOURCE_FAILED = 6,
        PLX_WRAP_TARGET_FAILED = 7,
        PLX_RENDER_FAILED = 8,
    };

    // Creates a converter around an existing ID3D11Device. `device` is passed as
    // void* to keep this C ABI independent of the Windows headers. libplacebo takes
    // its own device reference. On success, `out_converter` receives an opaque
    // handle that must be released with plx_converter_destroy.
    int plx_converter_create(void *device, plx_converter **out_converter);

    // Releases every libplacebo object owned by the converter. Passing NULL is
    // allowed. No other call may use the converter concurrently with destruction.
    void plx_converter_destroy(plx_converter *converter);

    // Wraps two ID3D11Texture2D resources on the converter's device and renders the
    // source into the target. Target dimensions select the output scaling size;
    // target DXGI_FORMAT selects format conversion. Source and target must remain
    // valid and unmodified for the duration of this call.
    int plx_convert(plx_converter *converter, void *source, void *target);

    // Returns a process-lifetime static description for a plx_status value.
    const char *plx_status_string(int status);

    // Opaque FFmpeg audio converter owned by Rust.
    typedef struct NictusAudioConverter NictusAudioConverter;

    // Receives one fixed-size interleaved S16 chunk. Returning zero stops the
    // converter without treating it as an FFmpeg failure.
    typedef int (*NictusAudioFrameCallback)(void *ctx, const int16_t *samples, uint32_t frames, int64_t timestamp_us);

    // Input samples are interleaved FLT. Output is interleaved S16 with exactly
    // `frame_frames` PCM frames per callback.
    int audio_converter_create(int input_rate,
                               int input_channels,
                               int output_rate,
                               int output_channels,
                               int frame_frames,
                               NictusAudioConverter **out_converter);

    int audio_converter_process(NictusAudioConverter *converter,
                                const float *samples,
                                int input_frames,
                                int64_t timestamp_us,
                                NictusAudioFrameCallback callback,
                                void *ctx);

    void audio_converter_destroy(NictusAudioConverter *converter);

#ifdef __cplusplus
}
#endif

#endif
