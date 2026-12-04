import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router-dom";

import {
    type Node,
    type NodeEvent,
    type SessionInfo,
    type VideoCodec,
    type VideoResolution,
    type VideoSettings,
} from "@nictus/sdk";
import { LanguageSwitcher } from "../components/LanguageSwitcher";
import { gatewayClient } from "../services/gateway";

const fieldClass =
    "h-8 min-w-0 border border-zinc-800 bg-zinc-950 px-2 font-mono text-[11px] text-zinc-200 outline-none transition-colors focus:border-amber-400 disabled:cursor-not-allowed disabled:text-zinc-600";

export default function NodesPage() {
    const { i18n, t } = useTranslation();
    const navigate = useNavigate();
    const [nodes, setNodes] = useState<Node[]>([]);
    const [sessions, setSessions] = useState<SessionInfo[]>([]);
    const [error, setError] = useState<string>();
    const [connecting, setConnecting] = useState<string>();
    const [loaded, setLoaded] = useState(false);
    const [lastSync, setLastSync] = useState<Date>();
    const [snapshots, setSnapshots] = useState<Map<string, string>>(new Map());
    const objectUrls = useRef(new Map<string, string>());

    useEffect(() => {
        let active = true;

        const applyNodes = (next: Node[]) => {
            const ids = new Set(next.map((node) => node.id));

            for (const [id, url] of objectUrls.current) {
                if (!ids.has(id)) {
                    URL.revokeObjectURL(url);
                    objectUrls.current.delete(id);
                }
            }

            setNodes(next);
            setSnapshots(new Map(objectUrls.current));
        };

        const refreshSnapshot = async (nodeId: string) => {
            try {
                const snapshot = await gatewayClient.getSnapshot(nodeId);
                if (!active || !snapshot) {
                    return;
                }

                const previous = objectUrls.current.get(nodeId);
                const url = URL.createObjectURL(
                    new Blob([snapshot.buffer as ArrayBuffer], {
                        type: snapshotMime(snapshot),
                    }),
                );
                objectUrls.current.set(nodeId, url);
                if (previous) {
                    URL.revokeObjectURL(previous);
                }

                setSnapshots(new Map(objectUrls.current));
            } catch {
                // The node may disappear while its snapshot is being fetched.
            }
        };

        const handle = (event: NodeEvent) => {
            if (!active) {
                return;
            }

            setLastSync(new Date());
            setError(undefined);
            setLoaded(true);

            if (event.kind === "nodeList") {
                applyNodes(event.value.nodes);

                for (const node of event.value.nodes) {
                    void refreshSnapshot(node.id);
                }
            } else if (event.kind === "nodeOnline") {
                setNodes((current) => [
                    ...current.filter((node) => node.id !== event.value.node.id),
                    event.value.node,
                ]);
                void refreshSnapshot(event.value.node.id);
            } else if (event.kind === "nodeUpdated") {
                setNodes((current) =>
                    current.map((node) =>
                        node.id === event.value.node.id ? event.value.node : node,
                    ),
                );
            } else if (event.kind === "nodeOffline") {
                setNodes((current) => current.filter((node) => node.id !== event.value.node));

                const url = objectUrls.current.get(event.value.node);
                if (url) {
                    URL.revokeObjectURL(url);
                    objectUrls.current.delete(event.value.node);
                    setSnapshots(new Map(objectUrls.current));
                }
            } else if (event.kind === "snapshotUpdated") {
                void refreshSnapshot(event.value.node);
            }
        };
        const unsubscribe = gatewayClient.onNodesEvent(handle);

        return () => {
            active = false;
            unsubscribe();

            for (const url of objectUrls.current.values()) {
                URL.revokeObjectURL(url);
            }
            objectUrls.current.clear();
        };
    }, []);

    useEffect(() => {
        let active = true;

        void gatewayClient
            .getSessions()
            .then((current) => {
                if (active) {
                    setSessions(current);
                }
            })
            .catch(() => {});

        return () => {
            active = false;
        };
    }, []);

    const connect = async (node: Node, settings: VideoSettings) => {
        setConnecting(node.id);
        setError(undefined);

        try {
            const session = await gatewayClient.openSession(node.id, settings);
            navigate(`/stream/${session.id}`);
        } catch (reason) {
            await gatewayClient.getSessions().then(setSessions).catch(() => {});
            setError(String(reason));
        } finally {
            setConnecting(undefined);
        }
    };

    const syncTime =
        lastSync?.toLocaleTimeString(i18n.resolvedLanguage ?? "en", {
            hour12: false,
        }) ?? "--:--:--";
    const occupiedNodes = new Map(sessions.map((session) => [session.node, session]));

    return (
        <main className='min-h-screen bg-[#080a0b] font-mono text-zinc-200 selection:bg-amber-400 selection:text-black'>
            <div className='mx-auto flex min-h-screen w-full max-w-7xl flex-col'>
                <header className='flex min-h-14 flex-wrap items-center justify-between gap-3 border-b border-zinc-800 px-4 py-2 sm:px-6'>
                    <div className='flex min-w-0 items-baseline gap-3'>
                        <h1 className='truncate font-sans text-base font-semibold text-zinc-100'>
                            {t("nodes.title")}
                        </h1>
                        <span className='text-[11px] text-zinc-500'>
                            {nodes.length} {t("nodes.metric.nodes")}
                        </span>
                        <span className='text-[11px] text-zinc-500'>
                            {sessions.length} {t("nodes.metric.sessions")}
                        </span>
                    </div>

                    <div className='flex items-center gap-4 text-[10px] tracking-[0.12em] text-zinc-500 uppercase'>
                        <span className='text-emerald-400'>{t("nodes.liveGateway")}</span>
                        <span className='hidden sm:inline'>
                            {t("nodes.metric.sync")} {syncTime}
                        </span>
                        <LanguageSwitcher />
                    </div>
                </header>

                {error && (
                    <div className='flex items-center gap-3 border-b border-rose-950 bg-rose-950/20 px-4 py-2 text-xs text-rose-300 sm:px-6'>
                        <span className='text-[10px] font-semibold tracking-widest text-rose-500 uppercase'>
                            {t("nodes.error")}
                        </span>
                        <span className='min-w-0 truncate'>{error}</span>
                    </div>
                )}

                <section className='flex-1'>
                    {!loaded ? (
                        <div className='px-4 py-8 text-xs text-zinc-500 sm:px-6'>
                            {t("nodes.scanning")}
                        </div>
                    ) : nodes.length === 0 && !error ? (
                        <div className='px-4 py-10 sm:px-6'>
                            <div className='text-sm text-zinc-300'>{t("nodes.noSystems")}</div>
                            <p className='mt-1 text-xs text-zinc-500'>{t("nodes.noLiveNodes")}</p>
                        </div>
                    ) : (
                        <div className='divide-y divide-zinc-800/80'>
                            {nodes.map((node) => (
                                <NodeRow
                                    key={node.id}
                                    node={node}
                                    snapshot={snapshots.get(node.id)}
                                    session={occupiedNodes.get(node.id)}
                                    connecting={connecting === node.id}
                                    onConnect={connect}
                                />
                            ))}
                        </div>
                    )}
                </section>
            </div>
        </main>
    );
}

