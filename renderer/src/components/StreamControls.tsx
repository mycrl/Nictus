import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { setLanguage } from "../i18n";
import type { StatsMode } from "./StreamStats";
import type { MouseMode } from "../services/streaming";

const POSITION_KEY = "nictus.stream.settings.position";
const BUTTON_SIZE = 44;
const VIEWPORT_MARGIN = 12;

interface Position {
    x: number;
    y: number;
}

interface DragState {
    pointerId: number;
    startX: number;
    startY: number;
    originX: number;
    originY: number;
    moved: boolean;
}

export function StreamControls({
    statsMode,
    controlEnabled,
    audioEnabled,
    fullscreen,
    mouseMode,
    onCycleStats,
    onToggleControl,
    onToggleAudio,
    onToggleMouseMode,
    onToggleFullscreen,
}: {
    statsMode: StatsMode;
    controlEnabled: boolean;
    audioEnabled: boolean;
    fullscreen: boolean;
    mouseMode: MouseMode;
    onCycleStats: () => void;
    onToggleControl: () => void;
    onToggleAudio: () => void;
    onToggleMouseMode: () => void;
    onToggleFullscreen: () => void;
}) {
    const { i18n, t } = useTranslation();
    const drag = useRef<DragState | null>(null);
    const suppressClick = useRef(false);
    const [open, setOpen] = useState(false);
    const [position, setPosition] = useState(loadPosition);
    const positionRef = useRef(position);

    useEffect(() => {
        const resize = () => {
            setPosition((current) => {
                const next = clampPosition(current);
                positionRef.current = next;

                return next;
            });
        };
        const keydown = (event: KeyboardEvent) => {
            if (event.key === "Escape") {
                setOpen(false);
            }
        };

        window.addEventListener("resize", resize);
        window.addEventListener("keydown", keydown);

        return () => {
            window.removeEventListener("resize", resize);
            window.removeEventListener("keydown", keydown);
        };
    }, []);

    const chinese = i18n.resolvedLanguage?.toLowerCase().startsWith("zh") ?? false;

    return (
        <div
            className='absolute z-20'
            style={{
                left: position.x,
                top: position.y,
            }}
        >
            {open && (
                <div
                    className={`absolute flex max-w-[calc(100vw-24px)] items-stretch gap-1 overflow-x-auto border border-white/10 bg-black/70 p-1 shadow-2xl backdrop-blur-md ${
                        position.y < 80 ? "top-[calc(100%+8px)]" : "bottom-[calc(100%+8px)]"
                    } ${
                        position.x > window.innerWidth - 440 ? "right-0" : "left-0"
                    }`}
                >
                    <ToolButton
                        active={statsMode !== "off"}
                        label={t("stream.statsDisplay")}
                        onClick={onCycleStats}
                        value={t(`stream.statsMode.${statsMode}`)}
                    />
                    <ToolButton
                        active={controlEnabled}
                        label={t("stream.control")}
                        onClick={onToggleControl}
                        value={t(controlEnabled ? "stream.on" : "stream.off")}
                    />
                    <ToolButton
                        active={mouseMode === "relative"}
                        label={t("stream.mouseMode")}
                        onClick={onToggleMouseMode}
                        value={t(
                            mouseMode === "relative"
                                ? "stream.mouseMode.relative"
                                : "stream.mouseMode.absolute",
                        )}
                    />
                    <ToolButton
                        active={audioEnabled}
                        label={t("stream.audio")}
                        onClick={onToggleAudio}
                        value={t(audioEnabled ? "stream.on" : "stream.off")}
                    />
                    <ToolButton
                        label={t("stream.language")}
                        onClick={() => void setLanguage(chinese ? "en" : "zh")}
                        value={chinese ? "中文" : "EN"}
                    />
                    <ToolButton
                        active={fullscreen}
                        label={t("stream.fullscreen")}
                        onClick={onToggleFullscreen}
                        value={t(fullscreen ? "stream.on" : "stream.off")}
                    />
                </div>
            )}

            <button
                aria-expanded={open}
                aria-label={t("stream.settings")}
                className={`grid h-11 w-11 cursor-grab touch-none place-items-center rounded-full border text-zinc-300 transition-colors select-none active:cursor-grabbing ${
                    open
                        ? "border-white/30 bg-white/15 text-white"
                        : "border-white/10 bg-black/30 text-zinc-400 opacity-70 hover:opacity-100"
                }`}
                onClick={() => {
                    if (suppressClick.current) {
                        suppressClick.current = false;

                        return;
                    }

                    setOpen((current) => !current);
                }}
                onPointerCancel={(event) => {
                    if (drag.current?.pointerId === event.pointerId) {
                        drag.current = null;
                        suppressClick.current = true;
                        window.setTimeout(() => {
                            suppressClick.current = false;
                        }, 0);
                        persistPosition(positionRef.current);
                    }
                }}
                onPointerDown={(event) => {
                    if (event.button !== 0) {
                        return;
                    }

                    event.currentTarget.setPointerCapture(event.pointerId);
                    drag.current = {
                        pointerId: event.pointerId,
                        startX: event.clientX,
                        startY: event.clientY,
                        originX: positionRef.current.x,
                        originY: positionRef.current.y,
                        moved: false,
                    };
                    suppressClick.current = false;
                }}
                onPointerMove={(event) => {
                    const current = drag.current;
                    if (!current || current.pointerId !== event.pointerId) {
                        return;
                    }

                    const dx = event.clientX - current.startX;
                    const dy = event.clientY - current.startY;
                    if (Math.abs(dx) > 2 || Math.abs(dy) > 2) {
                        current.moved = true;
                    }

                    const next = clampPosition({
                        x: current.originX + dx,
                        y: current.originY + dy,
                    });
                    positionRef.current = next;
                    setPosition(next);
                }}
                onPointerUp={(event) => {
                    const current = drag.current;
                    if (!current || current.pointerId !== event.pointerId) {
                        return;
                    }

                    drag.current = null;
                    if (current.moved) {
                        suppressClick.current = true;
                        window.setTimeout(() => {
                            suppressClick.current = false;
                        }, 0);
                    }
                    persistPosition(positionRef.current);
                }}
                type='button'
            >
                <GearIcon />
            </button>
        </div>
    );
}

