//
//  ice_candidate.h
//  rtc
//
//  Created by Mr.Panda on 2023/2/21.
//

#ifndef LIBRTC_ICE_CANDIDATE_H
#define LIBRTC_ICE_CANDIDATE_H
#pragma once

#include "api/peer_connection_interface.h"
#include "rtc.h"

std::unique_ptr<webrtc::IceCandidateInterface> c_ice_candidate_into_webrtc_ice_candidate(RTCIceCandidate *candidate);
RTCIceCandidate *webrtc_ice_candidate_into_c_ice_candidate(webrtc::IceCandidateInterface *candidate);
void free_ice_candidate(RTCIceCandidate *candidate);

#endif // LIBRTC_ICE_CANDIDATE_H
