//
//  peer_connection_config.h
//  rtc
//
//  Created by Mr.Panda on 2023/2/21.
//

#ifndef LIBRTC_PEER_CONNECTION_CONFIG_H
#define LIBRTC_PEER_CONNECTION_CONFIG_H
#pragma once

#include "api/peer_connection_interface.h"
#include "rtc.h"

std::vector<std::string> c_char_array_into_std_string_vector(char **raw, int size);
webrtc::PeerConnectionInterface::IceServer c_ice_server_into_webrtc_ice_server(RTCIceServer raw);
webrtc::PeerConnectionInterface::IceServers c_ice_server_array_into_webrtc_ice_servers(RTCIceServer *raw, int size);
webrtc::PeerConnectionInterface::RTCConfiguration c_peer_connection_config_into_webrtc_rtc_configuration(
    const RTCPeerConnectionConfigure *raw);

#endif // LIBRTC_PEER_CONNECTION_CONFIG_H