function codecName(codec: VideoCodec): string {
    switch (codec) {
        case "av1":
            return "AV1";
        case "hevc":
            return "H.265";
        default:
            return "H.264";
    }
}

function formatResolution(resolution: VideoResolution): string {
    return `${resolution.width} × ${resolution.height}`;
}

function snapshotMime(snapshot: Uint8Array): string {
    return snapshot[0] === 0xff && snapshot[1] === 0xd8 ? "image/jpeg" : "image/svg+xml";
}

interface NodeRowProps {
    node: Node;
    snapshot?: string;
    session?: SessionInfo;
    connecting: boolean;
    onConnect: (node: Node, settings: VideoSettings) => Promise<void>;
}

function NodeRow({ node, snapshot, session, connecting, onConnect }: NodeRowProps) {
    const { t } = useTranslation();
    const [codec, setCodec] = useState<VideoCodec>(node.capabilities.codecs[0] ?? "h264");
    const [resolutionIndex, setResolutionIndex] = useState(0);
    const [fps, setFps] = useState(node.capabilities.frameRates[0] ?? 0);
    const [bitrateKbps, setBitrateKbps] = useState(12000);
    const selectedCodec = node.capabilities.codecs.includes(codec)
        ? codec
        : node.capabilities.codecs[0];
    const selectedResolution =
        node.capabilities.resolutions[resolutionIndex] ?? node.capabilities.resolutions[0];
    const selectedResolutionIndex = node.capabilities.resolutions[resolutionIndex]
        ? resolutionIndex
        : 0;
    const selectedFps = node.capabilities.frameRates.includes(fps)
        ? fps
        : node.capabilities.frameRates[0];
    const canConnect =
        selectedCodec !== undefined &&
        selectedResolution !== undefined &&
        selectedFps !== undefined &&
        selectedFps > 0 &&
        bitrateKbps > 0 &&
        !session &&
        !connecting;

    const connect = () => {
        if (session || !selectedCodec || !selectedResolution || !selectedFps) {
            return;
        }

        void onConnect(node, {
            codec: selectedCodec,
            resolution: selectedResolution,
            fps: selectedFps,
            bitrateKbps,
        });
    };

    return (
        <article className='px-4 py-3 transition-colors hover:bg-zinc-900/40 sm:px-6'>
            <div className='flex flex-wrap items-center gap-3'>
                <div className='relative h-[63px] w-28 shrink-0 overflow-hidden border border-zinc-800 bg-black'>
                    {snapshot ? (
                        <img
                            className='h-full w-full object-cover'
                            src={snapshot}
                            alt={node.name}
                        />
                    ) : (
                        <span className='flex h-full items-center justify-center text-[9px] tracking-[0.12em] text-zinc-700 uppercase'>
                            {t("nodes.noPreview")}
                        </span>
                    )}
                </div>

                <div className='min-w-0 flex-1'>
                    <div className='flex min-w-0 items-center gap-2'>
                        <span
                            className={`h-1.5 w-1.5 shrink-0 ${session ? "bg-amber-400" : "bg-emerald-400"}`}
                        />
                        <h2 className='truncate font-sans text-sm font-semibold text-zinc-100'>
                            {node.name}
                        </h2>
                        {session && (
                            <span className='shrink-0 border border-amber-900 bg-amber-950/40 px-1.5 py-0.5 text-[9px] tracking-[0.12em] text-amber-300 uppercase'>
                                {t("nodes.occupied")}
                            </span>
                        )}
                    </div>
                    <p className='mt-0.5 truncate text-[10px] text-zinc-600'>{node.id}</p>
                    {session && (
                        <p className='mt-0.5 truncate text-[10px] text-amber-500/80'>
                            {t("nodes.session")}: {session.id}
                        </p>
                    )}
                    <div className='mt-1 flex flex-wrap gap-x-4 gap-y-1 text-[10px] text-zinc-500'>
                        <span>
                            {t("nodes.codec")}:{" "}
                            {node.capabilities.codecs.map(codecName).join(" / ") || "—"}
                        </span>
                        <span>
                            {t("nodes.resolution")}:{" "}
                            {node.capabilities.resolutions.map(formatResolution).join(" / ") || "—"}
                        </span>
                        <span>
                            {t("nodes.frameRate")}:{" "}
                            {node.capabilities.frameRates
                                .map((value) => `${value} FPS`)
                                .join(" / ") || "—"}
                        </span>
                    </div>
                </div>

                <form
                    className='flex w-full flex-wrap items-center gap-2 xl:w-auto'
                    onSubmit={(event) => {
                        event.preventDefault();
                        connect();
                    }}
                >
                    <select
                        aria-label={t("nodes.codec")}
                        className={`${fieldClass} w-24`}
                        value={selectedCodec ?? ""}
                        disabled={Boolean(session) || node.capabilities.codecs.length === 0}
                        onChange={(event) => setCodec(event.target.value as VideoCodec)}
                    >
                        {node.capabilities.codecs.map((value) => (
                            <option key={value} value={value}>
                                {codecName(value)}
                            </option>
                        ))}
                    </select>

                    <select
                        aria-label={t("nodes.resolution")}
                        className={`${fieldClass} w-28`}
                        value={
                            node.capabilities.resolutions.length > 0 ? selectedResolutionIndex : ""
                        }
                        disabled={Boolean(session) || node.capabilities.resolutions.length === 0}
                        onChange={(event) => setResolutionIndex(Number(event.target.value))}
                    >
                        {node.capabilities.resolutions.map((resolution, index) => (
                            <option key={formatResolution(resolution)} value={index}>
                                {formatResolution(resolution)}
                            </option>
                        ))}
                    </select>

                    <select
                        aria-label={t("nodes.frameRate")}
                        className={`${fieldClass} w-20`}
                        value={selectedFps ?? ""}
                        disabled={Boolean(session) || node.capabilities.frameRates.length === 0}
                        onChange={(event) => setFps(Number(event.target.value))}
                    >
                        {node.capabilities.frameRates.map((value) => (
                            <option key={value} value={value}>
                                {value} FPS
                            </option>
                        ))}
                    </select>

                    <div className='relative'>
                        <input
                            aria-label={t("nodes.bitrate")}
                            className={`${fieldClass} w-28 pr-10`}
                            type='number'
                            min={1}
                            value={bitrateKbps}
                            disabled={Boolean(session)}
                            onChange={(event) => setBitrateKbps(Number(event.target.value))}
                        />
                        <span className='pointer-events-none absolute top-1/2 right-2 -translate-y-1/2 text-[8px] text-zinc-600'>
                            KBPS
                        </span>
                    </div>

                    <button
                        className='h-8 min-w-20 border border-amber-300 bg-amber-400 px-3 text-[10px] font-bold tracking-[0.1em] text-black uppercase transition-colors hover:bg-amber-300 disabled:cursor-not-allowed disabled:border-zinc-800 disabled:bg-zinc-900 disabled:text-zinc-600'
                        type='submit'
                        disabled={!canConnect}
                    >
                        {session
                            ? t("nodes.occupied")
                            : connecting
                              ? t("nodes.negotiating")
                              : t("nodes.connect")}
                    </button>
                </form>
            </div>
        </article>
    );
}
