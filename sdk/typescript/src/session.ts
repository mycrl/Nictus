import {
    type Gateway,
    type IceCandidate,
    type IceServer,
    type Session,
    type SessionParams,
    type Signal,
} from "@nictus/gateway";
import {
    AdaptiveJitterBufferController,
    type AdaptiveJitterBufferOptions,
} from "./adaptive-jitter-buffer.js";

export type { AdaptiveJitterBufferOptions } from "./adaptive-jitter-buffer.js";

/** RTCPeerConnection options that do not replace server-provided ICE servers. */
export type StreamingRtcConfiguration = Omit<Partial<RTCConfiguration>, "iceServers">;

/** Optional media session configuration. */
export interface StreamingSessionOptions {
    /** Additional peer-connection options used after applying session ICE servers. */
    rtcConfiguration?: StreamingRtcConfiguration;
    /** Adaptive inbound jitter-buffer behavior. */
    adaptiveJitterBuffer?: AdaptiveJitterBufferOptions;
}

/** Inbound video and network metrics for one session. */
export interface StreamStats {
    /** Estimated end-to-end latency in milliseconds. */
    latencyMs: number;
    /** Current ICE candidate-pair round-trip time in milliseconds. */
    roundTripMs: number;
    /** Recent inbound video bitrate in kilobits per second. */
    bitrateKbps: number;
    /** Current decoded frame rate. */
    framesPerSecond: number;
    /** RTP jitter in milliseconds. */
    jitterMs: number;
    /** Packet loss percentage across the inbound video stream. */
    packetLossPercent: number;
    /** Decoded frames observed during the session. */
    framesDecoded: number;
    /** Frames dropped before decoding during the session. */
    framesDropped: number;
    /** Freeze events observed during the session. */
    freezeCount: number;
    /** Average delay spent in the browser jitter buffer, in milliseconds. */
    jitterBufferMs: number;
    /** Network-driven minimum jitter-buffer delay, in milliseconds. */
    jitterBufferMinimumMs: number;
    /** Current requested target, or `null` when WebRTC owns the default. */
    jitterBufferTargetMs: number | null;
    /** Average video decode time per decoded frame, in milliseconds. */
    decodeMs: number;
}

type VideoInboundStats = RTCInboundRtpStreamStats & {
    framesDecoded?: number;
    framesDropped?: number;
    framesPerSecond?: number;
    framesReceived?: number;
    freezeCount?: number;
    jitterBufferDelay?: number;
    jitterBufferEmittedCount?: number;
    jitterBufferMinimumDelay?: number;
    totalDecodeTime?: number;
};

type IceCandidatePairStats = RTCIceCandidatePairStats & {
    currentRoundTripTime?: number;
    nominated?: boolean;
    selected?: boolean;
    totalRoundTripTime?: number;
    responsesReceived?: number;
};

type TransportStats = RTCTransportStats & {
    selectedCandidatePairId?: string;
};

/**
 * One negotiated browser-to-node streaming session.
 *
 * The SDK owns signaling, the peer connection, media tracks, the input data
 * channel, and statistics. DOM rendering and input capture are application
 * responsibilities.
 */
export class StreamingSession extends EventTarget {
    /** Server-created session metadata. */
    public readonly session: Session;

    /** Inbound tracks received from the node. Tracks may be added over time. */
    public readonly mediaStream = new MediaStream();

    /** Ordered, zero-retransmit channel used for pointer and keyboard input. */
    public readonly inputChannel: RTCDataChannel;

    private readonly peer: RTCPeerConnection;
    private readonly signalWriter: WritableStreamDefaultWriter<Signal>;
    private readonly signalReader: ReadableStreamDefaultReader<Signal>;
    private readonly pendingCandidates: IceCandidate[] = [];
    private readonly adaptiveJitterBuffer: AdaptiveJitterBufferController;
    private remoteDescriptionSet = false;
    private closed = false;
    private statsRequest?: Promise<StreamStats | undefined>;
    private previousVideoStats?: {
        bytesReceived: number;
        framesDecoded: number;
        timestampMs: number;
    };

