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

import { InputController, type InputControllerOptions, type MouseMode } from "./input";
import {
    StreamingSession,
    type StreamStats,
    type StreamingRtcConfiguration,
    type StreamingSessionOptions,
} from "./session";

/** Transport abstraction implemented by the embedding application. */
export type Transport = GatewayObserver;

export { Gateway, StreamingSession };
export type {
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
    StreamStats,
    StreamingRtcConfiguration,
    StreamingSessionOptions,
    VideoCapabilities,
    VideoCodec,
    VideoResolution,
    VideoSettings,
};

/** DOM input options accepted by the high-level connection facade. */
export type StreamingInputOptions = Omit<InputControllerOptions, "element" | "send">;

/** Options for one high-level streaming connection. */
export interface StreamingConnectionOptions {
    /** WebRTC peer-connection options. */
    session?: StreamingSessionOptions;
    /** Optional DOM input behavior applied when an input element is attached. */
    input?: StreamingInputOptions;
}

/**
 * High-level session facade combining WebRTC and optional browser input.
 *
 * Media rendering remains an application concern through {@link mediaStream}.
 * Input is enabled only after the caller attaches an element.
 */
export class StreamingConnection extends EventTarget {
    /** Low-level WebRTC and signaling session. */
    public readonly stream: StreamingSession;

    private input?: InputController;
    private inputElement?: HTMLElement;
    private inputOptions: StreamingInputOptions;
    private inputCleanup?: () => void;
    private controlEnabled = false;
    private mouseMode: MouseMode = "absolute";
    private closed = false;

    private constructor(stream: StreamingSession, options: StreamingConnectionOptions) {
        super();
        this.stream = stream;
        this.inputOptions = options.input ?? {};
        this.stream.addEventListener("connectionstatechange", (event) => {
            this.dispatchEvent(
                new CustomEvent<RTCPeerConnectionState>("connectionstatechange", {
                    detail: (event as CustomEvent<RTCPeerConnectionState>).detail,
                }),
            );
        });
        this.stream.addEventListener("close", () => {
            void this.close();
        });
        document.addEventListener("pointerlockchange", this.handlePointerLockChange);
    }

    /** Opens one gateway session and wraps it with optional input control. */
    static async open(
        gateway: Gateway,
        params: SessionParams,
        options: StreamingConnectionOptions = {},
    ): Promise<StreamingConnection> {
        return new StreamingConnection(
            await StreamingSession.open(gateway, params, options.session),
            options,
        );
    }

    /** Server-created session metadata. */
    public get session(): Session {
        return this.stream.session;
    }

    /** Inbound media tracks. */
    public get mediaStream(): MediaStream {
        return this.stream.mediaStream;
    }

    /** Input data channel managed together with the session. */
    public get inputChannel(): RTCDataChannel {
        return this.stream.inputChannel;
    }

    /** Current peer-connection state. */
    public get connectionState(): RTCPeerConnectionState {
        return this.stream.connectionState;
    }

    /** Attaches the DOM element used for keyboard and pointer input. */
    public attachInput(
        element: HTMLElement,
        options: StreamingInputOptions = this.inputOptions,
    ): void {
        this.detachInput();
        this.inputElement = element;
        this.inputOptions = options;
        this.syncInput();
    }

    /** Detaches and stops DOM input without closing the stream. */
    public detachInput(): void {
        this.inputCleanup?.();
        this.inputCleanup = undefined;
        this.input?.stop();
        this.input = undefined;
        this.inputElement = undefined;
    }

    /** Enables or disables browser-to-node input. */
    public setControlEnabled(enabled: boolean): void {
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

    /** Selects desktop or relative game mouse input. */
    public setMouseMode(mode: MouseMode): void {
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

    /** Encoded input sent directly without the optional InputController. */
    public sendInput(message: Uint8Array): boolean {
        return this.stream.sendInput(message);
    }

    /** Returns current inbound video and network statistics. */
    public getStats(): Promise<StreamStats | undefined> {
        return this.stream.getStats();
    }

    /** Closes input, WebRTC, signaling, and the server-side session. */
    public async close(): Promise<void> {
        if (this.closed) {
            return;
        }

        this.closed = true;
        document.removeEventListener("pointerlockchange", this.handlePointerLockChange);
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
                this.controlEnabled = false;
                this.dispatchEvent(
                    new CustomEvent<boolean>("controlchange", {
                        detail: false,
                    }),
                );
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

    private readonly handlePointerLockChange = (): void => {
        if (document.pointerLockElement === this.inputElement || this.mouseMode !== "relative") {
            return;
        }

        this.setMouseMode("absolute");
    };
}

/**
 * High-level streaming SDK facade.
 *
 * It owns streaming connections and optional browser input. Gateway RPC
 * lifecycle remains the application's responsibility.
 */
export class StreamingService {
    private readonly connections = new Map<string, StreamingConnection>();
    private closed = false;

    /** Opens and tracks one high-level streaming connection. */
    public async openConnection(
        gateway: Gateway,
        params: SessionParams,
        options: StreamingConnectionOptions = {},
    ): Promise<StreamingConnection> {
        if (this.closed) {
            throw new Error("streaming service is closed");
        }

        const connection = await StreamingConnection.open(gateway, params, options);
        this.connections.set(connection.session.id, connection);
        connection.addEventListener("close", () => {
            this.connections.delete(connection.session.id);
        });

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

    /** Closes every tracked streaming connection. */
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
