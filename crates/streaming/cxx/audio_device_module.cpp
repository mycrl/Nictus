//
//  audio_device_module.cpp
//  rtc
//

#include "audio_device_module.h"

#include <algorithm>

webrtc::scoped_refptr<NoAudioDeviceModule> NoAudioDeviceModule::Create()
{
    return webrtc::make_ref_counted<NoAudioDeviceModule>();
}

int32_t NoAudioDeviceModule::ActiveAudioLayer(AudioLayer *audio_layer) const
{
    if (!audio_layer)
    {
        return -1;
    }

    *audio_layer = AudioLayer::kDummyAudio;
    return 0;
}

int32_t NoAudioDeviceModule::RegisterAudioCallback(webrtc::AudioTransport *)
{
    return 0;
}

int32_t NoAudioDeviceModule::Init()
{
    _initialized = true;
    return 0;
}

int32_t NoAudioDeviceModule::Terminate()
{
    _initialized = false;
    _playing = false;
    return 0;
}

bool NoAudioDeviceModule::Initialized() const
{
    return _initialized;
}

int16_t NoAudioDeviceModule::PlayoutDevices()
{
    return 0;
}

int16_t NoAudioDeviceModule::RecordingDevices()
{
    return 0;
}

int32_t NoAudioDeviceModule::PlayoutDeviceName(uint16_t,
                                               char name[webrtc::kAdmMaxDeviceNameSize],
                                               char guid[webrtc::kAdmMaxGuidSize])
{
    std::fill(name, name + webrtc::kAdmMaxDeviceNameSize, '\0');
    std::fill(guid, guid + webrtc::kAdmMaxGuidSize, '\0');
    return -1;
}

int32_t NoAudioDeviceModule::RecordingDeviceName(uint16_t,
                                                 char name[webrtc::kAdmMaxDeviceNameSize],
                                                 char guid[webrtc::kAdmMaxGuidSize])
{
    std::fill(name, name + webrtc::kAdmMaxDeviceNameSize, '\0');
    std::fill(guid, guid + webrtc::kAdmMaxGuidSize, '\0');
    return -1;
}

int32_t NoAudioDeviceModule::SetPlayoutDevice(uint16_t)
{
    return 0;
}

int32_t NoAudioDeviceModule::SetPlayoutDevice(WindowsDeviceType)
{
    return 0;
}

int32_t NoAudioDeviceModule::SetRecordingDevice(uint16_t)
{
    return 0;
}

int32_t NoAudioDeviceModule::SetRecordingDevice(WindowsDeviceType)
{
    return 0;
}

int32_t NoAudioDeviceModule::PlayoutIsAvailable(bool *available)
{
    if (!available)
    {
        return -1;
    }

    *available = false;
    return 0;
}

int32_t NoAudioDeviceModule::InitPlayout()
{
    return 0;
}

bool NoAudioDeviceModule::PlayoutIsInitialized() const
{
    return false;
}

int32_t NoAudioDeviceModule::RecordingIsAvailable(bool *available)
{
    if (!available)
    {
        return -1;
    }

    *available = false;
    return 0;
}

int32_t NoAudioDeviceModule::InitRecording()
{
    return 0;
}

bool NoAudioDeviceModule::RecordingIsInitialized() const
{
    return false;
}

int32_t NoAudioDeviceModule::StartPlayout()
{
    _playing = true;
    return 0;
}

int32_t NoAudioDeviceModule::StopPlayout()
{
    _playing = false;
    return 0;
}

bool NoAudioDeviceModule::Playing() const
{
    return _playing;
}

int32_t NoAudioDeviceModule::StartRecording()
{
    return 0;
}

int32_t NoAudioDeviceModule::StopRecording()
{
    return 0;
}

bool NoAudioDeviceModule::Recording() const
{
    return false;
}

int32_t NoAudioDeviceModule::InitSpeaker()
{
    return 0;
}

bool NoAudioDeviceModule::SpeakerIsInitialized() const
{
    return false;
}

int32_t NoAudioDeviceModule::InitMicrophone()
{
    return 0;
}

bool NoAudioDeviceModule::MicrophoneIsInitialized() const
{
    return false;
}

int32_t NoAudioDeviceModule::SpeakerVolumeIsAvailable(bool *available)
{
    if (!available)
    {
        return -1;
    }

    *available = false;
    return 0;
}

int32_t NoAudioDeviceModule::SetSpeakerVolume(uint32_t)
{
    return -1;
}