    private constructor(
        session: Session,
        signalWriter: WritableStreamDefaultWriter<Signal>,
        signalReader: ReadableStreamDefaultReader<Signal>,
        options: StreamingSessionOptions,
    ) {
        super();
        this.session = session;
        this.signalWriter = signalWriter;
        this.signalReader = signalReader;
        this.adaptiveJitterBuffer = new AdaptiveJitterBufferController(
            options.adaptiveJitterBuffer,
            () => this.getStats(),
        );

        this.peer = new RTCPeerConnection({
            iceCandidatePoolSize: 4,
            bundlePolicy: "max-bundle",
            ...options.rtcConfiguration,
            iceServers: session.iceServers.map(toRtcIceServer),
        });

        this.inputChannel = this.peer.createDataChannel("input", {
            ordered: true,
            maxRetransmits: 0,
        });

        this.inputChannel.binaryType = "arraybuffer";

        this.peer.addTransceiver("video", { direction: "recvonly" });
        this.peer.addTransceiver("audio", { direction: "recvonly" });
        this.peer.addEventListener("track", this.handleTrack);
        this.peer.addEventListener("icecandidate", this.handleIceCandidate);
        this.peer.addEventListener("connectionstatechange", this.handleConnectionStateChange);
    }

    /** Opens one gateway session and starts the browser offer. */
    static async open(
        gateway: Gateway,
        params: SessionParams,
        options: StreamingSessionOptions = {},
    ): Promise<StreamingSession> {
        const signals = new TransformStream<Signal, Signal>();
        let connection;

        try {
            connection = await gateway.createSession(params, signals.readable);
        } catch (error) {
            await signals.writable.abort(error).catch(() => {});

            throw error;
        }

        const session = new StreamingSession(
            connection.session,
            signals.writable.getWriter(),
            connection.output.getReader(),
            options,
        );

        try {
            await session.start();

            return session;
        } catch (error) {
            await session.close();

            throw error;
        }
    }

    /** Current peer-connection state. */
    public get connectionState(): RTCPeerConnectionState {
        return this.peer.connectionState;
    }

    /**
     * Sends one encoded input message.
     *
     * Returns `false` when the session is closed or the data channel is not
     * open. The caller owns input encoding.
     */
    public sendInput(message: Uint8Array): boolean {
        if (this.closed || this.inputChannel.readyState !== "open") {
            return false;
        }

        const payload = new Uint8Array(message.byteLength);
        payload.set(message);

        try {
            this.inputChannel.send(payload);

            return true;
        } catch {
            return false;
        }
    }

    /** Returns current inbound video and network statistics. */
    public getStats(): Promise<StreamStats | undefined> {
        if (this.closed) {
            return Promise.resolve(undefined);
        }

        if (!this.statsRequest) {
            this.statsRequest = this.readStats().finally(() => {
                this.statsRequest = undefined;
            });
        }

        return this.statsRequest;
    }

