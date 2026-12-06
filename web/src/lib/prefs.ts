import { createSignal } from "solid-js";
import {
    CHAT_PATTERNS,
    THEMES,
    type ThemeId,
} from "../generated/design";

export type ChatPatternId = (typeof CHAT_PATTERNS)[number]["id"];

function read(key: string, fallback: string): string {
    try {
        return localStorage.getItem(key) ?? fallback;
    } catch {
        return fallback;
    }
}

function write(key: string, value: string): void {
    try {
        localStorage.setItem(key, value);
    } catch {
        // Storage can be unavailable in private browsing modes.
    }
}

function initialTheme(): ThemeId {
    const stored = read("toloo-theme", THEMES[0].id);
    return THEMES.some((theme) => theme.id === stored)
        ? (stored as ThemeId)
        : (THEMES[0].id as ThemeId);
}

function initialPattern(): ChatPatternId {
    const stored = read("toloo-chat-pattern", "dots");
    return CHAT_PATTERNS.some((pattern) => pattern.id === stored)
        ? (stored as ChatPatternId)
        : (CHAT_PATTERNS[0].id as ChatPatternId);
}

function initialMotion(): boolean {
    const stored = read("toloo-motion", "");
    if (stored === "reduced" || stored === "off") return false;
    if (stored === "full") return true;
    return !window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

export const [theme, setThemeValue] = createSignal<ThemeId>(initialTheme());
export const [chatPattern, setChatPatternValue] =
    createSignal<ChatPatternId>(initialPattern());
export const [motion, setMotionValue] = createSignal<boolean>(initialMotion());
export const [notifySender, setNotifySenderValue] = createSignal<boolean>(
    read("toloo-notify-sender", "1") !== "0",
);
export const [notifyPreview, setNotifyPreviewValue] = createSignal<boolean>(
    read("toloo-notify-preview", "1") !== "0",
);

/** Apply persisted appearance to the document before the first paint. */
export function applyPreferences(): void {
    const root = document.documentElement;
    root.dataset.theme = theme();
    root.dataset.motion = motion() ? "full" : "reduced";
    const background = getComputedStyle(root).getPropertyValue("--bg").trim();
    document
        .querySelector('meta[name="theme-color"]')
        ?.setAttribute("content", background || "#0d0908");
}

export function setTheme(id: ThemeId): void {
    setThemeValue(id);
    write("toloo-theme", id);
    applyPreferences();
}

export function setChatPattern(id: ChatPatternId): void {
    setChatPatternValue(id);
    write("toloo-chat-pattern", id);
}

export function setMotion(enabled: boolean): void {
    setMotionValue(enabled);
    write("toloo-motion", enabled ? "full" : "reduced");
    applyPreferences();
}

export function setNotifySender(enabled: boolean): void {
    setNotifySenderValue(enabled);
    write("toloo-notify-sender", enabled ? "1" : "0");
}

export function setNotifyPreview(enabled: boolean): void {
    setNotifyPreviewValue(enabled);
    write("toloo-notify-preview", enabled ? "1" : "0");
}
