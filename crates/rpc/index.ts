import init, { Rpc as WasmRpc } from "./dist/index.js";

/** Video codec accepted by a streaming profile. */
export type VideoCodec = "h264" | "av1";

/** One output resolution supported by a host. */
export interface VideoResolution {
    width: number;
    height: number;
}

/** Browser-selected video settings for one session. */
export interface VideoSettings {
    codec: VideoCodec;
    resolution: VideoResolution;
    fps: number;
    bitrateKbps: number;
}

/** Video choices advertised by one host. */
export interface VideoCapabilities {
    codecs: VideoCodec[];
    resolutions: VideoResolution[];
    frameRates: number[];
}

/** One STUN or TURN endpoint. */
export interface IceServer {
    urls: string[];
    username?: string;
    credential?: string;
}

/** One SDP description. */
export interface SdpDescription {
    type: "offer" | "answer" | "pranswer" | "rollback";
    sdp: string;
}

/** One ICE candidate. */
export interface IceCandidate {
    candidate: string;
    sdpMid: string;
    sdpMlineIndex: number;
}

/** One WebRTC signaling payload. */
export type Signal =
    | { kind: "offer"; value: SdpDescription }
    | { kind: "answer"; value: SdpDescription }
    | { kind: "iceCandidate"; value: IceCandidate };

/** Public information about one streaming host. */
export interface Node {
    id: string;
    name: string;
    capabilities: VideoCapabilities;
}

/** Immutable server-created session metadata. */
export interface Session {
    id: string;
    node: string;
    settings: VideoSettings;
    iceServers: IceServer[];
}

/** Parameters used to enter one session. */
export interface SessionParams {
    node: string;
    settings: VideoSettings;
}

/** Browser node discovery event. */
export type NodeEvent =
    | { kind: "nodeList"; value: { nodes: Node[] } }
    | { kind: "nodeOnline"; value: { node: Node } }
    | { kind: "nodeUpdated"; value: { node: Node } }
    | { kind: "nodeOffline"; value: { node: string; reason: string } }
    | { kind: "snapshotUpdated"; value: { node: string; revision: number } };

/** One active bidirectional session channel. */
export interface SessionConnection {
    session: Session;
    output: ReadableStream<Signal>;
}

const SESSION_PREFIX = "nictus.session.";

type WasmModule = {
    Rpc: typeof WasmRpc;
    default: typeof init;
};

let modulePromise: Promise<WasmModule> | undefined;

/** Browser facade; JavaScript owns WebSocket while WASM owns yamux. */
class RpcClient {
    private native?: WasmRpc;
    private connecting?: Promise<void>;
    private reconnectTimer?: number;
    private readonly nodeHandlers = new Set<(event: NodeEvent) => void>();
    private readonly sessions = new Map<string, SessionConnection>();
    private nodes?: Node[];

    /** Subscribes to node discovery changes. */
    public onNodesEvent(handler: (event: NodeEvent) => void): () => void {
        this.nodeHandlers.add(handler);
        if (this.nodes) {
            handler({ kind: "nodeList", value: { nodes: this.nodes } });
        }

        void this.ensureConnected().catch(() => {
            this.scheduleReconnect();
        });

        return () => {
            this.nodeHandlers.delete(handler);
        };
    }

    /** Returns the latest JPEG snapshot uploaded by a node. */
    public async getSnapshot(nodeId: string): Promise<Uint8Array | undefined> {
        const response = await fetch(
            `/api/nodes/${encodeURIComponent(nodeId)}/snapshot`,
            {
                cache: "no-store",
            },
        );
        if (response.status === 404) {
            return undefined;
        }
        if (!response.ok) {
            throw new Error(`snapshot request failed with HTTP ${response.status}`);
        }

        return new Uint8Array(await response.arrayBuffer());
    }

    /**
     * Enters one session.
     *
     * Closing or cancelling `input` closes the session. The output stream ends
     * when the node half closes.
     */
    public async onSession(
        params: SessionParams,
        input: ReadableStream<Signal>,
    ): Promise<SessionConnection> {
        await this.ensureConnected();
        const inputTarget = new EventTarget();
        const response = (await this.client().on_session(params, inputTarget)) as {
            session: Session;
            output: EventTarget;
        };
        pipeInput(input, inputTarget);
        const output = outputStream(response.output, () => {
            inputTarget.dispatchEvent(new Event("close"));
        });
        const connection: SessionConnection = {
            session: response.session,
            output: output.pipeThrough(
                new TransformStream({
                    flush: () => {
                        this.sessions.delete(response.session.id);
                        sessionStorage.removeItem(
                            `${SESSION_PREFIX}${response.session.id}`,
                        );
                    },
                }),
            ),
        };

        this.sessions.set(response.session.id, connection);
        sessionStorage.setItem(
            `${SESSION_PREFIX}${response.session.id}`,
            JSON.stringify(response.session),
        );

        return connection;
    }

