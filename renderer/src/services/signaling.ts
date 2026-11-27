import type { IceCandidate, SdpDescription, Signal } from "@nictus/gateway";
import { gatewayClient } from "./gateway";

type SignalKind = Signal["kind"];
type SignalValue = Signal["value"];
type SignalHandler = (value: SignalValue) => Promise<void> | void;

/** Owns browser signaling and the session event subscription. */
export class SignalingService {
    private readonly sessionId: string;
    private readonly handlers = new Map<SignalKind, Set<SignalHandler>>();
    private unsubscribe?: () => void;
    private closed = false;

    public constructor(sessionId: string) {
        this.sessionId = sessionId;
    }

    /** Registers one signal handler and returns an unsubscribe callback. */
    public on(kind: SignalKind, handler: SignalHandler): () => void {
        const handlers = this.handlers.get(kind) ?? new Set<SignalHandler>();
        handlers.add(handler);
        this.handlers.set(kind, handlers);

        return () => {
            handlers.delete(handler);
            if (handlers.size === 0) {
                this.handlers.delete(kind);
            }
        };
    }

    /** Starts consuming the dedicated event stream. */
    public start(): void {
        if (this.closed || this.unsubscribe) {
            return;
        }

        this.unsubscribe = gatewayClient.watchSession(
            this.sessionId,
            (signal) => {
                this.handleSignal(signal);
            },
            () => {
                this.finish();
            },
        );
    }

    /** Sends the initial browser offer. */
    public async emitOffer(description: SdpDescription): Promise<void> {
        await this.emit({ kind: "offer", value: description });
    }

    /** Sends the browser answer. */
    public async emitAnswer(description: SdpDescription): Promise<void> {
        await this.emit({ kind: "answer", value: description });
    }

    /** Sends one trickled browser ICE candidate. */
    public async emitIceCandidate(candidate: IceCandidate): Promise<void> {
        await this.emit({ kind: "iceCandidate", value: candidate });
    }

    /** Closes signaling and the server-side session. */
    public async close(): Promise<void> {
        if (this.closed) {
            return;
        }

        this.closed = true;
        this.unsubscribe?.();
        this.unsubscribe = undefined;
        this.handlers.clear();

        try {
            await gatewayClient.closeSession(this.sessionId);
        } catch {
            // The session may already have expired.
        }
    }

    private async emit(signal: Signal): Promise<void> {
        if (this.closed) {
            return;
        }

        await gatewayClient.sendSignal(this.sessionId, signal);
    }

    private handleSignal(signal: Signal): void {
        if (this.closed) {
            return;
        }

        const handlers = this.handlers.get(signal.kind);
        if (!handlers) {
            return;
        }

        for (const handler of handlers) {
            Promise.resolve(handler(signal.value)).catch(() => {
                // A single failed WebRTC signal must not stop the stream.
            });
        }
    }

    private finish(): void {
        this.closed = true;
        this.unsubscribe?.();
        this.unsubscribe = undefined;
        this.handlers.clear();
    }
}
