import {
    gateway,
    type NodeEvent,
    type Session,
    type SessionParams,
    type Signal,
} from "@nictus/gateway";

interface GatewayClientApi {
    onNodesEvent(handler: (event: NodeEvent) => void): () => void;
    getSnapshot(nodeId: string): Promise<Uint8Array | undefined>;
    openSession(params: SessionParams): Promise<Session>;
    getSession(sessionId: string): Session;
    watchSession(
        sessionId: string,
        handler: (signal: Signal) => void,
        closed: () => void,
    ): () => void;
    sendSignal(sessionId: string, signal: Signal): Promise<void>;
    closeSession(sessionId: string): Promise<void>;
}

const writers = new Map<string, WritableStreamDefaultWriter<Signal>>();

export const gatewayClient: GatewayClientApi = {
    onNodesEvent(handler) {
        return gateway.onNodesEvent(handler);
    },

    getSnapshot(nodeId) {
        return gateway.getSnapshot(nodeId);
    },

    async openSession(params) {
        const input = new TransformStream<Signal, Signal>();
        const connection = await gateway.onSession(params, input.readable);
        writers.set(connection.session.id, input.writable.getWriter());

        return connection.session;
    },

    getSession(sessionId) {
        return gateway.getSession(sessionId);
    },

    watchSession(sessionId, handler, closed) {
        const connection = gateway.getSessionConnection(sessionId);
        if (!connection) {
            closed();

            return () => {};
        }

        const reader = connection.output.getReader();
        let active = true;
        void (async () => {
            try {
                while (active) {
                    const { done, value } = await reader.read();
                    if (done) {
                        break;
                    }

                    handler(value);
                }
            } finally {
                if (active) {
                    closed();
                }
            }
        })();

        return () => {
            active = false;
            void reader.cancel();
        };
    },

    async sendSignal(sessionId, signal) {
        await writers.get(sessionId)?.write(signal);
    },

    async closeSession(sessionId) {
        const writer = writers.get(sessionId);
        writers.delete(sessionId);
        await writer?.close();
    },
};
