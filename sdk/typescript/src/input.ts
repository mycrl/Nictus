import { encode } from "@msgpack/msgpack";

const WHEEL_DELTA = 120;
const PIXELS_PER_WHEEL_NOTCH = 100;
const PAGE_WHEEL_NOTCHES = 3;
const U16_MAX = 0xffff;
const I32_MIN = -0x80000000;
const I32_MAX = 0x7fffffff;

type KeyState = "down" | "up";

/** Browser input mode used by the application UI. */
export type MouseMode = "absolute" | "relative";

interface ScanCodeValue {
    code: number;
    extended: boolean;
}

/** Windows virtual-key code or PC scan code used by a keyboard event. */
export type InputKey = { virtual: number } | { scan: ScanCodeValue };

/** One keyboard transition delivered to the node. */
export interface KeyboardInputEvent {
    /** Key identity and scan-code metadata. */
    key: InputKey;
    /** Whether the key was pressed or released. */
    state: KeyState;
}

/** Mouse button supported by the remote input protocol. */
export type MouseButton = "left" | "right" | "middle" | "x1" | "x2";

/** One pointer movement, button, or wheel event delivered to the node. */
export type MouseInputEvent =
    | { moveRelative: { dx: number; dy: number } }
    | { moveAbsolute: { x: number; y: number } }
    | { button: { button: MouseButton; state: KeyState } }
    | { wheel: { delta: number } }
    | { horizontalWheel: { delta: number } };

/** MessagePack payload accepted by the node input worker. */
export type InputMessage = { keyboard: KeyboardInputEvent } | { mouse: MouseInputEvent };

/** Receives one encoded input message. */
export type InputMessageSink = (message: Uint8Array) => void;

/** DOM element and behavior used by {@link InputController}. */
export interface InputControllerOptions {
    /** Element that receives pointer capture and click activation. */
    element: HTMLElement;
    /** Callback that sends encoded input to the active data channel. */
    send: InputMessageSink;
    /** Whether handled browser events should call `preventDefault`. */
    preventDefault?: boolean;
    /** Whether clicking the element requests pointer lock. */
    pointerLockOnClick?: boolean;
}

interface KeyboardLock {
    lock(codes?: string[]): Promise<void>;
    unlock(): void;
}

interface PointerLockOptions {
    unadjustedMovement?: boolean;
}

const scan = (code: number, extended = false): ScanCodeValue => ({
    code,
    extended,
});

