cmake_minimum_required(VERSION 3.20)
project(nictus_ide LANGUAGES C CXX)

# This file exists for IDE indexing only. Runtime artifacts are built by
# build.js and Cargo/cc, not by this CMake project.

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)
set(CMAKE_EXPORT_COMPILE_COMMANDS ON)
set_property(GLOBAL PROPERTY USE_FOLDERS ON)

set(FFMPEG_DIR
    "$ENV{FFMPEG_DIR}"
    CACHE PATH "Prepared FFmpeg installation")
set(WEBRTC_SRC
    "$ENV{WEBRTC_SRC}"
    CACHE PATH "Prepared WebRTC source tree")
set(LIBPLACEBO_DIR
    "$ENV{LIBPLACEBO_DIR}"
    CACHE PATH "Prepared libplacebo installation")

if (NOT FFMPEG_DIR)
    set(FFMPEG_DIR "${CMAKE_CURRENT_SOURCE_DIR}/third_party/ffmpeg")
endif()

if (NOT WEBRTC_SRC)
    set(WEBRTC_SRC "${CMAKE_CURRENT_SOURCE_DIR}/third_party/webrtc/src")
endif()

if (NOT LIBPLACEBO_DIR)
    set(LIBPLACEBO_DIR "${CMAKE_CURRENT_SOURCE_DIR}/third_party/libplacebo-install")
endif()

function(report_missing_dependency path description)
    if (NOT EXISTS "${path}")
        message(WARNING
                "${description} is not available at ${path}. "
                "Run `node build.js setup` before building the IDE target.")
    endif()
endfunction()

report_missing_dependency("${FFMPEG_DIR}/include/libavcodec/avcodec.h" "FFmpeg")
report_missing_dependency("${WEBRTC_SRC}/out/Release/obj/webrtc.lib" "WebRTC")
report_missing_dependency("${LIBPLACEBO_DIR}/include/libplacebo/colorspace.h" "libplacebo")

# ===========================================================================
# Streaming
# ===========================================================================

file(GLOB_RECURSE STREAMING_SOURCES CONFIGURE_DEPENDS
    "${CMAKE_CURRENT_SOURCE_DIR}/crates/streaming/cxx/*.cpp"
    "${CMAKE_CURRENT_SOURCE_DIR}/crates/streaming/cxx/*.h")

add_library(nictus_streaming_ide STATIC EXCLUDE_FROM_ALL ${STREAMING_SOURCES})

target_include_directories(nictus_streaming_ide PRIVATE
    "${CMAKE_CURRENT_SOURCE_DIR}/crates/streaming/cxx"
    "${WEBRTC_SRC}"
    "${WEBRTC_SRC}/out/Release/gen"
    "${WEBRTC_SRC}/third_party/abseil-cpp"
    "${WEBRTC_SRC}/third_party/libyuv/include"
    "${FFMPEG_DIR}/include")

target_compile_definitions(nictus_streaming_ide PRIVATE
    LIBRTC_STATIC
    NDEBUG
    DYNAMIC_ANNOTATIONS_ENABLED=0
    _CONSOLE
    USE_AURA=1
    _HAS_EXCEPTIONS=0
    __STD_C
    _CRT_RAND_S
    _CRT_SECURE_NO_DEPRECATE
    _SCL_SECURE_NO_DEPRECATE
    _ATL_NO_OPENGL
    _WINDOWS
    CERT_CHAIN_PARA_HAS_EXTRA_FIELDS
    PSAPI_VERSION=2
    WIN32
    _SECURE_ATL
    __WRL_NO_DEFAULT_LIB__
    WINAPI_FAMILY=WINAPI_FAMILY_DESKTOP_APP
    WIN10=_WIN32_WINNT_WIN10
    WIN32_LEAN_AND_MEAN
    NOMINMAX
    _UNICODE
    UNICODE
    NTDDI_VERSION=NTDDI_WIN10_RS2
    _WIN32_WINNT=0x0A00
    WINVER=0x0A00
    NVALGRIND
    WEBRTC_ENABLE_PROTOBUF=1
    WEBRTC_INCLUDE_INTERNAL_AUDIO_DEVICE
    RTC_ENABLE_VP9
    WEBRTC_HAVE_SCTP
    WEBRTC_LIBRARY_IMPL
    WEBRTC_NON_STATIC_TRACE_EVENT_HANDLERS=0
    WEBRTC_WIN
    ABSL_ALLOCATOR_NOTHROW=1
    _HAS_ITERATOR_DEBUGGING=0)

target_link_directories(nictus_streaming_ide PRIVATE
    "${WEBRTC_SRC}/out/Release/obj"
    "${FFMPEG_DIR}/lib")

target_link_libraries(nictus_streaming_ide PRIVATE
    webrtc
    avcodec
    avutil
    d3d11
    dxgi
    winmm
    secur32
    msdmo
    dmoguids
    wmcodecdspuuid
    iphlpapi
    dbghelp)

if (MSVC)
    target_compile_options(nictus_streaming_ide PRIVATE /utf-8 /bigobj /EHsc)
    set_property(TARGET nictus_streaming_ide PROPERTY
                 MSVC_RUNTIME_LIBRARY "MultiThreaded")
endif()

set_target_properties(nictus_streaming_ide PROPERTIES
    FOLDER "C++/Streaming")

# ===========================================================================
# Convert
# ===========================================================================

file(GLOB_RECURSE CONVERT_SOURCES CONFIGURE_DEPENDS
    "${CMAKE_CURRENT_SOURCE_DIR}/crates/convert/cxx/*.cpp"
    "${CMAKE_CURRENT_SOURCE_DIR}/crates/convert/cxx/*.h")

add_library(nictus_convert_ide STATIC EXCLUDE_FROM_ALL ${CONVERT_SOURCES})

target_include_directories(nictus_convert_ide PRIVATE
    "${CMAKE_CURRENT_SOURCE_DIR}/crates/convert/cxx"
    "${FFMPEG_DIR}/include"
    "${LIBPLACEBO_DIR}/include")

target_link_directories(nictus_convert_ide PRIVATE
    "${FFMPEG_DIR}/lib"
    "${LIBPLACEBO_DIR}/lib")

target_link_libraries(nictus_convert_ide PRIVATE
    libplacebo
    swresample
    avutil
    d3d11
    dxgi)

if (MSVC)
    target_compile_options(nictus_convert_ide PRIVATE /utf-8 /bigobj /EHsc)
    set_property(TARGET nictus_convert_ide PROPERTY
                 MSVC_RUNTIME_LIBRARY "MultiThreaded")
endif()

set_target_properties(nictus_convert_ide PROPERTIES
    FOLDER "C++/Convert")
