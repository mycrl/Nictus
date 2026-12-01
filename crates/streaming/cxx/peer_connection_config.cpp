//
//  peer_connection_config.cpp
//  rtc
//
//  Created by Mr.Panda on 2023/2/21.
//

#include "peer_connection_config.h"
#include "api/units/time_delta.h"
#include <string>
#include <vector>

/* string array */

std::vector<std::string> c_char_array_into_std_string_vector(const char *const *urls, int size)
{
    std::vector<std::string> strings;
    for (int i = 0; i < size; i++)
    {
        strings.push_back(std::string(urls[i]));
    }

    return strings;
}

/* rtc peerconnection config */

webrtc::PeerConnectionInterface::IceServer c_ice_server_into_webrtc_ice_server(RTCIceServer raw)
{
    webrtc::PeerConnectionInterface::IceServer server;

    if (raw.credential)
    {
        server.password = std::string(raw.credential);
    }

    if (raw.username)
    {
        server.username = std::string(raw.username);
    }

    if (raw.urls)
    {
        server.urls = c_char_array_into_std_string_vector(raw.urls, raw.urls_size);
    }

    return server;
}

webrtc::PeerConnectionInterface::IceServers c_ice_server_array_into_webrtc_ice_servers(const RTCIceServer *raw,
                                                                                       int size)
{
    webrtc::PeerConnectionInterface::IceServers servers;
    for (int i = 0; i < size; i++)
    {
        servers.push_back(c_ice_server_into_webrtc_ice_server(raw[i]));
    }

    return servers;
}

webrtc::PeerConnectionInterface::RTCConfiguration c_peer_connection_config_into_webrtc_rtc_configuration(
    const RTCPeerConnectionConfigure *raw)
{
    using Peer = webrtc::PeerConnectionInterface;

    Peer::RTCConfiguration config;
    config.sdp_semantics = webrtc::SdpSemantics::kUnifiedPlan;

    if (!raw)
    {
        return config;
    }

    if (raw->ice_candidate_pool_size)
    {
        config.ice_candidate_pool_size = raw->ice_candidate_pool_size;
    }

    if (raw->pacer_burst_interval_ms > 0)
    {
        config.pacer_burst_interval = webrtc::TimeDelta::Millis(raw->pacer_burst_interval_ms);
    }

    if (raw->ice_transport_policy)
    {
        config.type = (Peer::IceTransportsType)(raw->ice_transport_policy - 1);
    }

    if (raw->bundle_policy)
    {
        config.bundle_policy = (Peer::BundlePolicy)(raw->bundle_policy - 1);
    }

    if (raw->rtcp_mux_policy)
    {
        config.rtcp_mux_policy = (Peer::RtcpMuxPolicy)(raw->rtcp_mux_policy - 1);
    }

    if (raw->ice_servers)
    {
        config.servers = c_ice_server_array_into_webrtc_ice_servers(raw->ice_servers, raw->ice_servers_size);
    }

    return config;
}
