import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useParams } from "react-router-dom";

import type { Session } from "@nictus/gateway";
import { LanguageSwitcher } from "../components/LanguageSwitcher";
import { StreamControls } from "../components/StreamControls";
import { StreamStatsOverlay, type StatsMode } from "../components/StreamStats";
import { gatewayClient } from "../services/gateway";
import { SignalingService } from "../services/signaling";
import { RtcService, type MouseMode, type StreamStats } from "../services/streaming";

export default function StreamPage() {
    const { t } = useTranslation();
    const { sessionId } = useParams();
    const root = useRef<HTMLElement | null>(null);
    const player = useRef<HTMLVideoElement | null>(null);
    const rtc = useRef<RtcService | null>(null);
    const [session, setSession] = useState<Session>();
    const [error, setError] = useState<string>();
    const [stats, setStats] = useState<StreamStats>();
    const [connectionState, setConnectionState] = useState<RTCPeerConnectionState>("new");
    const [statsMode, setStatsMode] = useState<StatsMode>("compact");
    const [controlEnabled, setControlEnabled] = useState(false);
    const [mouseMode, setMouseMode] = useState<MouseMode>("absolute");
    const [audioEnabled, setAudioEnabled] = useState(false);
    const [fullscreen, setFullscreen] = useState(false);

    useEffect(() => {
        if (!sessionId) {
            return;
        }

        try {
            setSession(gatewayClient.getSession(sessionId));
            setError(undefined);
        } catch (reason) {
            setError(String(reason));
        }
    }, [sessionId]);

    useEffect(() => {
        if (!session || !sessionId) {
            return;
        }

        const element = player.current;
        if (!element) {
            return;
        }

        const signaling = new SignalingService(sessionId);
        const connection = new RtcService({
            player: element,
            signaling,
            iceServers: session.iceServers,
            onConnectionStateChange: setConnectionState,
            onMouseModeChange: setMouseMode,
        });
        rtc.current = connection;
        connection.setControlEnabled(controlEnabled);
        connection.setAudioEnabled(audioEnabled);

        signaling.start();
        const statsTimer = window.setInterval(() => {
            void connection
                .getStats()
                .then(setStats)
                .catch(() => {});
        }, 500);

        void connection.start().catch((reason) => {
            setError(String(reason));
            void connection.dispose();
        });

        return () => {
            window.clearInterval(statsTimer);
            setStats(undefined);
            rtc.current = null;
            void connection.dispose();
        };
        // The RTC connection is recreated per session; toggles use its methods.
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [session, sessionId]);

    useEffect(() => {
        const update = () => setFullscreen(document.fullscreenElement !== null);

        document.addEventListener("fullscreenchange", update);

        return () => {
            document.removeEventListener("fullscreenchange", update);
        };
    }, []);

    const toggleControl = () => {
        setControlEnabled((current) => {
            const next = !current;
            rtc.current?.setControlEnabled(next);

            return next;
        });
    };

    const toggleAudio = () => {
        setAudioEnabled((current) => {
            const next = !current;
            rtc.current?.setAudioEnabled(next);

            return next;
        });
    };

    const toggleMouseMode = () => {
        const next = mouseMode === "absolute" ? "relative" : "absolute";

        if (next === "relative" && !controlEnabled) {
            setControlEnabled(true);
            rtc.current?.setControlEnabled(true);
        }

        setMouseMode(next);
        rtc.current?.setMouseMode(next);
    };

    const cycleStatsMode = () => {
        setStatsMode((current) =>
            current === "off" ? "compact" : current === "compact" ? "full" : "off",
        );
    };

    const toggleFullscreen = async () => {
        try {
            if (document.fullscreenElement) {
                await document.exitFullscreen();
            } else {
                await root.current?.requestFullscreen();
            }
        } catch {
            // Fullscreen can be rejected when no user activation is available.
        }
    };

    if (error) {
        return (
            <main className='relative flex min-h-screen flex-col items-center justify-center bg-black px-6 font-mono text-zinc-100'>
                <div className='absolute top-4 right-4'>
                    <LanguageSwitcher compact />
                </div>
                <div className='w-full max-w-xl border border-zinc-800 bg-zinc-950 p-6'>
                    <div className='text-[10px] font-bold tracking-[0.2em] text-rose-400 uppercase'>
                        {t("stream.sessionFailure")}
                    </div>
                    <h1 className='mt-3 text-2xl font-semibold'>{t("stream.unable")}</h1>
                    <p className='mt-3 text-sm text-zinc-500'>{error}</p>
                    <Link
                        className='mt-6 inline-flex h-9 items-center bg-zinc-100 px-4 text-xs font-semibold text-black'
                        to='/'
                    >
                        {t("stream.returnRegistry")}
                    </Link>
                </div>
            </main>
        );
    }

    return (
        <main
            className='relative h-screen w-screen overflow-hidden bg-black font-mono text-zinc-100'
            ref={root}
        >
            <video
                className='h-full w-full object-contain'
                ref={player}
                autoPlay
                playsInline
                muted
            />

            {!session && (
                <div className='absolute inset-0 flex items-center justify-center bg-black text-[10px] tracking-[0.2em] text-zinc-600 uppercase'>
                    {t("stream.resolving")}
                </div>
            )}

            {session && statsMode !== "off" && (
                <StreamStatsOverlay
                    connectionState={connectionState}
                    mode={statsMode}
                    session={session}
                    stats={stats}
                />
            )}

            {session && (
                <StreamControls
                    audioEnabled={audioEnabled}
                    controlEnabled={controlEnabled}
                    fullscreen={fullscreen}
                    mouseMode={mouseMode}
                    onCycleStats={cycleStatsMode}
                    onToggleAudio={toggleAudio}
                    onToggleControl={toggleControl}
                    onToggleFullscreen={() => void toggleFullscreen()}
                    onToggleMouseMode={toggleMouseMode}
                    statsMode={statsMode}
                />
            )}
        </main>
    );
}
