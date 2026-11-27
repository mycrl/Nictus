//
//  ice_candidate.cpp
//  rtc
//
//  Created by Mr.Panda on 2023/2/21.
//

#include "base.h"
#include "ice_candidate.h"

std::unique_ptr<webrtc::IceCandidateInterface> c_ice_candidate_into_webrtc_ice_candidate(RTCIceCandidate *ice_candidate)
{
    if (!ice_candidate || !ice_candidate->candidate)
    {
        return nullptr;
    }

    int index = ice_candidate->sdp_mline_index;
    const std::string mid = ice_candidate->sdp_mid ? std::string(ice_candidate->sdp_mid) : std::string();
    const std::string candidate = ice_candidate->candidate;
    return std::unique_ptr<webrtc::IceCandidateInterface>(webrtc::CreateIceCandidate(mid, index, candidate, nullptr));
}

void free_ice_candidate(RTCIceCandidate *candidate)
{
    if (!candidate)
    {
        return;
    }

    free_c_str(candidate->candidate);
    free_c_str(candidate->sdp_mid);
    delete candidate;
}

RTCIceCandidate *webrtc_ice_candidate_into_c_ice_candidate(webrtc::IceCandidateInterface *candidate)
{
    if (!candidate)
    {
        return nullptr;
    }

    auto c_candidate = new RTCIceCandidate{};

    auto sdp_mid = candidate->sdp_mid();
    c_candidate->sdp_mid = copy_c_str(sdp_mid);
    if (!c_candidate->sdp_mid)
    {
        free_ice_candidate(c_candidate);
        return nullptr;
    }

    std::string _candidate;
    if (!candidate->ToString(&_candidate))
    {
        free_ice_candidate(c_candidate);
        return nullptr;
    }

    c_candidate->candidate = copy_c_str(_candidate);
    if (!c_candidate->candidate)
    {
        free_ice_candidate(c_candidate);
        return nullptr;
    }

    c_candidate->sdp_mline_index = candidate->sdp_mline_index();
    return c_candidate;
}