int32_t NoAudioDeviceModule::SpeakerVolume(uint32_t *volume) const
{
    if (!volume)
    {
        return -1;
    }

    *volume = 0;
    return -1;
}

int32_t NoAudioDeviceModule::MaxSpeakerVolume(uint32_t *max_volume) const
{
    if (!max_volume)
    {
        return -1;
    }

    *max_volume = 0;
    return -1;
}

int32_t NoAudioDeviceModule::MinSpeakerVolume(uint32_t *min_volume) const
{
    if (!min_volume)
    {
        return -1;
    }

    *min_volume = 0;
    return -1;
}

int32_t NoAudioDeviceModule::MicrophoneVolumeIsAvailable(bool *available)
{
    if (!available)
    {
        return -1;
    }

    *available = false;
    return 0;
}

int32_t NoAudioDeviceModule::SetMicrophoneVolume(uint32_t)
{
    return -1;
}

int32_t NoAudioDeviceModule::MicrophoneVolume(uint32_t *volume) const
{
    if (!volume)
    {
        return -1;
    }

    *volume = 0;
    return -1;
}

int32_t NoAudioDeviceModule::MaxMicrophoneVolume(uint32_t *max_volume) const
{
    if (!max_volume)
    {
        return -1;
    }

    *max_volume = 0;
    return -1;
}

int32_t NoAudioDeviceModule::MinMicrophoneVolume(uint32_t *min_volume) const
{
    if (!min_volume)
    {
        return -1;
    }

    *min_volume = 0;
    return -1;
}

int32_t NoAudioDeviceModule::SpeakerMuteIsAvailable(bool *available)
{
    if (!available)
    {
        return -1;
    }

    *available = false;
    return 0;
}

int32_t NoAudioDeviceModule::SetSpeakerMute(bool)
{
    return -1;
}

int32_t NoAudioDeviceModule::SpeakerMute(bool *enabled) const
{
    if (!enabled)
    {
        return -1;
    }

    *enabled = false;
    return -1;
}

int32_t NoAudioDeviceModule::MicrophoneMuteIsAvailable(bool *available)
{
    if (!available)
    {
        return -1;
    }

    *available = false;
    return 0;
}

int32_t NoAudioDeviceModule::SetMicrophoneMute(bool)
{
    return -1;
}

int32_t NoAudioDeviceModule::MicrophoneMute(bool *enabled) const
{
    if (!enabled)
    {
        return -1;
    }

    *enabled = false;
    return -1;
}

int32_t NoAudioDeviceModule::StereoPlayoutIsAvailable(bool *available) const
{
    if (!available)
    {
        return -1;
    }

    *available = false;
    return 0;
}

int32_t NoAudioDeviceModule::SetStereoPlayout(bool)
{
    return 0;
}

int32_t NoAudioDeviceModule::StereoPlayout(bool *enabled) const
{
    if (!enabled)
    {
        return -1;
    }

    *enabled = false;
    return 0;
}

int32_t NoAudioDeviceModule::StereoRecordingIsAvailable(bool *available) const
{
    if (!available)
    {
        return -1;
    }

    *available = false;
    return 0;
}

int32_t NoAudioDeviceModule::SetStereoRecording(bool)
{
    return 0;
}

int32_t NoAudioDeviceModule::StereoRecording(bool *enabled) const
{
    if (!enabled)
    {
        return -1;
    }

    *enabled = false;
    return 0;
}

int32_t NoAudioDeviceModule::PlayoutDelay(uint16_t *delay_ms) const
{
    if (!delay_ms)
    {
        return -1;
    }

    *delay_ms = 0;
    return 0;
}

bool NoAudioDeviceModule::BuiltInAECIsAvailable() const
{
    return false;
}

bool NoAudioDeviceModule::BuiltInAGCIsAvailable() const
{
    return false;
}

bool NoAudioDeviceModule::BuiltInNSIsAvailable() const
{
    return false;
}

int32_t NoAudioDeviceModule::EnableBuiltInAEC(bool)
{
    return -1;
}

int32_t NoAudioDeviceModule::EnableBuiltInAGC(bool)
{
    return -1;
}

int32_t NoAudioDeviceModule::EnableBuiltInNS(bool)
{
    return -1;
}

#if defined(WEBRTC_IOS)
int NoAudioDeviceModule::GetPlayoutAudioParameters(webrtc::AudioParameters *) const
{
    return -1;
}

int NoAudioDeviceModule::GetRecordAudioParameters(webrtc::AudioParameters *) const
{
    return -1;
}
#endif // WEBRTC_IOS
