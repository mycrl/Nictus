import {
    Gateway,
    type GatewayObserver,
    type IceCandidate,
    type IceServer,
    type Node,
    type NodeEvent,
    type SdpDescription,
    type Session,
    type SessionConnection,
    type SessionInfo,
    type SessionParams,
    type Signal,
    type VideoCapabilities,
    type VideoCodec,
    type VideoResolution,
    type VideoSettings,
} from "@nictus/gateway";
import type { AdaptiveJitterBufferOptions } from "./adaptive-jitter-buffer.js";
import { InputController, type InputControllerOptions, type MouseMode } from "./input.js";
import {
    StreamingSession,
    type StreamStats,
    type StreamingRtcConfiguration,
} from "./session.js";

export { Gateway };
export type {
    GatewayObserver,
    IceCandidate,
    IceServer,
    Node,
    NodeEvent,
    SdpDescription,
    Session,
    SessionConnection,
    SessionInfo,
    SessionParams,
    Signal,
    VideoCapabilities,
    VideoCodec,
    VideoResolution,
    VideoSettings,
};
export type {
    StreamStats,
    StreamingRtcConfiguration,
} from "./session.js";
export type { AdaptiveJitterBufferOptions } from "./adaptive-jitter-buffer.js";

/** Codec selected for one inbound video stream. */
export type StreamCodec = "h264" | "hevc" | "av1";

/** Encoded video dimensions requested for one streaming connection. */
export interface StreamResolution {
    /** Visible width in pixels. */
    width: number;
    /** Visible height in pixels. */
    height: number;
}

/** Video quality requested when opening a streaming connection. */
export interface StreamVideoSettings {
    /** Encoder used by the node. */
    codec: StreamCodec;
    /** Requested encoded resolution. */
    resolution: StreamResolution;
    /** Maximum encoded frame rate. */
    frameRate: number;
    /** Maximum target bitrate in kilobits per second. */
    bitrateKbps: number;
}

/** Parameters used to open one media connection to a node. */
export interface StreamRequest {
    /** Node that will host the session. */
    nodeId: string;
    /** Requested video quality. */
    video: StreamVideoSettings;
}

/** DOM input behavior applied when an input element is attached. */
export type StreamingInputOptions = Omit<InputControllerOptions, "element" | "send">;

/** Optional behavior for one high-level streaming connection. */
export interface StreamingConnectionOptions {
    /** Additional peer-connection options. ICE servers always come from the gateway. */
    rtcConfiguration?: StreamingRtcConfiguration;
    /** Adaptive jitter-buffer behavior for inbound audio and video. */
    adaptiveJitterBuffer?: AdaptiveJitterBufferOptions;
    /** Keyboard and pointer behavior used when input is attached. */
    input?: StreamingInputOptions;
}

/** Options controlling SDK-managed stream statistics sampling. */
export interface StreamStatsSubscriptionOptions {
    /** Sampling interval in milliseconds. Values below 100 are clamped to 100. */
    intervalMs?: number;
    /** Whether to emit one sample immediately after subscribing. */
    emitImmediately?: boolean;
}

/**
 * One active media connection to a remote node.
 *
 * The connection owns WebRTC signaling, the peer connection, MediaStream,
 * input data channel, and statistics sampling. The embedding application keeps
 * ownership of the gateway connection, video rendering, and UI state.
 *
 * Events:
 * - `connectionstatechange` carries `RTCPeerConnectionState` in `detail`.
 * - `controlchange` carries the enabled state in `detail`.
 * - `mousemodechange` carries {@link MouseMode} in `detail`.
 * - `close` is emitted exactly once after all resources are released.
 */
export interface StreamingConnection extends EventTarget {
    /** Server-assigned session identifier. */
    readonly id: string;
    /** Node hosting this connection. */
    readonly nodeId: string;
    /** Video quality selected when the connection was opened. */
    readonly settings: StreamVideoSettings;
    /** Inbound audio and video. Tracks may be added after connection creation. */
    readonly mediaStream: MediaStream;
    /** Current aggregate peer-connection state. */
    readonly connectionState: RTCPeerConnectionState;
    /** Whether this connection has completed shutdown. */
    readonly isClosed: boolean;

    /**
     * Attaches the element that receives keyboard and pointer input.
     *
     * Input collection starts only after `setControlEnabled(true)`.
     * Calling this again detaches the previous element without affecting media.
     */
    attachInput(element: HTMLElement, options?: StreamingInputOptions): void;

    /** Detaches and stops input collection without closing the media connection. */
    detachInput(): void;

    /** Enables or disables browser-to-node input. */
    setControlEnabled(enabled: boolean): void;

    /** Selects desktop or relative game mouse input. */
    setMouseMode(mode: MouseMode): void;

    /**
     * Subscribes to periodically sampled stream statistics.
     *
     * All active subscriptions share one sampler. Sampling starts immediately
     * when requested and stops when the last subscription is removed or the
     * connection closes. The returned unsubscribe function is idempotent.
     */
    subscribeStats(
        listener: (stats: StreamStats) => void,
        options?: StreamStatsSubscriptionOptions,
    ): () => void;