    private async readStats(): Promise<StreamStats | undefined> {
        const report = await this.peer.getStats();
        let video: VideoInboundStats | undefined;
        let transport: TransportStats | undefined;
        const candidatePairs: IceCandidatePairStats[] = [];

        report.forEach((stats) => {
            if (stats.type === "inbound-rtp" && stats.kind === "video") {
                video = stats as VideoInboundStats;
            } else if (stats.type === "transport") {
                transport = stats as TransportStats;
            } else if (stats.type === "candidate-pair") {
                candidatePairs.push(stats as IceCandidatePairStats);
            }
        });

        const candidatePair = selectCandidatePair(report, transport, candidatePairs);
        const timestampMs = performance.now();
        const bytesReceived = video?.bytesReceived ?? 0;
        const framesDecoded = video?.framesDecoded ?? video?.framesReceived ?? 0;
        const framesDropped = video?.framesDropped ?? 0;
        const framesReceived = video?.framesReceived ?? 0;
        const freezeCount = video?.freezeCount ?? 0;
        const jitterBufferDelay = video?.jitterBufferDelay ?? 0;
        const jitterBufferEmittedCount = video?.jitterBufferEmittedCount ?? 0;
        const jitterBufferMinimumDelay = video?.jitterBufferMinimumDelay ?? 0;
        const previous = this.previousVideoStats;
        const elapsedMs = previous ? timestampMs - previous.timestampMs : 0;
        const bitrateKbps =
            previous && elapsedMs > 0
                ? ((bytesReceived - previous.bytesReceived) * 8) / elapsedMs
                : 0;
        const measuredFps =
            previous && elapsedMs > 0
                ? ((framesDecoded - previous.framesDecoded) * 1000) / elapsedMs
                : 0;
        const packetsLost = video?.packetsLost ?? 0;
        const packetsReceived = video?.packetsReceived ?? 0;
        const packetsTotal = packetsLost + packetsReceived;
        const roundTripMs = candidateRoundTripTime(candidatePair) ?? 0;
        const jitterBufferMs =
            jitterBufferEmittedCount > 0
                ? (jitterBufferDelay / jitterBufferEmittedCount) * 1000
                : 0;
        const jitterBufferMinimumMs =
            jitterBufferEmittedCount > 0
                ? (jitterBufferMinimumDelay / jitterBufferEmittedCount) * 1000
                : 0;
        const decodeMs =
            framesDecoded > 0 ? ((video?.totalDecodeTime ?? 0) / framesDecoded) * 1000 : 0;

        if (video) {
            this.adaptiveJitterBuffer.observe({
                timestampMs,
                framesReceived,
                framesDropped,
                freezeCount,
                jitterBufferDelay,
                jitterBufferEmittedCount,
                jitterBufferMinimumDelay,
            });
        }

        this.previousVideoStats = {
            bytesReceived,
            framesDecoded,
            timestampMs,
        };

        return {
            latencyMs: roundTripMs > 0 || jitterBufferMs > 0 ? roundTripMs / 2 + jitterBufferMs : 0,
            roundTripMs,
            bitrateKbps,
            framesPerSecond: video?.framesPerSecond ?? measuredFps,
            jitterMs: (video?.jitter ?? 0) * 1000,
            packetLossPercent: packetsTotal > 0 ? (packetsLost / packetsTotal) * 100 : 0,
            framesDecoded,
            framesDropped,
            freezeCount,
            jitterBufferMs,
            jitterBufferMinimumMs,
            jitterBufferTargetMs: this.adaptiveJitterBuffer.requestedTargetMs,
            decodeMs,
        };
    }

    /** Closes signaling, the input channel, the peer, and the server session. */
    public async close(): Promise<void> {
        if (this.closed) {
            return;
        }

        this.closed = true;
        this.adaptiveJitterBuffer.close();
        this.peer.removeEventListener("track", this.handleTrack);
        this.peer.removeEventListener("icecandidate", this.handleIceCandidate);
        this.peer.removeEventListener("connectionstatechange", this.handleConnectionStateChange);
        this.inputChannel.close();
        this.peer.close();

        await Promise.allSettled([this.signalReader.cancel(), this.signalWriter.close()]);

        this.dispatchEvent(new Event("close"));
    }

    private async start(): Promise<void> {
        void this.consumeSignals();

        const offer = await this.peer.createOffer();
        await this.peer.setLocalDescription(offer);
        await this.signalWriter.write({
            kind: "offer",
            value: {
                type: "offer",
                sdp: offer.sdp ?? "",
            },
        });
    }

    private async consumeSignals(): Promise<void> {
        try {
            while (!this.closed) {
                const { done, value } = await this.signalReader.read();
                if (done) {
                    break;
                }

                await this.handleSignal(value);
            }
        } catch {
            // The gateway may close the stream while the peer is already closing.
        } finally {
            if (!this.closed) {
                await this.close();
            }
        }
    }

