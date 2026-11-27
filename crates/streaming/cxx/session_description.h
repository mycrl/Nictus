//
//  session_description.h
//  rtc
//
//  Created by Mr.Panda on 2023/2/21.
//

#ifndef LIBRTC_SESSION_DESCRIPTION_H
#define LIBRTC_SESSION_DESCRIPTION_H
#pragma once

#include "api/peer_connection_interface.h"
#include "rtc.h"

webrtc::SdpType c_session_description_type_into_webrtc_sdp_type(RTCSessionDescriptionType type);
RTCSessionDescriptionType webrtc_sdp_type_into_c_session_description_type(webrtc::SdpType type);
std::unique_ptr<webrtc::SessionDescriptionInterface> c_session_description_into_webrtc_session_description(
    RTCSessionDescription *desc);
RTCSessionDescription *webrtc_session_description_into_c_session_description(webrtc::SessionDescriptionInterface *raw);
void free_session_description(RTCSessionDescription *raw);

#endif // LIBRTC_SESSION_DESCRIPTION_H