const SCAN_CODES: Readonly<Record<string, ScanCodeValue>> = {
    Escape: scan(0x01),
    Digit1: scan(0x02),
    Digit2: scan(0x03),
    Digit3: scan(0x04),
    Digit4: scan(0x05),
    Digit5: scan(0x06),
    Digit6: scan(0x07),
    Digit7: scan(0x08),
    Digit8: scan(0x09),
    Digit9: scan(0x0a),
    Digit0: scan(0x0b),
    Minus: scan(0x0c),
    Equal: scan(0x0d),
    Backspace: scan(0x0e),
    Tab: scan(0x0f),
    KeyQ: scan(0x10),
    KeyW: scan(0x11),
    KeyE: scan(0x12),
    KeyR: scan(0x13),
    KeyT: scan(0x14),
    KeyY: scan(0x15),
    KeyU: scan(0x16),
    KeyI: scan(0x17),
    KeyO: scan(0x18),
    KeyP: scan(0x19),
    BracketLeft: scan(0x1a),
    BracketRight: scan(0x1b),
    Enter: scan(0x1c),
    ControlLeft: scan(0x1d),
    KeyA: scan(0x1e),
    KeyS: scan(0x1f),
    KeyD: scan(0x20),
    KeyF: scan(0x21),
    KeyG: scan(0x22),
    KeyH: scan(0x23),
    KeyJ: scan(0x24),
    KeyK: scan(0x25),
    KeyL: scan(0x26),
    Semicolon: scan(0x27),
    Quote: scan(0x28),
    Backquote: scan(0x29),
    ShiftLeft: scan(0x2a),
    Backslash: scan(0x2b),
    KeyZ: scan(0x2c),
    KeyX: scan(0x2d),
    KeyC: scan(0x2e),
    KeyV: scan(0x2f),
    KeyB: scan(0x30),
    KeyN: scan(0x31),
    KeyM: scan(0x32),
    Comma: scan(0x33),
    Period: scan(0x34),
    Slash: scan(0x35),
    ShiftRight: scan(0x36),
    NumpadMultiply: scan(0x37),
    AltLeft: scan(0x38),
    Space: scan(0x39),
    CapsLock: scan(0x3a),
    F1: scan(0x3b),
    F2: scan(0x3c),
    F3: scan(0x3d),
    F4: scan(0x3e),
    F5: scan(0x3f),
    F6: scan(0x40),
    F7: scan(0x41),
    F8: scan(0x42),
    F9: scan(0x43),
    F10: scan(0x44),
    NumLock: scan(0x45),
    ScrollLock: scan(0x46),
    Numpad7: scan(0x47),
    Numpad8: scan(0x48),
    Numpad9: scan(0x49),
    NumpadSubtract: scan(0x4a),
    Numpad4: scan(0x4b),
    Numpad5: scan(0x4c),
    Numpad6: scan(0x4d),
    NumpadAdd: scan(0x4e),
    Numpad1: scan(0x4f),
    Numpad2: scan(0x50),
    Numpad3: scan(0x51),
    Numpad0: scan(0x52),
    NumpadDecimal: scan(0x53),
    IntlBackslash: scan(0x56),
    F11: scan(0x57),
    F12: scan(0x58),
    NumpadEqual: scan(0x59),
    NumpadEnter: scan(0x1c, true),
    ControlRight: scan(0x1d, true),
    NumpadDivide: scan(0x35, true),
    PrintScreen: scan(0x37, true),
    AltRight: scan(0x38, true),
    Home: scan(0x47, true),
    ArrowUp: scan(0x48, true),
    PageUp: scan(0x49, true),
    ArrowLeft: scan(0x4b, true),
    ArrowRight: scan(0x4d, true),
    End: scan(0x4f, true),
    ArrowDown: scan(0x50, true),
    PageDown: scan(0x51, true),
    Insert: scan(0x52, true),
    Delete: scan(0x53, true),
    MetaLeft: scan(0x5b, true),
    MetaRight: scan(0x5c, true),
    ContextMenu: scan(0x5d, true),
    Power: scan(0x5e, true),
    Sleep: scan(0x5f, true),
    WakeUp: scan(0x63, true),
    AudioVolumeMute: scan(0x20, true),
    AudioVolumeDown: scan(0x2e, true),
    AudioVolumeUp: scan(0x30, true),
    MediaTrackNext: scan(0x19, true),
    MediaTrackPrevious: scan(0x10, true),
    MediaStop: scan(0x24, true),
    MediaPlayPause: scan(0x22, true),
    BrowserSearch: scan(0x65, true),
    BrowserFavorites: scan(0x66, true),
    BrowserRefresh: scan(0x67, true),
    BrowserStop: scan(0x68, true),
    BrowserForward: scan(0x69, true),
    BrowserBack: scan(0x6a, true),
    LaunchApp1: scan(0x6b, true),
    LaunchApp2: scan(0x6c, true),
};

/**
 * Captures browser input and emits MessagePack that deserializes directly into
 * `input::InputMessage`.
 */
export class InputController {
    private readonly element: HTMLElement;
    private readonly send: InputMessageSink;
    private readonly preventDefault: boolean;
    private readonly pointerLockOnClick: boolean;
    private readonly keyboardLock?: KeyboardLock;
    private readonly pressedKeys = new Map<string, InputKey>();
    private readonly pressedButtons = new Map<number, MouseButton>();
    private active = false;
    private mouseDeltaX = 0;
    private mouseDeltaY = 0;
    private wheelX = 0;
    private wheelY = 0;