    /** Returns session metadata previously stored by `onSession`. */
    public getSession(sessionId: string): Session {
        const stored = sessionStorage.getItem(`${SESSION_PREFIX}${sessionId}`);
        if (!stored) {
            throw new Error(`session ${sessionId} is not available in this browser`);
        }

        return JSON.parse(stored) as Session;
    }

    /** Returns an active session channel created by this page. */
    public getSessionConnection(sessionId: string): SessionConnection | undefined {
        return this.sessions.get(sessionId);
    }

    private async ensureConnected(): Promise<void> {
        if (this.native) {
            return;
        }

        this.connecting ??= this.connect();

        try {
            await this.connecting;
        } catch (error) {
            this.connecting = undefined;

            throw error;
        }
    }

    private async connect(): Promise<void> {
        const bridge = new EventTarget();
        const socket = new WebSocket(
            `${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/rpc/ws`,
        );
        socket.binaryType = "arraybuffer";

        await new Promise<void>((resolve, reject) => {
            socket.addEventListener("open", () => resolve(), { once: true });
            socket.addEventListener("error", () => reject(new Error("RPC WebSocket failed")), {
                once: true,
            });
        });

        socket.addEventListener("message", (event) => {
            bridge.dispatchEvent(
                new CustomEvent("message", {
                    detail: new Uint8Array(event.data as ArrayBuffer),
                }),
            );
        });
        bridge.addEventListener("send", (event) => {
            if (socket.readyState === WebSocket.OPEN) {
                socket.send((event as CustomEvent<Uint8Array>).detail.slice().buffer);
            }
        });
        bridge.addEventListener("event", this.handleNodeEvent);
        socket.addEventListener("close", () => {
            this.native = undefined;
            this.connecting = undefined;
            this.scheduleReconnect();
        });

        this.native = await (await loadModule()).Rpc.connect(bridge);
        if (this.reconnectTimer !== undefined) {
            window.clearTimeout(this.reconnectTimer);
            this.reconnectTimer = undefined;
        }
    }

    private client(): WasmRpc {
        if (!this.native) {
            throw new Error("RPC client is not connected");
        }

        return this.native;
    }

    private scheduleReconnect(): void {
        if (this.reconnectTimer !== undefined || this.nodeHandlers.size === 0) {
            return;
        }

        this.reconnectTimer = window.setTimeout(() => {
            this.reconnectTimer = undefined;
            void this.ensureConnected().catch(() => {
                this.scheduleReconnect();
            });
        }, 1000);
    }

    private readonly handleNodeEvent = (event: globalThis.Event): void => {
        const value = (event as CustomEvent<NodeEvent>).detail;
        if (value.kind === "nodeList") {
            this.nodes = value.value.nodes;
        } else if (value.kind === "nodeOnline" || value.kind === "nodeUpdated") {
            const current = this.nodes ?? [];
            const index = current.findIndex((node) => node.id === value.value.node.id);
            this.nodes =
                index >= 0
                    ? current.map((node, candidate) =>
                          candidate === index ? value.value.node : node,
                      )
                    : [...current, value.value.node];
        } else if (value.kind === "nodeOffline") {
            this.nodes = this.nodes?.filter((node) => node.id !== value.value.node);
        }

        for (const handler of this.nodeHandlers) {
            handler(value);
        }
    };
}

function pipeInput(input: ReadableStream<Signal>, target: EventTarget): void {
    const reader = input.getReader();

    void (async () => {
        try {
            while (true) {
                const { done, value } = await reader.read();
                if (done) {
                    break;
                }
                target.dispatchEvent(new CustomEvent("signal", { detail: value }));
            }
        } finally {
            target.dispatchEvent(new Event("close"));
        }
    })();
}

function outputStream(
    target: EventTarget,
    closeInput: () => void,
): ReadableStream<Signal> {
    return new ReadableStream<Signal>({
        start(controller) {
            const onSignal = (event: globalThis.Event) => {
                controller.enqueue((event as CustomEvent<Signal>).detail);
            };
            const onClose = () => {
                cleanup();
                controller.close();
            };
            const cleanup = () => {
                target.removeEventListener("signal", onSignal);
                target.removeEventListener("close", onClose);
            };

            target.addEventListener("signal", onSignal);
            target.addEventListener("close", onClose);
        },
        cancel() {
            closeInput();
            target.dispatchEvent(new Event("close"));
        },
    });
}

async function loadModule(): Promise<WasmModule> {
    modulePromise ??= (async () => {
        await init();
        return { Rpc: WasmRpc, default: init };
    })();

    return modulePromise;
}

/** Global singleton used by every renderer service. */
export const rpc = new RpcClient();