function ToolButton({
    label,
    value,
    active = false,
    onClick,
}: {
    label: string;
    value: string;
    active?: boolean;
    onClick: () => void;
}) {
    return (
        <button
            aria-pressed={active}
            className={`min-w-20 border px-2 py-1 text-left transition-colors ${
                active
                    ? "border-emerald-400/40 bg-emerald-400/10"
                    : "border-white/5 bg-white/[0.03] hover:bg-white/10"
            }`}
            onClick={onClick}
            type='button'
        >
            <span className='block text-[8px] tracking-[0.12em] text-zinc-500 uppercase'>
                {label}
            </span>
            <span className='mt-0.5 block text-[10px] font-semibold text-zinc-200'>
                {value}
            </span>
        </button>
    );
}

function GearIcon() {
    return (
        <svg
            aria-hidden='true'
            className='h-4 w-4'
            fill='none'
            viewBox='0 0 24 24'
            stroke='currentColor'
            strokeWidth='1.7'
        >
            <path
                d='M12 15.25A3.25 3.25 0 1 0 12 8.75a3.25 3.25 0 0 0 0 6.5Z'
                strokeLinecap='round'
                strokeLinejoin='round'
            />
            <path
                d='M19.1 13.5a7.8 7.8 0 0 0 .05-3l1.55-1.2-2-3.46-1.83.74a7.7 7.7 0 0 0-2.6-1.5L13.95 3h-3.9l-.32 2.08a7.7 7.7 0 0 0-2.6 1.5l-1.83-.74-2 3.46 1.55 1.2a7.8 7.8 0 0 0 .05 3l-1.6 1.24 2 3.46 1.9-.77a7.7 7.7 0 0 0 2.53 1.46l.32 2.11h3.9l.32-2.11a7.7 7.7 0 0 0 2.53-1.46l1.9.77 2-3.46-1.6-1.24Z'
                strokeLinecap='round'
                strokeLinejoin='round'
            />
        </svg>
    );
}

function loadPosition(): Position {
    try {
        const stored = JSON.parse(
            localStorage.getItem(POSITION_KEY) ?? "null",
        ) as Partial<Position> | null;
        if (Number.isFinite(stored?.x) && Number.isFinite(stored?.y)) {
            return clampPosition({
                x: stored!.x!,
                y: stored!.y!,
            });
        }
    } catch {
        // Ignore malformed local settings and use the default position.
    }

    return clampPosition({
        x: VIEWPORT_MARGIN,
        y: VIEWPORT_MARGIN,
    });
}

function clampPosition(position: Position): Position {
    return {
        x: Math.min(
            Math.max(position.x, VIEWPORT_MARGIN),
            Math.max(
                VIEWPORT_MARGIN,
                window.innerWidth - BUTTON_SIZE - VIEWPORT_MARGIN,
            ),
        ),
        y: Math.min(
            Math.max(position.y, VIEWPORT_MARGIN),
            Math.max(
                VIEWPORT_MARGIN,
                window.innerHeight - BUTTON_SIZE - VIEWPORT_MARGIN,
            ),
        ),
    };
}

function persistPosition(position: Position) {
    localStorage.setItem(POSITION_KEY, JSON.stringify(position));
}