    constructor({
        element,
        send,
        preventDefault = true,
        pointerLockOnClick = true,
    }: InputControllerOptions) {
        this.element = element;
        this.send = send;
        this.preventDefault = preventDefault;
        this.pointerLockOnClick = pointerLockOnClick;
        this.keyboardLock = (navigator as Navigator & { keyboard?: KeyboardLock }).keyboard;
    }

    /** Whether browser event listeners and input capture are active. */
    get isActive(): boolean {
        return this.active;
    }

    /**
     * Starts capturing keyboard, pointer, button, and wheel events.
     *
     * Repeated calls are safe. Editable targets are ignored so application
     * forms remain usable while remote input is enabled.
     */
    start(): void {
        if (this.active) {
            return;
        }

        this.active = true;
        window.addEventListener("keydown", this.handleKeyDown, true);
        window.addEventListener("keyup", this.handleKeyUp, true);
        window.addEventListener("blur", this.handleBlur);
        document.addEventListener("visibilitychange", this.handleVisibility);
        document.addEventListener("mousemove", this.handleMouseMove, true);
        document.addEventListener("mousedown", this.handleMouseDown, true);
        document.addEventListener("mouseup", this.handleMouseUp, true);
        document.addEventListener("pointerlockchange", this.handlePointerLockChange);
        document.addEventListener("wheel", this.handleWheel, {
            capture: true,
            passive: false,
        });
        this.element.addEventListener("click", this.handleClick);
        this.element.addEventListener("contextmenu", this.handleContextMenu);
    }

    /**
     * Stops capture and releases every locally pressed key and mouse button.
     *
     * Repeated calls are safe.
     */
    stop(): void {
        if (!this.active) {
            return;
        }

        this.releaseAll();
        this.active = false;
        window.removeEventListener("keydown", this.handleKeyDown, true);
        window.removeEventListener("keyup", this.handleKeyUp, true);
        window.removeEventListener("blur", this.handleBlur);
        document.removeEventListener("visibilitychange", this.handleVisibility);
        document.removeEventListener("mousemove", this.handleMouseMove, true);
        document.removeEventListener("mousedown", this.handleMouseDown, true);
        document.removeEventListener("mouseup", this.handleMouseUp, true);
        document.removeEventListener("pointerlockchange", this.handlePointerLockChange);
        document.removeEventListener("wheel", this.handleWheel, true);
        this.element.removeEventListener("click", this.handleClick);
        this.element.removeEventListener("contextmenu", this.handleContextMenu);
        this.unlockKeyboard();

        if (document.pointerLockElement === this.element) {
            document.exitPointerLock();
        }
    }

    /** Alias for {@link stop}; it does not close the streaming connection. */
    dispose(): void {
        this.stop();
    }

    /**
     * Requests pointer lock with unadjusted movement when supported.
     *
     * Browsers may reject the request without user activation.
     */
    async requestPointerLock(): Promise<void> {
        const request = (
            this.element.requestPointerLock as unknown as (
                options?: PointerLockOptions,
            ) => Promise<void>
        ).bind(this.element);

        try {
            await request({
                unadjustedMovement: true,
            });
        } catch {
            await request();
        }
    }

    /** Requests Keyboard Lock for the supplied DOM key codes when available. */
    async lockKeyboard(codes: string[]): Promise<void> {
        try {
            await this.keyboardLock?.lock(codes);
        } catch {
            // Keyboard Lock requires fullscreen and user activation.
        }
    }

    /** Releases a previous Keyboard Lock request. */
    unlockKeyboard(): void {
        this.keyboardLock?.unlock();
    }

