/**
 * Deterministic UI fixture for pixel baselines.
 *
 * This page intentionally uses fixed content and no runtime state so a
 * screenshot is stable across CI runs. It is built only when
 * TOLOO_GALLERY=1 and is never shipped in the production bundle.
 */
import "./styles.css";
import { ICONS, type IconName } from "./generated/icons";

function icon(name: IconName, size = 18): string {
    const inner = ICONS[name]
        .replace(/^<svg[^>]*>/, "")
        .replace(/<\/svg>$/, "");
    return `<svg viewBox="0 0 24 24" width="${size}" height="${size}" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${inner}</svg>`;
}

function avatar(color: string, size: number): string {
    return `<span class="pk-avatar" style="--avatar-color:${color};width:${size}px;height:${size}px" aria-hidden="true"><svg viewBox="0 0 100 100"><path d="M20 20h22v22H20zM58 20h22v22H58zM20 58h22v22H20zM58 58h22v22H58z" fill="${color}"/></svg></span>`;
}

const emojis = [
    "😀", "😂", "😊", "😍", "🤔", "😎", "😢", "😡",
    "👍", "👎", "🙏", "👏", "💪", "🤝", "👋", "❤️",
    "🐶", "🐱", "🦊", "🐻", "🐼", "🦁", "🐸", "🐧",
    "🍏", "🍎", "🍕", "🍔", "🍟", "🍣", "🍰", "☕",
    "⚽", "🏀", "🎮", "🎸", "🎉", "🎈", "🎵", "🎬",
    "🚗", "✈️", "🚀", "🏠", "🌙", "☀️", "🌈", "🔥",
    "💻", "📱", "📚", "💡", "🔒", "🔑", "🎁", "⭐",
];

const params = new URLSearchParams(location.search);
const emojiScene = params.get("emoji") === "1";
const themes = ["ember", "midnight", "daylight", "forest", "plum", "rose"];
const patterns = ["none", "dots", "grid", "waves"];
const theme = themes.includes(params.get("theme") ?? "")
    ? (params.get("theme") as string)
    : "ember";
const pattern = patterns.includes(params.get("pattern") ?? "")
    ? (params.get("pattern") as string)
    : "dots";

document.documentElement.dataset.theme = theme;
document.documentElement.dataset.motion = "reduced";

const messages = `
    <div class="day-separator"><span>2026-12-06</span></div>
    <article class="message">
        <span class="message-gutter">${avatar("#38bdf8", 26)}</span>
        <div class="message-stack">
            <span class="message-author">bob</span>
            <div class="bubble">
                <span class="bubble-text">The inbox layout looks right now.</span>
                <div class="bubble-meta">
                    <span class="bubble-clock">09:38</span>
                    <button type="button" class="icon-button subtle message-more" aria-hidden="true">${icon("more", 14)}</button>
                </div>
            </div>
        </div>
    </article>
    <article class="message mine">
        <div class="message-stack">
            <div class="bubble">
                <span class="bubble-text">Signal latency moved into the header.</span>
                <div class="bubble-meta">
                    <span class="bubble-clock">09:41</span>
                    <span class="bubble-status status-sent">sent</span>
                    <button type="button" class="icon-button subtle message-more" aria-hidden="true">${icon("more", 14)}</button>
                </div>
            </div>
        </div>
        <span class="message-gutter">${avatar("#f43f5e", 26)}</span>
    </article>
`;

const emojiPanel = `
    <div class="emoji-keyboard" style="height:300px" role="group" aria-label="Emoji keyboard">
        <div class="emoji-search"><input type="search" placeholder="Search emoji" aria-label="Search emoji" readonly /></div>
        <div class="emoji-categories" role="tablist" aria-label="Emoji categories">
            <button type="button" class="active" aria-selected="true">😀</button>
            <button type="button" aria-selected="false">🐻</button>
            <button type="button" aria-selected="false">🍕</button>
            <button type="button" aria-selected="false">⚽</button>
            <button type="button" aria-selected="false">🚗</button>
            <button type="button" aria-selected="false">💡</button>
            <button type="button" aria-selected="false">❤️</button>
            <button type="button" aria-selected="false">🚩</button>
        </div>
        <div class="emoji-keyboard-grid">
            ${emojis.map((emoji) => `<button type="button" class="emoji-key">${emoji}</button>`).join("")}
        </div>
    </div>
`;

document.getElementById("gallery")!.innerHTML = `
<div class="app-shell" data-page="chat">
    <aside class="sidebar">
        <header class="sidebar-head">
            <button type="button" class="identity-button">
                ${avatar("#f43f5e", 36)}
                <span class="sidebar-identity">
                    <span class="sidebar-identity-name">Alice</span>
                    <span class="sidebar-identity-network">1 relay</span>
                </span>
            </button>
            <span class="sidebar-spacer"></span>
            <button type="button" class="latency-button good">
                ${icon("signal", 16)}
                <span>42ms</span>
            </button>
        </header>
        <div class="sidebar-tabs" role="tablist" aria-label="Sidebar sections">
            <button type="button" role="tab" class="active" aria-selected="true">Messages</button>
            <button type="button" role="tab" aria-selected="false">Mini Apps</button>
        </div>
        <div class="sidebar-search">
            <input type="search" placeholder="Search chats…" aria-label="Search chats" readonly />
        </div>
        <nav class="room-list" aria-label="Conversations">
            <div class="room-row active">
                <button type="button" class="room-row-main">
                    ${avatar("#fb923c", 40)}
                    <span class="room-row-copy">
                        <span class="room-row-name">Design Room</span>
                        <span class="room-row-preview">The inbox layout looks right now.</span>
                    </span>
                    <span class="room-row-meta">
                        <span class="room-row-time">09:41</span>
                        <span class="room-row-unread">2</span>
                    </span>
                </button>
                <button type="button" class="icon-button subtle room-row-menu" aria-hidden="true">${icon("more", 16)}</button>
            </div>
            <div class="room-row">
                <button type="button" class="room-row-main">
                    ${avatar("#38bdf8", 40)}
                    <span class="room-row-copy">
                        <span class="room-row-name">Bob</span>
                        <span class="room-row-preview">Sounds good</span>
                    </span>
                    <span class="room-row-meta">
                        <span class="room-row-time">09:38</span>
                    </span>
                </button>
            </div>
        </nav>
        <button type="button" class="sidebar-fab" aria-label="Start something new">${icon("plus", 22)}</button>
    </aside>

    <section class="chat" data-pattern="${pattern}">
        <header class="chat-head">
            ${avatar("#fb923c", 34)}
            <div class="chat-title">
                <h1>Design Room</h1>
                <div class="chat-subline">toloo-key · 2 members</div>
            </div>
            <div class="chat-actions">
                <button type="button" class="icon-button" aria-hidden="true">${icon("sync")}</button>
                <button type="button" class="icon-button" aria-hidden="true">${icon("share")}</button>
                <button type="button" class="icon-button" aria-hidden="true">${icon("export")}</button>
                <button type="button" class="icon-button" aria-hidden="true">${icon("more")}</button>
            </div>
        </header>
        <div class="message-scroll">
            ${messages}
        </div>
        <form class="composer">
            <div class="composer-bar">
                <button type="button" class="icon-button composer-emoji" aria-label="Emoji">${icon("emoji")}</button>
                <textarea rows="1" placeholder="Message…" aria-label="Message"></textarea>
                <button type="submit" class="send-button" aria-label="Send message">${icon("send", 19)}</button>
            </div>
        </form>
        ${emojiScene ? emojiPanel : ""}
    </section>
</div>
`;