    /** Closes input, signaling, the peer connection, and the server-side session. */
    close(): Promise<void>;
}

class MediaConnection extends EventTarget implements StreamingConnection {
    public readonly id: string;
    public readonly nodeId: string;
    public readonly settings: StreamVideoSettings;

    private readonly stream: StreamingSession;
    private readonly stats: StatsSampler;
    private input?: InputController;
    private inputElement?: HTMLElement;
    private inputOptions: StreamingInputOptions;
    private inputCleanup?: () => void;
    private controlEnabled = false;
    private mouseMode: MouseMode = "absolute";
    private closed = false;

    private constructor(
        stream: StreamingSession,
        request: StreamRequest,
        options: StreamingConnectionOptions,
    ) {
        super();
        this.stream = stream;
        this.id = stream.session.id;
        this.nodeId = stream.session.node;
        this.settings = {
            ...request.video,
            resolution: { ...request.video.resolution },
        };

        this.inputOptions = options.input ?? {};
        this.stats = new StatsSampler(() => stream.getStats());
        this.stream.addEventListener("connectionstatechange", this.handleConnectionStateChange);
        this.stream.addEventListener("close", this.handleSessionClose);
        document.addEventListener("pointerlockchange", this.handlePointerLockChange);
    }

    static async open(
        gateway: Gateway,
        request: StreamRequest,
        options: StreamingConnectionOptions,
    ): Promise<MediaConnection> {
        const stream = await StreamingSession.open(
            gateway,
            {
                node: request.nodeId,
                settings: {
                    codec: request.video.codec,
                    resolution: { ...request.video.resolution },
                    fps: request.video.frameRate,
                    bitrateKbps: request.video.bitrateKbps,
                },
            },
            {
                rtcConfiguration: options.rtcConfiguration,
                adaptiveJitterBuffer: options.adaptiveJitterBuffer,
            },
        );

        return new MediaConnection(stream, request, options);
    }

    public get mediaStream(): MediaStream {
        return this.stream.mediaStream;
    }

    public get connectionState(): RTCPeerConnectionState {
        return this.stream.connectionState;
    }

    public get isClosed(): boolean {
        return this.closed;
    }

    public attachInput(
        element: HTMLElement,
        options: StreamingInputOptions = this.inputOptions,
    ): void {
        this.detachInput();
        this.inputElement = element;
        this.inputOptions = options;
        this.syncInput();
    }

    public detachInput(): void {
        this.inputCleanup?.();
        this.inputCleanup = undefined;
        this.input?.stop();
        this.input = undefined;
        this.inputElement = undefined;
    }

    public setControlEnabled(enabled: boolean): void {
        if (this.closed || this.controlEnabled === enabled) {
            return;
        }

        this.controlEnabled = enabled;
        this.dispatchEvent(
            new CustomEvent<boolean>("controlchange", {
                detail: enabled,
            }),
        );

        if (enabled) {
            this.syncInput();
        } else {
            this.stopInput();
        }
    }

    public setMouseMode(mode: MouseMode): void {
        if (this.closed || this.mouseMode === mode) {
            return;
        }

        this.mouseMode = mode;
        this.dispatchEvent(
            new CustomEvent<MouseMode>("mousemodechange", {
                detail: mode,
            }),
        );

        if (mode === "relative") {
            if (this.controlEnabled) {
                void this.input?.requestPointerLock();
            }
        } else if (document.pointerLockElement === this.inputElement) {
            document.exitPointerLock();
        }
    }

    public subscribeStats(
        listener: (stats: StreamStats) => void,
        options: StreamStatsSubscriptionOptions = {},
    ): () => void {
        return this.stats.subscribe(listener, options);
    }

    public async close(): Promise<void> {
        if (this.closed) {
            return;
        }

        this.closed = true;
        document.removeEventListener("pointerlockchange", this.handlePointerLockChange);
        this.stream.removeEventListener("connectionstatechange", this.handleConnectionStateChange);
        this.stream.removeEventListener("close", this.handleSessionClose);
        this.stats.stop();
        this.detachInput();
        await this.stream.close();
        this.dispatchEvent(new Event("close"));
    }

