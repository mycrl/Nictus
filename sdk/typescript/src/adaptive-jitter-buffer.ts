/** Adaptive target for the browser's inbound jitter buffer. */
export interface AdaptiveJitterBufferOptions {
    /**
     * Whether adaptation is enabled.
     *
     * Defaults to `true`, starting at `minTargetMs` and adjusting only when
     * observed buffering pressure changes.
     */
    enabled?: boolean;
    /** Lowest target in milliseconds. Defaults to `0`. */
    minTargetMs?: number;
    /** Highest target in milliseconds. Defaults to `80`. */
    maxTargetMs?: number;
    /** Amount added or removed per adjustment in milliseconds. Defaults to `10`. */
    stepMs?: number;
    /** Statistics sampling interval in milliseconds. Defaults to `1000`. */
    sampleIntervalMs?: number;
    /** Stable time before reducing the target in milliseconds. Defaults to `5000`. */
    stableMs?: number;
}

/** Cumulative RTC stats needed by the adaptive jitter-buffer controller. */
export interface JitterBufferStatsSample {
    /** Monotonic client timestamp in milliseconds. */
    timestampMs: number;
    /** Cumulative received video frames. */
    framesReceived: number;
    /** Cumulative frames dropped before decoding. */
    framesDropped: number;
    /** Cumulative freeze events. */
    freezeCount: number;
    /** Cumulative seconds spent in the jitter buffer. */
    jitterBufferDelay: number;
    /** Cumulative frames emitted from the jitter buffer. */
    jitterBufferEmittedCount: number;
    /** Cumulative network-driven minimum jitter-buffer delay in seconds. */
    jitterBufferMinimumDelay: number;
}

type LowLatencyReceiver = RTCRtpReceiver & {
    jitterBufferTarget?: number;
    playoutDelayHint?: number;
};

interface ResolvedAdaptiveJitterBufferOptions {
    minTargetMs: number;
    maxTargetMs: number;
    stepMs: number;
    sampleIntervalMs: number;
    stableMs: number;
}

type PreviousStats = Omit<JitterBufferStatsSample, "timestampMs">;

/**
 * Owns adaptive jitter-buffer targets across the receivers of one session.
 *
 * The controller starts at the configured minimum, increases after decoder
 * drops, freezes, or sustained minimum-buffer pressure, and slowly returns to
 * the minimum after a stable period.
 */
export class AdaptiveJitterBufferController {
    private readonly options?: ResolvedAdaptiveJitterBufferOptions;
    private readonly receivers = new Set<LowLatencyReceiver>();
    private previousStats?: PreviousStats;
    private timer?: ReturnType<typeof setInterval>;
    private targetMs = 0;
    private stableSinceMs = 0;
    private pressureSamples = 0;
    private closed = false;

    public constructor(
        options: AdaptiveJitterBufferOptions | undefined,
        private readonly requestSample: () => Promise<unknown>,
    ) {
        if (!(options?.enabled ?? true)) {
            return;
        }

        const minTargetMs = clampMilliseconds(options?.minTargetMs, 0, 0, 4000);
        const maxTargetMs = clampMilliseconds(options?.maxTargetMs, 80, minTargetMs, 4000);

        this.options = {
            minTargetMs,
            maxTargetMs,
            stepMs: clampMilliseconds(options?.stepMs, 10, 1, 1000),
            sampleIntervalMs: clampMilliseconds(options?.sampleIntervalMs, 1000, 100, 10000),
            stableMs: clampMilliseconds(options?.stableMs, 5000, 1000, 60000),
        };

        this.targetMs = minTargetMs;
    }

    /** Requested target in milliseconds, or `null` when adaptation is disabled. */
    public get requestedTargetMs(): number | null {
        return this.options ? this.targetMs : null;
    }

    /** Adds one receiver and starts periodic sampling after the first receiver. */
    public addReceiver(receiver: RTCRtpReceiver): void {
        if (!this.options || this.closed || !("jitterBufferTarget" in receiver)) {
            return;
        }

        const lowLatencyReceiver = receiver as LowLatencyReceiver;
        this.receivers.add(lowLatencyReceiver);
        this.setTarget(this.targetMs);

        if ("playoutDelayHint" in receiver) {
            receiver.playoutDelayHint = 0;
        }

        this.start();
    }