    /** Emits key-up and button-up events for every locally held input. */
    releaseAll(): void {
        for (const key of this.pressedKeys.values()) {
            this.emit({ keyboard: { key, state: "up" } });
        }
        this.pressedKeys.clear();

        for (const button of this.pressedButtons.values()) {
            this.emit({
                mouse: { button: { button, state: "up" } },
            });
        }
        this.pressedButtons.clear();
        this.mouseDeltaX = 0;
        this.mouseDeltaY = 0;
        this.wheelX = 0;
        this.wheelY = 0;
    }

    private readonly handleKeyDown = (event: KeyboardEvent): void => {
        if (!this.active || isEditableTarget(event.target)) {
            return;
        }

        const id = keyId(event);
        const key = keyFromEvent(event);
        if (!key) {
            return;
        }

        if (this.preventDefault && event.code !== "Escape") {
            event.preventDefault();
        }
        if (event.repeat || this.pressedKeys.has(id)) {
            return;
        }

        this.pressedKeys.set(id, key);
        this.emit({ keyboard: { key, state: "down" } });
    };

    private readonly handleKeyUp = (event: KeyboardEvent): void => {
        if (!this.active) {
            return;
        }

        const id = keyId(event);
        const key =
            this.pressedKeys.get(id) ??
            (isEditableTarget(event.target) ? null : keyFromEvent(event));
        this.pressedKeys.delete(id);
        if (!key) {
            return;
        }

        if (this.preventDefault && event.code !== "Escape") {
            event.preventDefault();
        }
        this.emit({ keyboard: { key, state: "up" } });
    };

    private readonly handleMouseMove = (event: MouseEvent): void => {
        if (!this.active) {
            return;
        }

        if (document.pointerLockElement === this.element) {
            this.mouseDeltaX += event.movementX;
            this.mouseDeltaY += event.movementY;
            const dx = clampI32(Math.trunc(this.mouseDeltaX));
            const dy = clampI32(Math.trunc(this.mouseDeltaY));

            if (dx === 0 && dy === 0) {
                return;
            }

            this.mouseDeltaX -= dx;
            this.mouseDeltaY -= dy;
            if (this.preventDefault) {
                event.preventDefault();
            }
            this.emit({ mouse: { moveRelative: { dx, dy } } });
            return;
        }

        const rect = contentArea(this.element);
        if (
            rect.width <= 0 ||
            rect.height <= 0 ||
            event.clientX < rect.left ||
            event.clientX > rect.right ||
            event.clientY < rect.top ||
            event.clientY > rect.bottom
        ) {
            return;
        }

        const x = normalizeCoordinate(event.clientX - rect.left, rect.width);
        const y = normalizeCoordinate(event.clientY - rect.top, rect.height);
        if (this.preventDefault) {
            event.preventDefault();
        }
        this.emit({ mouse: { moveAbsolute: { x, y } } });
    };

    private readonly handleMouseDown = (event: MouseEvent): void => {
        this.updateMouseButton(event, "down");
    };

    private readonly handleMouseUp = (event: MouseEvent): void => {
        this.updateMouseButton(event, "up");
    };

    private readonly handleWheel = (event: WheelEvent): void => {
        if (!this.shouldHandleMouseEvent(event)) {
            return;
        }

        if (this.preventDefault) {
            event.preventDefault();
        }

        this.wheelX += normalizedWheelDelta(event.deltaX, event.deltaMode);
        this.wheelY += normalizedWheelDelta(event.deltaY, event.deltaMode);
        const deltaX = clampI32(Math.trunc(this.wheelX));
        const deltaY = clampI32(Math.trunc(this.wheelY));
        if (deltaX === 0 && deltaY === 0) {
            return;
        }

        this.wheelX -= deltaX;
        this.wheelY -= deltaY;
        if (deltaX !== 0) {
            this.emit({ mouse: { horizontalWheel: { delta: deltaX } } });
        }
        if (deltaY !== 0) {
            this.emit({ mouse: { wheel: { delta: deltaY } } });
        }
    };

