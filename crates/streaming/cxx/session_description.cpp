//
//  session_description.cpp
//  rtc
//
//  Created by Mr.Panda on 2023/2/21.
//

#include "base.h"
#include "session_description.h"

#include <cstddef>

static_assert(sizeof(RTCSessionDescription) == 16);
static_assert(offsetof(RTCSessionDescription, sdp) == 8);

webrtc::SdpType c_session_description_type_into_webrtc_sdp_type(RTCSessionDescriptionType type)
{
    switch (type)
    {
    case RTCSessionDescriptionTypeOffer:
        return webrtc::SdpType::kOffer;
    case RTCSessionDescriptionTypePrAnswer:
        return webrtc::SdpType::kPrAnswer;
    case RTCSessionDescriptionTypeAnswer:
        return webrtc::SdpType::kAnswer;
    case RTCSessionDescriptionTypeRollback:
        return webrtc::SdpType::kRollback;
    default:
        return webrtc::SdpType::kRollback;
    }
}

RTCSessionDescriptionType webrtc_sdp_type_into_c_session_description_type(webrtc::SdpType type)
{
    switch (type)
    {
    case webrtc::SdpType::kOffer:
        return RTCSessionDescriptionTypeOffer;
    case webrtc::SdpType::kPrAnswer:
        return RTCSessionDescriptionTypePrAnswer;
    case webrtc::SdpType::kAnswer:
        return RTCSessionDescriptionTypeAnswer;
    case webrtc::SdpType::kRollback:
        return RTCSessionDescriptionTypeRollback;
    default:
        return RTCSessionDescriptionTypeRollback;
    }
}

std::unique_ptr<webrtc::SessionDescriptionInterface> c_session_description_into_webrtc_session_description(
    RTCSessionDescription *desc)
{
    if (!desc || !desc->sdp)
    {
        return nullptr;
    }

    webrtc::SdpType type = c_session_description_type_into_webrtc_sdp_type(desc->type);
    const std::string sdp = desc->sdp;
    return webrtc::CreateSessionDescription(type, sdp);
}

void free_session_description(RTCSessionDescription *desc)
{
    if (!desc)
    {
        return;
    }

    free_c_str(desc->sdp);
    free_ptr(desc);
}

RTCSessionDescription *webrtc_session_description_into_c_session_description(webrtc::SessionDescriptionInterface *desc)
{
    if (!desc)
    {
        return nullptr;
    }

    auto c_desc = new RTCSessionDescription{};

    std::string sdp;
    if (!desc->ToString(&sdp))
    {
        free_session_description(c_desc);
        return nullptr;
    }

    c_desc->sdp = copy_c_str(sdp);
    if (!c_desc->sdp)
    {
        free_session_description(c_desc);
        return nullptr;
    }

    c_desc->type = webrtc_sdp_type_into_c_session_description_type(desc->GetType());
    return c_desc;
}