    /** Applies one cumulative statistics sample. */
    public observe(sample: JitterBufferStatsSample): void {
        if (!this.options || this.closed) {
            return;
        }

        const previous = this.previousStats;
        this.previousStats = {
            framesReceived: sample.framesReceived,
            framesDropped: sample.framesDropped,
            freezeCount: sample.freezeCount,
            jitterBufferDelay: sample.jitterBufferDelay,
            jitterBufferEmittedCount: sample.jitterBufferEmittedCount,
            jitterBufferMinimumDelay: sample.jitterBufferMinimumDelay,
        };

        if (!previous) {
            return;
        }

        const receivedDelta = Math.max(0, sample.framesReceived - previous.framesReceived);
        const droppedDelta = Math.max(0, sample.framesDropped - previous.framesDropped);
        const freezeDelta = Math.max(0, sample.freezeCount - previous.freezeCount);
        const emittedDelta = Math.max(
            0,
            sample.jitterBufferEmittedCount - previous.jitterBufferEmittedCount,
        );
        const minimumDelayDelta = Math.max(
            0,
            sample.jitterBufferMinimumDelay - previous.jitterBufferMinimumDelay,
        );
        const minimumDelayMs = emittedDelta > 0 ? (minimumDelayDelta / emittedDelta) * 1000 : 0;

        if (receivedDelta > 0 && (droppedDelta > 0 || freezeDelta > 0)) {
            this.pressureSamples = 0;
            this.setTarget(Math.min(this.options.maxTargetMs, this.targetMs + this.options.stepMs));
            this.stableSinceMs = sample.timestampMs;

            return;
        }

        if (receivedDelta > 0 && minimumDelayMs > this.targetMs + this.options.stepMs / 2) {
            this.pressureSamples += 1;
            if (this.pressureSamples >= 2) {
                this.pressureSamples = 0;
                this.setTarget(
                    Math.min(this.options.maxTargetMs, this.targetMs + this.options.stepMs),
                );
                this.stableSinceMs = sample.timestampMs;

                return;
            }
        } else {
            this.pressureSamples = 0;
        }

        if (this.stableSinceMs === 0) {
            this.stableSinceMs = sample.timestampMs;
        }

        const canReduce =
            minimumDelayMs <= this.targetMs + this.options.stepMs / 2 || minimumDelayMs === 0;
        if (
            canReduce &&
            this.targetMs > this.options.minTargetMs &&
            sample.timestampMs - this.stableSinceMs >= this.options.stableMs
        ) {
            this.setTarget(Math.max(this.options.minTargetMs, this.targetMs - this.options.stepMs));
            this.stableSinceMs = sample.timestampMs;
        }
    }

    /** Stops sampling and releases all receiver references. */
    public close(): void {
        this.closed = true;
        if (this.timer !== undefined) {
            clearInterval(this.timer);
            this.timer = undefined;
        }

        this.receivers.clear();
        this.previousStats = undefined;
    }

    private start(): void {
        if (!this.options || this.closed || this.timer !== undefined || this.receivers.size === 0) {
            return;
        }

        this.timer = setInterval(() => {
            void this.requestSample().catch(() => {});
        }, this.options.sampleIntervalMs);
    }

    private setTarget(targetMs: number): void {
        this.targetMs = clampMilliseconds(targetMs, 0, 0, 4000);

        for (const receiver of this.receivers) {
            try {
                receiver.jitterBufferTarget = this.targetMs;
            } catch {
                // Feature detection can succeed while a browser rejects a value
                // during a transient receiver state.
            }
        }
    }
}

function clampMilliseconds(
    value: number | undefined,
    fallback: number,
    minimum: number,
    maximum: number,
): number {
    const resolved = Number.isFinite(value) ? (value as number) : fallback;

    return Math.min(maximum, Math.max(minimum, resolved));
}