    private readonly handleClick = (): void => {
        if (this.pointerLockOnClick) {
            void this.requestPointerLock().catch(() => {});
        }
    };

    private readonly handleContextMenu = (event: Event): void => {
        if (this.active) {
            event.preventDefault();
        }
    };

    private readonly handleBlur = (): void => {
        this.releaseAll();
    };

    private readonly handleVisibility = (): void => {
        if (document.visibilityState !== "visible") {
            this.releaseAll();
        }
    };

    private readonly handlePointerLockChange = (): void => {
        if (document.pointerLockElement !== this.element) {
            this.releaseAll();
        }
    };

    private updateMouseButton(event: MouseEvent, state: KeyState): void {
        if (!this.active) {
            return;
        }

        const button = buttonFromEvent(event.button);
        if (!button) {
            return;
        }

        const pressed = this.pressedButtons.has(event.button);
        if (!pressed && !this.shouldHandleMouseEvent(event)) {
            return;
        }

        if (this.preventDefault) {
            event.preventDefault();
        }

        if (state === "down") {
            if (pressed) {
                return;
            }
            this.pressedButtons.set(event.button, button);
        } else {
            this.pressedButtons.delete(event.button);
        }

        this.emit({ mouse: { button: { button, state } } });
    }

    private shouldHandleMouseEvent(event: MouseEvent): boolean {
        if (!this.active) {
            return false;
        }

        if (document.pointerLockElement === this.element) {
            return true;
        }

        return event.target instanceof Node && this.element.contains(event.target);
    }

    private emit(message: InputMessage): void {
        try {
            this.send(encode(message));
        } catch {
            // A closed data channel must not leave local input state stuck.
        }
    }
}

function keyId(event: KeyboardEvent): string {
    return event.code || event.key;
}

function keyFromEvent(event: KeyboardEvent): InputKey | null {
    const scanCode = SCAN_CODES[event.code];
    if (scanCode) {
        return { scan: { ...scanCode } };
    }

    return event.keyCode > 0 && event.keyCode <= U16_MAX ? { virtual: event.keyCode } : null;
}

function buttonFromEvent(button: number): MouseButton | null {
    switch (button) {
        case 0:
            return "left";
        case 1:
            return "middle";
        case 2:
            return "right";
        case 3:
            return "x1";
        case 4:
            return "x2";
        default:
            return null;
    }
}

function normalizedWheelDelta(delta: number, mode: number): number {
    switch (mode) {
        case WheelEvent.DOM_DELTA_LINE:
            return delta * WHEEL_DELTA;
        case WheelEvent.DOM_DELTA_PAGE:
            return delta * WHEEL_DELTA * PAGE_WHEEL_NOTCHES;
        default:
            return delta * (WHEEL_DELTA / PIXELS_PER_WHEEL_NOTCH);
    }
}

function normalizeCoordinate(value: number, extent: number): number {
    return Math.round((value / extent) * U16_MAX);
}

function contentArea(element: HTMLElement): DOMRect {
    const bounds = element.getBoundingClientRect();
    if (
        !(element instanceof HTMLVideoElement) ||
        element.videoWidth <= 0 ||
        element.videoHeight <= 0
    ) {
        return bounds;
    }

    const scale = Math.min(bounds.width / element.videoWidth, bounds.height / element.videoHeight);
    const width = element.videoWidth * scale;
    const height = element.videoHeight * scale;
    return new DOMRect(
        bounds.left + (bounds.width - width) / 2,
        bounds.top + (bounds.height - height) / 2,
        width,
        height,
    );
}

function clampI32(value: number): number {
    return Math.min(I32_MAX, Math.max(I32_MIN, value));
}

function isEditableTarget(target: EventTarget | null): boolean {
    if (!(target instanceof HTMLElement)) {
        return false;
    }

    return (
        target.isContentEditable ||
        target.tagName === "INPUT" ||
        target.tagName === "TEXTAREA" ||
        target.tagName === "SELECT"
    );
}