    private async handleSignal(signal: Signal): Promise<void> {
        switch (signal.kind) {
            case "offer":
                await this.applyRemoteDescription({
                    type: signal.value.type,
                    sdp: signal.value.sdp,
                });

                {
                    const answer = await this.peer.createAnswer();
                    await this.peer.setLocalDescription(answer);
                    await this.signalWriter.write({
                        kind: "answer",
                        value: {
                            type: "answer",
                            sdp: answer.sdp ?? "",
                        },
                    });
                }

                break;
            case "answer":
                await this.applyRemoteDescription({
                    type: signal.value.type,
                    sdp: signal.value.sdp,
                });

                break;
            case "iceCandidate":
                if (this.remoteDescriptionSet) {
                    await this.peer.addIceCandidate(signal.value);
                } else {
                    this.pendingCandidates.push(signal.value);
                }

                break;
        }
    }

    private async applyRemoteDescription(description: RTCSessionDescriptionInit): Promise<void> {
        await this.peer.setRemoteDescription(description);
        this.remoteDescriptionSet = true;

        for (const candidate of this.pendingCandidates.splice(0)) {
            await this.peer.addIceCandidate(candidate);
        }
    }

    private readonly handleTrack = (event: RTCTrackEvent): void => {
        this.adaptiveJitterBuffer.addReceiver(event.receiver);

        if (!this.mediaStream.getTracks().some((track) => track.id === event.track.id)) {
            this.mediaStream.addTrack(event.track);
        }
    };

    private readonly handleIceCandidate = (event: RTCPeerConnectionIceEvent): void => {
        if (!event.candidate || this.closed) {
            return;
        }

        void this.signalWriter
            .write({
                kind: "iceCandidate",
                value: toRtcIceCandidate(event.candidate),
            })
            .catch(() => {});
    };

    private readonly handleConnectionStateChange = (): void => {
        this.dispatchEvent(
            new CustomEvent<RTCPeerConnectionState>("connectionstatechange", {
                detail: this.peer.connectionState,
            }),
        );
    };
}

function toRtcIceServer(server: IceServer): RTCIceServer {
    return {
        urls: server.urls,
        username: server.username,
        credential: server.credential,
    };
}

function toRtcIceCandidate(candidate: RTCIceCandidate): IceCandidate {
    return {
        candidate: candidate.candidate,
        sdpMid: candidate.sdpMid ?? "",
        sdpMlineIndex: candidate.sdpMLineIndex ?? 0,
    };
}

function selectCandidatePair(
    report: RTCStatsReport,
    transport: TransportStats | undefined,
    pairs: IceCandidatePairStats[],
): IceCandidatePairStats | undefined {
    const selectedId = transport?.selectedCandidatePairId;
    const transportPair = selectedId
        ? (report.get(selectedId) as IceCandidatePairStats | undefined)
        : undefined;
    if ((candidateRoundTripTime(transportPair) ?? 0) > 0) {
        return transportPair;
    }

    return (
        pairs.find(
            (pair) =>
                pair.selected &&
                pair.state === "succeeded" &&
                (candidateRoundTripTime(pair) ?? 0) > 0,
        ) ??
        pairs.find(
            (pair) =>
                pair.nominated &&
                pair.state === "succeeded" &&
                (candidateRoundTripTime(pair) ?? 0) > 0,
        ) ??
        pairs
            .filter((pair) => pair.state === "succeeded" && (candidateRoundTripTime(pair) ?? 0) > 0)
            .sort((left, right) => (right.bytesReceived ?? 0) - (left.bytesReceived ?? 0))[0] ??
        pairs.find((pair) => (candidateRoundTripTime(pair) ?? 0) > 0)
    );
}

function candidateRoundTripTime(candidatePair?: IceCandidatePairStats): number | undefined {
    if (!candidatePair) {
        return undefined;
    }

    if ((candidatePair.currentRoundTripTime ?? 0) > 0) {
        return candidatePair.currentRoundTripTime! * 1000;
    }

    if ((candidatePair.responsesReceived ?? 0) > 0) {
        return ((candidatePair.totalRoundTripTime ?? 0) / candidatePair.responsesReceived!) * 1000;
    }

    return undefined;
}
