import {
    Gateway,
    type GatewayObserver,
    StreamingService,
    type StreamingConnection,
    type Node,
    type NodeEvent,
    type SessionInfo,
    type VideoSettings,
} from "@nictus/sdk";

/** Application-owned WebSocket transport for the gateway byte stream. */
class WebSocketGatewayTransport implements GatewayObserver {
    private readonly socket: WebSocket;
    private readonly outbound: Uint8Array[] = [];
    private readonly messageHandlers = new Set<(message: Uint8Array) => void>();
    private readonly closeHandlers = new Set<() => void>();
    private readonly eventHandler: (event: NodeEvent) => void;
    private readonly closedPromise: Promise<void>;
    private resolveClosed!: () => void;
    private stopped = false;
    private finished = false;

    public constructor(url: string, eventHandler: (event: NodeEvent) => void) {
        this.eventHandler = eventHandler;
        this.closedPromise = new Promise((resolve) => {
            this.resolveClosed = resolve;
        });
        this.socket = new WebSocket(url);
        this.socket.binaryType = "arraybuffer";
        this.socket.addEventListener("open", () => this.flush());
        this.socket.addEventListener("message", (event) => this.handleMessage(event));
        this.socket.addEventListener("error", () => this.socket.close());
        this.socket.addEventListener("close", () => this.handleClose());
    }

    public get closed(): Promise<void> {
        return this.closedPromise;
    }

    public on(name: "message", handler: (message: Uint8Array) => void): void;
    public on(name: "close", handler: () => void): void;
    public on(
        name: "message" | "close",
        handler: ((message: Uint8Array) => void) | (() => void),
    ): void {
        if (name === "message") {
            this.messageHandlers.add(handler as (message: Uint8Array) => void);
        } else {
            this.closeHandlers.add(handler as () => void);
        }
    }

    public emit(name: "event", event: NodeEvent): void;
    public emit(name: "message", message: Uint8Array): void;
    public emit(name: "event" | "message", payload: NodeEvent | Uint8Array): void {
        if (name === "event") {
            this.eventHandler(payload as NodeEvent);

            return;
        }

        this.outbound.push(payload as Uint8Array);
        this.flush();
    }

    public close(): void {
        if (this.stopped) {
            return;
        }

        this.stopped = true;
        this.outbound.length = 0;
        this.socket.close();
        this.finish();
    }

    private handleMessage(event: MessageEvent): void {
        if (this.stopped) {
            return;
        }

        const data = event.data;
        let message: Uint8Array | undefined;

        if (data instanceof ArrayBuffer) {
            message = new Uint8Array(data);
        } else if (ArrayBuffer.isView(data)) {
            message = new Uint8Array(data.buffer, data.byteOffset, data.byteLength).slice();
        }

        if (!message) {
            return;
        }

        for (const handler of this.messageHandlers) {
            handler(message);
        }
    }

    private handleClose(): void {
        this.stopped = true;
        this.finish();
    }

    private finish(): void {
        if (this.finished) {
            return;
        }

        this.finished = true;
        for (const handler of this.closeHandlers) {
            handler();
        }

        this.closeHandlers.clear();
        this.resolveClosed();
    }

    private flush(): void {
        if (this.stopped || this.socket.readyState !== WebSocket.OPEN) {
            return;
        }

        while (this.outbound.length > 0) {
            const message = this.outbound[0];
            const payload = new Uint8Array(message.byteLength);
            payload.set(message);

            try {
                this.socket.send(payload.buffer);
                this.outbound.shift();
            } catch {
                this.socket.close();

                return;
            }
        }
    }
}

interface GatewayClientApi {
    onNodesEvent(handler: (event: NodeEvent) => void): () => void;
    getNodes(): Promise<Node[]>;
    getSessions(): Promise<SessionInfo[]>;
    getSnapshot(nodeId: string): Promise<Uint8Array | undefined>;
    openSession(nodeId: string, settings: VideoSettings): Promise<StreamingConnection>;
    getSession(sessionId: string): StreamingConnection | undefined;
    closeSession(sessionId: string): Promise<void>;
}

