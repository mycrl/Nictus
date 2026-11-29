import { InputService } from "./input";
import type {
    IceCandidate as IceCandidatePayload,
    IceServer,
    SdpDescription,
} from "@nictus/gateway";
import type { SignalingService } from "./signaling";

export interface RtcServiceOptions {
    player: HTMLVideoElement;
    signaling: SignalingService;
    iceServers: IceServer[];
    onConnectionStateChange?: (state: RTCPeerConnectionState) => void;
    onMouseModeChange?: (mode: MouseMode) => void;
}

export type MouseMode = "absolute" | "relative";

export interface StreamStats {
    latencyMs: number;
    roundTripMs: number;
    bitrateKbps: number;
    framesPerSecond: number;
    jitterMs: number;
    packetLossPercent: number;
}

type LowLatencyReceiver = RTCRtpReceiver & {
    jitterBufferTarget?: number;
    playoutDelayHint?: number;
};

type VideoInboundStats = RTCInboundRtpStreamStats & {
    framesDecoded?: number;
    framesPerSecond?: number;
    framesReceived?: number;
    jitterBufferDelay?: number;
    jitterBufferEmittedCount?: number;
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
 * Owns one browser peer connection, media rendering, and the input data channel.
 * All signaling traffic is delegated to `SignalingService`.
 */
export class RtcService {
    private readonly player: HTMLVideoElement;
    private readonly signaling: SignalingService;
    private readonly pc: RTCPeerConnection;
    private readonly onMouseModeChange?: (mode: MouseMode) => void;
    private input?: InputService;
    private channel?: RTCDataChannel;
    private controlEnabled = false;
    private mouseMode: MouseMode = "absolute";
    private started = false;
    private remoteDescriptionSet = false;
    private closed = false;
    private readonly pendingCandidates: IceCandidatePayload[] = [];
    private previousVideoStats?: {
        bytesReceived: number;
        framesDecoded: number;
        timestampMs: number;
    };

    constructor({
        player,
        signaling,
        iceServers,
        onConnectionStateChange,
        onMouseModeChange,
    }: RtcServiceOptions) {
        this.player = player;
        this.signaling = signaling;
        this.onMouseModeChange = onMouseModeChange;
        this.pc = new RTCPeerConnection({
            iceServers,
            iceCandidatePoolSize: 4,
            bundlePolicy: "max-bundle",
        });

        this.pc.addTransceiver("video", { direction: "recvonly" });
        this.pc.addTransceiver("audio", { direction: "recvonly" });

        this.pc.addEventListener("track", (event) => {
            const receiver = event.receiver as LowLatencyReceiver;
            receiver.jitterBufferTarget = 0;
            receiver.playoutDelayHint = 0;
            const stream = event.streams[0] ?? new MediaStream([event.track]);
            this.player.srcObject = stream;
            void this.player.play().catch(() => {});
        });

        this.pc.addEventListener("icecandidate", (event) => {
            if (event.candidate) {
                void this.signaling.emitIceCandidate(toIceCandidate(event.candidate));
            }
        });

        this.pc.addEventListener("datachannel", (event) => {
            if (event.channel.label === "input") {
                this.attachInput(event.channel);
            }
        });

        this.pc.addEventListener("connectionstatechange", () => {
            onConnectionStateChange?.(this.pc.connectionState);

            if (!this.closed && this.pc.connectionState === "failed") {
                console.warn(`Nictus WebRTC state: ${this.pc.connectionState}`);
            }
        });
        onConnectionStateChange?.(this.pc.connectionState);
        document.addEventListener("pointerlockchange", this.handlePointerLockChange);

        this.signaling.on("offer", (description) =>
            this.acceptOffer(toRtcDescription(description as SdpDescription)),
        );

        this.signaling.on("answer", (description) =>
            this.acceptAnswer(toRtcDescription(description as SdpDescription)),
        );

        this.signaling.on("iceCandidate", (candidate) =>
            this.addRemoteCandidate(candidate as IceCandidatePayload),
        );
    }

    /** Creates the initial browser offer after the signaling stream is ready. */
    async start(): Promise<void> {
        if (this.started || this.closed) {
            return;
        }

        this.started = true;
        if (!this.channel) {
            this.attachInput(
                this.pc.createDataChannel("input", {
                    ordered: true,
                    maxRetransmits: 0,
                }),
            );
        }

        const offer = await this.pc.createOffer();
        await this.pc.setLocalDescription(offer);
        await this.signaling.emitOffer({
            type: "offer",
            sdp: offer.sdp ?? "",
        });
    }

    async dispose(): Promise<void> {
        if (this.closed) {
            return;
        }

        this.closed = true;
        this.input?.stop();
        this.channel?.close();
        this.pc.close();
        document.removeEventListener("pointerlockchange", this.handlePointerLockChange);
        this.player.srcObject = null;

        await this.signaling.close();
    }

    /** Returns current inbound video and network metrics. */
    async getStats(): Promise<StreamStats | undefined> {
        if (this.closed) {
            return undefined;
        }

        const report = await this.pc.getStats();
        let video: VideoInboundStats | undefined;
        let transport: TransportStats | undefined;
        const candidatePairs: IceCandidatePairStats[] = [];

        report.forEach((stats) => {
            if (stats.type === "inbound-rtp" && stats.kind === "video") {
                video = stats as VideoInboundStats;
            }

            if (stats.type === "transport") {
                transport = stats as TransportStats;
            }

            if (stats.type === "candidate-pair") {
                candidatePairs.push(stats as IceCandidatePairStats);
            }
        });

        const candidatePair = selectCandidatePair(report, transport, candidatePairs);
        const timestampMs = performance.now();
        const bytesReceived = video?.bytesReceived ?? 0;
        const framesDecoded = video?.framesDecoded ?? video?.framesReceived ?? 0;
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
            video && video.jitterBufferEmittedCount
                ? ((video.jitterBufferDelay ?? 0) / video.jitterBufferEmittedCount) * 1000
                : 0;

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
        };
    }

    /** Enables or disables browser-to-node mouse and keyboard input. */
    setControlEnabled(enabled: boolean): void {
        this.controlEnabled = enabled;
        if (enabled) {
            this.startInput();
        } else {
            this.input?.stop();
            this.input = undefined;
            if (document.pointerLockElement === this.player) {
                document.exitPointerLock();
            }
        }
    }

    /** Selects absolute desktop input or relative game input. */
    setMouseMode(mode: MouseMode): void {
        this.mouseMode = mode;
        this.onMouseModeChange?.(mode);

        if (mode === "relative") {
            if (this.controlEnabled) {
                this.requestPointerLock();
            }
        } else if (document.pointerLockElement === this.player) {
            document.exitPointerLock();
        }
    }

    /** Enables or mutes remote audio playback. */
    setAudioEnabled(enabled: boolean): void {
        this.player.muted = !enabled;
        if (enabled) {
            void this.player.play().catch(() => {});
        }
    }

    private async acceptOffer(description: RTCSessionDescriptionInit): Promise<void> {
        await this.applyRemoteDescription(description);
        const answer = await this.pc.createAnswer();
        await this.pc.setLocalDescription(answer);
        await this.signaling.emitAnswer({
            type: answer.type,
            sdp: answer.sdp ?? "",
        });
    }

    private async acceptAnswer(description: RTCSessionDescriptionInit): Promise<void> {
        await this.applyRemoteDescription(description);
    }

    private async applyRemoteDescription(description: RTCSessionDescriptionInit): Promise<void> {
        await this.pc.setRemoteDescription(description);
        this.remoteDescriptionSet = true;
        for (const candidate of this.pendingCandidates.splice(0)) {
            await this.pc.addIceCandidate(candidate);
        }
    }

    private async addRemoteCandidate(candidate: IceCandidatePayload): Promise<void> {
        if (!this.remoteDescriptionSet) {
            this.pendingCandidates.push(candidate);

            return;
        }

        await this.pc.addIceCandidate(candidate);
    }

    private attachInput(channel: RTCDataChannel): void {
        this.channel = channel;

        channel.binaryType = "arraybuffer";

        const activate = () => {
            this.startInput();
        };

        if (channel.readyState === "open") {
            activate();
        } else {
            channel.addEventListener("open", activate, { once: true });
        }

        channel.addEventListener("close", () => {
            this.input?.stop();
            this.input = undefined;
        });
    }

    private startInput(): void {
        if (this.input || !this.controlEnabled) {
            return;
        }

        const channel = this.channel;
        if (!channel || channel.readyState !== "open") {
            return;
        }

        const input = new InputService({
            element: this.player,
            pointerLockOnClick: false,
            send: (message) => {
                if (channel.readyState === "open") {
                    const payload = new Uint8Array(message.byteLength);
                    payload.set(message);
                    channel.send(payload);
                }
            },
        });

        input.start();
        this.input = input;
        void input.lockKeyboard([
            "Escape",
            "Tab",
            "Space",
            "ArrowUp",
            "ArrowDown",
            "ArrowLeft",
            "ArrowRight",
        ]);

        if (this.mouseMode === "relative") {
            this.requestPointerLock();
        }
    }

    private requestPointerLock(): void {
        const request = (
            this.player.requestPointerLock as unknown as (options?: {
                unadjustedMovement?: boolean;
            }) => Promise<void>
        ).bind(this.player);

        const fail = () => {
            this.mouseMode = "absolute";
            this.onMouseModeChange?.("absolute");
        };

        request({ unadjustedMovement: true })
            .catch(() => request())
            .catch(fail);
    }

    private readonly handlePointerLockChange = (): void => {
        if (document.pointerLockElement !== this.player && this.mouseMode === "relative") {
            this.mouseMode = "absolute";
            this.onMouseModeChange?.("absolute");
        }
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

function toRtcDescription(description: SdpDescription): RTCSessionDescriptionInit {
    return {
        type: description.type,
        sdp: description.sdp,
    };
}

function toIceCandidate(candidate: RTCIceCandidate): IceCandidatePayload {
    return {
        candidate: candidate.candidate,
        sdpMid: candidate.sdpMid ?? "",
        sdpMlineIndex: candidate.sdpMLineIndex ?? 0,
    };
}