    private syncInput(): void {
        if (
            !this.controlEnabled ||
            !this.inputElement ||
            this.input ||
            this.inputCleanup ||
            this.closed
        ) {
            return;
        }

        const start = () => {
            const element = this.inputElement;
            if (!this.controlEnabled || !element || this.input || this.closed) {
                return;
            }

            const input = new InputController({
                ...this.inputOptions,
                element,
                send: (message) => {
                    this.stream.sendInput(message);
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
                void input.requestPointerLock();
            }
        };

        if (this.stream.inputChannel.readyState === "open") {
            start();
        } else {
            const open = () => {
                this.stream.inputChannel.removeEventListener("open", open);
                start();
            };

            const closed = () => {
                this.stopInput();
                if (this.controlEnabled) {
                    this.controlEnabled = false;
                    this.dispatchEvent(
                        new CustomEvent<boolean>("controlchange", {
                            detail: false,
                        }),
                    );
                }
            };

            this.stream.inputChannel.addEventListener("open", open, { once: true });
            this.stream.inputChannel.addEventListener("close", closed);

            this.inputCleanup = () => {
                this.stream.inputChannel.removeEventListener("open", open);
                this.stream.inputChannel.removeEventListener("close", closed);
            };
        }
    }

    private stopInput(): void {
        this.inputCleanup?.();
        this.inputCleanup = undefined;
        this.input?.stop();
        this.input = undefined;

        if (document.pointerLockElement === this.inputElement) {
            document.exitPointerLock();
        }
    }

    private readonly handleSessionClose = (): void => {
        void this.close();
    };

    private readonly handleConnectionStateChange = (): void => {
        this.dispatchEvent(
            new CustomEvent<RTCPeerConnectionState>("connectionstatechange", {
                detail: this.stream.connectionState,
            }),
        );
    };

    private readonly handlePointerLockChange = (): void => {
        if (document.pointerLockElement === this.inputElement || this.mouseMode !== "relative") {
            return;
        }

        this.setMouseMode("absolute");
    };
}

/**
 * High-level media streaming facade backed by an application-owned Gateway.
 *
 * The service owns only connections opened through {@link connect}. It does not
 * dispose the gateway and does not query node discovery, previews, or session
 * occupancy; applications use their Gateway for those operations.
 */
export class StreamingService {
    private readonly connections = new Map<string, StreamingConnection>();
    private closed = false;

    /** Creates a service backed by one application-managed Gateway. */
    public constructor(private readonly gateway: Gateway) {}

    /**
     * Opens and tracks one media connection.
     *
     * The gateway derives session metadata and ICE servers server-side. This
     * method starts WebRTC negotiation before resolving.
     */
    public async connect(
        request: StreamRequest,
        options: StreamingConnectionOptions = {},
    ): Promise<StreamingConnection> {
        if (this.closed) {
            throw new Error("streaming service is closed");
        }

        const connection = await MediaConnection.open(this.gateway, request, options);
        if (this.closed) {
            await connection.close();

            throw new Error("streaming service was closed while connecting");
        }

        this.connections.set(connection.id, connection);
        connection.addEventListener("close", () => {
            if (this.connections.get(connection.id) === connection) {
                this.connections.delete(connection.id);
            }
        });

        if (connection.isClosed) {
            this.connections.delete(connection.id);

            throw new Error("streaming connection closed while opening");
        }

        return connection;
    }

    /** Returns one connection opened through this service. */
    public getConnection(sessionId: string): StreamingConnection | undefined {
        return this.connections.get(sessionId);
    }

    /** Closes one tracked connection. */
    public async closeConnection(sessionId: string): Promise<void> {
        const connection = this.connections.get(sessionId);
        this.connections.delete(sessionId);
        await connection?.close();
    }

    /** Closes every tracked connection while leaving the Gateway untouched. */
    public async close(): Promise<void> {
        if (this.closed) {
            return;
        }

        this.closed = true;
        await Promise.allSettled(
            Array.from(this.connections.values(), (connection) => connection.close()),
        );

        this.connections.clear();
    }
}

class StatsSampler {
    private readonly listeners = new Map<(stats: StreamStats) => void, number>();
    private timer?: ReturnType<typeof setInterval>;
    private sampling = false;
    private stopped = false;

    public constructor(private readonly sample: () => Promise<StreamStats | undefined>) {}

    public subscribe(
        listener: (stats: StreamStats) => void,
        options: StreamStatsSubscriptionOptions,
    ): () => void {
        if (this.stopped) {
            return () => {};
        }

        const intervalMs = Math.max(100, options.intervalMs ?? 500);
        this.listeners.set(listener, intervalMs);
        this.schedule();

        if (options.emitImmediately ?? true) {
            void this.sampleOnce();
        }

        let active = true;

        return () => {
            if (!active) {
                return;
            }

            active = false;
            this.listeners.delete(listener);
            this.schedule();
        };
    }

    public stop(): void {
        this.stopped = true;
        this.listeners.clear();

        if (this.timer !== undefined) {
            clearInterval(this.timer);
            this.timer = undefined;
        }
    }

    private schedule(): void {
        if (this.timer !== undefined) {
            clearInterval(this.timer);
            this.timer = undefined;
        }

        if (this.stopped || this.listeners.size === 0) {
            return;
        }

        const intervalMs = Math.min(...this.listeners.values());
        this.timer = setInterval(() => {
            void this.sampleOnce();
        }, intervalMs);
    }

    private async sampleOnce(): Promise<void> {
        if (this.sampling || this.stopped) {
            return;
        }

        this.sampling = true;

        try {
            const stats = await this.sample();
            if (!stats || this.stopped) {
                return;
            }

            for (const listener of this.listeners.keys()) {
                listener(stats);
            }
        } catch {
            // Browser stats can fail transiently while a peer is transitioning.
        } finally {
            this.sampling = false;
        }
    }
}