class GatewayRuntime implements GatewayClientApi {
    private readonly nodeHandlers = new Set<(event: NodeEvent) => void>();
    private gateway?: Gateway;
    private service?: StreamingService;
    private transport?: WebSocketGatewayTransport;
    private connecting?: Promise<Gateway>;
    private reconnectTimer?: number;
    private reconnectAttempt = 0;
    private generation = 0;
    private closed = false;

    public onNodesEvent(handler: (event: NodeEvent) => void): () => void {
        this.nodeHandlers.add(handler);

        if (this.gateway) {
            void this.gateway
                .getNodes()
                .then((nodes) => handler({ kind: "nodeList", value: { nodes } }))
                .catch(() => this.scheduleReconnect());
        } else {
            void this.ensureGateway().catch(() => this.scheduleReconnect());
        }

        return () => this.nodeHandlers.delete(handler);
    }

    public async getNodes(): Promise<Node[]> {
        return (await this.ensureGateway()).getNodes();
    }

    public async getSessions(): Promise<SessionInfo[]> {
        return (await this.ensureGateway()).getSessions();
    }

    public async getSnapshot(nodeId: string): Promise<Uint8Array | undefined> {
        return (await this.ensureGateway()).getSnapshot(nodeId);
    }

    public async openSession(
        nodeId: string,
        settings: VideoSettings,
    ): Promise<StreamingConnection> {
        await this.ensureGateway();

        return this.service!.connect({
            nodeId,
            video: {
                codec: settings.codec,
                resolution: settings.resolution,
                frameRate: settings.fps,
                bitrateKbps: settings.bitrateKbps,
            },
        });
    }

    public getSession(sessionId: string): StreamingConnection | undefined {
        return this.service?.getConnection(sessionId);
    }

    public async closeSession(sessionId: string): Promise<void> {
        await this.service?.closeConnection(sessionId);
    }

    public dispose(): void {
        this.closed = true;
        this.clearReconnectTimer();
        this.transport?.close();
        void this.service?.close();
        this.gateway?.dispose();
        this.service = undefined;
        this.gateway = undefined;
        this.nodeHandlers.clear();
    }

    private ensureGateway(): Promise<Gateway> {
        if (this.gateway) {
            return Promise.resolve(this.gateway);
        }

        this.connecting ??= this.connect();

        return this.connecting;
    }

    private async connect(): Promise<Gateway> {
        const generation = this.generation;
        const transport = new WebSocketGatewayTransport(
            `${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/api/client/stream`,
            (event) => this.publish(event),
        );
        this.transport = transport;
        const closing = transport.closed.then(() => this.handleDisconnect(transport));

        try {
            const gateway = await Gateway.create(transport);

            if (this.closed || generation !== this.generation) {
                gateway.dispose();
                transport.close();
                await closing;

                throw new Error("gateway connection was replaced");
            }

            this.gateway = gateway;
            this.service = new StreamingService(gateway);
            this.reconnectAttempt = 0;

            return gateway;
        } catch (error) {
            transport.close();
            await closing;
            this.connecting = undefined;
            throw error;
        }
    }

    private handleDisconnect(transport: WebSocketGatewayTransport): void {
        if (this.transport !== transport) {
            return;
        }

        this.transport = undefined;
        void this.service?.close();
        this.gateway?.dispose();
        this.service = undefined;
        this.gateway = undefined;
        this.connecting = undefined;
        this.generation += 1;
        this.scheduleReconnect();
    }

    private scheduleReconnect(): void {
        if (this.closed || this.reconnectTimer !== undefined || this.nodeHandlers.size === 0) {
            return;
        }

        const delay = Math.min(10_000, 1_000 * 2 ** Math.min(this.reconnectAttempt, 4));
        this.reconnectAttempt += 1;
        this.reconnectTimer = window.setTimeout(() => {
            this.reconnectTimer = undefined;
            void this.ensureGateway().catch(() => this.scheduleReconnect());
        }, delay);
    }

    private clearReconnectTimer(): void {
        if (this.reconnectTimer !== undefined) {
            window.clearTimeout(this.reconnectTimer);
            this.reconnectTimer = undefined;
        }
    }

    private publish(event: NodeEvent): void {
        for (const handler of this.nodeHandlers) {
            handler(event);
        }
    }
}

export const gatewayClient = new GatewayRuntime();
