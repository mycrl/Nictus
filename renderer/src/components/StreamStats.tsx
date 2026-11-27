import { useTranslation } from "react-i18next";

import type { Session } from "@nictus/rpc";
import type { StreamStats } from "../services/streaming";

export type StatsMode = "off" | "compact" | "full";

export function StreamStatsOverlay({
    mode,
    stats,
    session,
    connectionState,
}: {
    mode: Exclude<StatsMode, "off">;
    stats?: StreamStats;
    session: Session;
    connectionState: RTCPeerConnectionState;
}) {
    const { t } = useTranslation();
    const active =
        connectionState === "connected"
            ? "bg-emerald-400"
            : connectionState === "failed" ||
                connectionState === "disconnected" ||
                connectionState === "closed"
              ? "bg-rose-400"
              : "bg-amber-400";

    if (mode === "compact") {
        return (
            <div className='pointer-events-none absolute top-2 left-1/2 z-10 -translate-x-1/2'>
                <div className='flex items-center gap-3 bg-black/55 px-2.5 py-1 text-[9px] tracking-[0.06em] text-zinc-300 uppercase shadow-lg backdrop-blur-md'>
                    <span className={`h-1.5 w-1.5 ${active}`} title={connectionState} />
                    <span>{formatLatency(stats?.latencyMs)}</span>
                    <span>{formatFps(stats?.framesPerSecond)}</span>
                    <span>{formatBitrate(stats?.bitrateKbps)}</span>
                </div>
            </div>
        );
    }

    return (
        <div className='pointer-events-none absolute top-2 left-1/2 z-10 max-w-[calc(100vw-24px)] -translate-x-1/2'>
            <div className='flex flex-wrap items-center justify-center gap-x-4 gap-y-1 bg-black/55 px-3 py-1.5 text-[9px] tracking-[0.05em] text-zinc-400 uppercase shadow-lg backdrop-blur-md'>
                <StatusItem active={active} label={connectionState} value='' />
                <StatusItem
                    label={t("stream.stats.latency")}
                    value={formatLatency(stats?.latencyMs)}
                />
                <StatusItem
                    label={t("stream.stats.rtt")}
                    value={formatLatency(stats?.roundTripMs)}
                />
                <StatusItem
                    label={t("stream.stats.video")}
                    value={formatFps(stats?.framesPerSecond)}
                />
                <StatusItem
                    label={t("stream.stats.rate")}
                    value={formatBitrate(stats?.bitrateKbps)}
                />
                <StatusItem
                    label={t("stream.stats.jitter")}
                    value={formatLatency(stats?.jitterMs)}
                />
                <StatusItem
                    label={t("stream.stats.packetLoss")}
                    value={formatPercent(stats?.packetLossPercent)}
                />
                <StatusItem
                    label={t("stream.codec")}
                    value={session.settings.codec.toUpperCase()}
                />
                <StatusItem
                    label={t("stream.frame")}
                    value={`${session.settings.resolution.width}×${session.settings.resolution.height}`}
                />
            </div>
        </div>
    );
}

function StatusItem({
    label,
    value,
    active,
}: {
    label: string;
    value: string;
    active?: string;
}) {
    return (
        <span className='flex items-center gap-1.5 whitespace-nowrap'>
            {active && <span className={`h-1.5 w-1.5 ${active}`} />}
            <span className='text-zinc-600'>{label}</span>
            {value && <span className='text-zinc-200 normal-case'>{value}</span>}
        </span>
    );
}

function formatLatency(value?: number): string {
    return value && value > 0 ? `${value.toFixed(1)} ms` : "--";
}

function formatFps(value?: number): string {
    return value && value > 0 ? `${value.toFixed(0)} fps` : "-- fps";
}

function formatBitrate(value?: number): string {
    if (!value || value <= 0) {
        return "--";
    }

    return value >= 1000 ? `${(value / 1000).toFixed(1)} Mbps` : `${value.toFixed(0)} Kbps`;
}

function formatPercent(value?: number): string {
    return value !== undefined ? `${value.toFixed(1)}%` : "--";
}
