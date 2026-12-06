import {
    For,
    Show,
    createEffect,
    createSignal,
    onCleanup,
    onMount,
    untrack,
    type JSX,
} from "solid-js";
import type { TolooClient } from "../lib/client";
import { EMOJIS } from "../lib/emoji";
import { formatDay, formatTime, sameDay, shortKey } from "../lib/ui";
import { Avatar } from "./Avatar";
import {
    ArrowLeftIcon,
    EmojiIcon,
    LockIcon,
    SendIcon,
    SyncIcon,
} from "./Icons";

export function DmThread(props: {
    client: TolooClient;
    peer: string;
    onBack: () => void;
}): JSX.Element {
    const [draft, setDraft] = createSignal("");
    const [sending, setSending] = createSignal(false);
    const [syncing, setSyncing] = createSignal(false);
    const [stickToBottom, setStickToBottom] = createSignal(true);
    const [newMessages, setNewMessages] = createSignal(0);
    const [emojiOpen, setEmojiOpen] = createSignal(false);
    const [emojiHeight, setEmojiHeight] = createSignal(300);
    let scrollArea: HTMLDivElement | undefined;
    let composerInput: HTMLTextAreaElement | undefined;
    let previousCount = 0;
    let previousPeer = "";

    const contact = () =>
        props.client.activeDmContact() ??
        props.client.dmConversations().find((item) => item.sigPub === props.peer);
    const name = () => contact()?.name ?? shortKey(props.peer, 8);

    async function sync(): Promise<void> {
        if (syncing()) return;
        setSyncing(true);
        try {
            await props.client.syncDms();
        } finally {
            setSyncing(false);
        }
    }

    async function send(event?: SubmitEvent): Promise<void> {
        event?.preventDefault();
        const body = draft().trim();
        if (!body || sending()) return;
        setSending(true);
        try {
            await props.client.sendDm(props.peer, body);
            setDraft("");
            jumpToBottom();
        } catch (error) {
            props.client.notify(
                error instanceof Error ? error.message : String(error),
                "error",
            );
        } finally {
            setSending(false);
            composerInput?.focus();
        }
    }

    function scrollToBottom(): void {
        queueMicrotask(() => {
            if (scrollArea) {
                scrollArea.scrollTop = scrollArea.scrollHeight;
            }
        });
    }

    function handleMessageScroll(): void {
        if (!scrollArea) return;
        const atBottom =
            scrollArea.scrollHeight -
                scrollArea.scrollTop -
                scrollArea.clientHeight <
            32;
        setStickToBottom(atBottom);
        if (atBottom) setNewMessages(0);
    }

    function jumpToBottom(): void {
        setStickToBottom(true);
        setNewMessages(0);
        scrollToBottom();
    }

    function autoGrowComposer(): void {
        if (!composerInput) return;
        composerInput.style.height = "0px";
        composerInput.style.height = `${Math.min(composerInput.scrollHeight, 132)}px`;
    }

    function rememberKeyboardHeight(): void {
        const viewport = window.visualViewport;
        if (!viewport) return;
        const keyboard = window.innerHeight - viewport.height;
        if (keyboard > 140) {
            setEmojiHeight(
                Math.min(Math.round(keyboard), Math.round(window.innerHeight * 0.6)),
            );
        }
    }

    function closeEmoji(focusComposer = true): void {
        if (!emojiOpen()) return;
        setEmojiOpen(false);
        if (focusComposer) composerInput?.focus();
    }

    function toggleEmoji(): void {
        if (emojiOpen()) {
            closeEmoji();
            return;
        }
        rememberKeyboardHeight();
        composerInput?.blur();
        setEmojiOpen(true);
    }

    function insertEmoji(emoji: string): void {
        const input = composerInput;
        const value = draft();
        const start = input?.selectionStart ?? value.length;
        const end = input?.selectionEnd ?? start;
        setDraft(value.slice(0, start) + emoji + value.slice(end));
        if (input) {
            queueMicrotask(() => {
                const cursor = start + emoji.length;
                input.setSelectionRange(cursor, cursor);
            });
        }
    }

    onMount(() => {
        window.visualViewport?.addEventListener("resize", rememberKeyboardHeight);
        const resizeObserver = new ResizeObserver(() => {
            if (stickToBottom()) scrollToBottom();
        });
        if (scrollArea) resizeObserver.observe(scrollArea);
        autoGrowComposer();
        onCleanup(() => {
            resizeObserver.disconnect();
            window.visualViewport?.removeEventListener(
                "resize",
                rememberKeyboardHeight,
            );
        });
    });

    createEffect(() => {
        draft();
        queueMicrotask(autoGrowComposer);
    });

    createEffect(() => {
        const peer = props.peer;
        const count = props.client.activeDmMessages().length;
        untrack(() => {
            if (peer !== previousPeer) {
                previousPeer = peer;
                previousCount = count;
                setDraft("");
                setNewMessages(0);
                setStickToBottom(true);
                scrollToBottom();
                return;
            }
            if (count > previousCount) {
                if (stickToBottom()) {
                    scrollToBottom();
                } else {
                    setNewMessages((value) => value + count - previousCount);
                }
            }
            previousCount = count;
        });
    });

    return (
        <section class="chat">
            <header class="chat-head">
                <button
                    type="button"
                    class="icon-button mobile-only chat-back"
                    aria-label="Back to rooms"
                    onClick={props.onBack}
                >
                    <ArrowLeftIcon />
                </button>
                <Avatar publicKey={props.peer} size={34} label={name()} />
                <div class="chat-title">
                    <h1>{name()}</h1>
                    <div class="chat-subline dm-subline">
                        <LockIcon size={12} />
                        <span>End-to-end encrypted</span>
                        <span>·</span>
                        <span>{shortKey(props.peer, 8)}</span>
                    </div>
                </div>
                <div class="chat-actions">
                    <button
                        type="button"
                        class="icon-button action-sync"
                        classList={{ spinning: syncing() }}
                        aria-label="Sync direct messages"
                        title="Sync direct messages"
                        disabled={syncing()}
                        onClick={() => void sync()}
                    >
                        <SyncIcon />
                    </button>
                </div>
            </header>

            <div
                class="message-scroll"
                ref={scrollArea}
                onScroll={handleMessageScroll}
            >
                <Show
                    when={props.client.activeDmMessages().length > 0}
                    fallback={
                        <div class="chat-empty empty-messages">
                            <LockIcon size={28} />
                            <p>
                                No messages yet.
                                <br />
                                Private messages are encrypted for this device.
                            </p>
                        </div>
                    }
                >
                    <For each={props.client.activeDmMessages()}>
                        {(message, index) => {
                            const previous = () =>
                                props.client.activeDmMessages()[index() - 1];
                            const newDay = () =>
                                !previous() ||
                                !sameDay(previous().ts, message.ts);
                            const grouped = () =>
                                !newDay() &&
                                previous()?.mine === message.mine;
                            return (
                                <>
                                <Show when={newDay()}>
                                    <div class="day-separator">
                                        <span>{formatDay(message.ts)}</span>
                                    </div>
                                </Show>
                                <article
                                    class="message"
                                    classList={{
                                        mine: message.mine,
                                        grouped: grouped(),
                                    }}
                                >
                                    <Show when={!message.mine}>
                                        <span class="message-gutter">
                                            <Show when={!grouped()}>
                                                <Avatar
                                                    publicKey={message.peer}
                                                    size={26}
                                                    label={shortKey(
                                                        message.peer,
                                                        8,
                                                    )}
                                                />
                                            </Show>
                                        </span>
                                    </Show>
                                    <div class="message-stack">
                                        <div class="bubble">
                                            <span class="bubble-text">
                                                {message.body}
                                            </span>
                                            <div class="bubble-meta">
                                                <span class="bubble-clock">
                                                    {formatTime(message.ts)}
                                                </span>
                                                <Show when={message.mine}>
                                                    <span
                                                        class={`bubble-status status-${message.depth >= 2 ? "sent" : "sending"}`}
                                                    >
                                                        {message.depth >= 2
                                                            ? "delivered"
                                                            : "sending"}
                                                    </span>
                                                </Show>
                                            </div>
                                        </div>
                                    </div>
                                </article>
                                </>
                            );
                        }}
                    </For>
                </Show>
            </div>

            <Show when={newMessages() > 0}>
                <button
                    type="button"
                    class="new-message-pill"
                    onClick={jumpToBottom}
                >
                    {newMessages() === 1
                        ? "1 new message"
                        : `${newMessages()} new messages`}
                </button>
            </Show>

            <form
                class="composer"
                classList={{ "with-emoji": emojiOpen() }}
                onSubmit={(event) => void send(event)}
            >
                <span
                    class="composer-lock"
                    title="End-to-end encrypted"
                    aria-hidden="true"
                >
                    <LockIcon size={16} />
                </span>
                <div class="composer-bar">
                    <button
                        type="button"
                        class="icon-button composer-emoji"
                        classList={{ active: emojiOpen() }}
                        aria-label="Emoji"
                        aria-expanded={emojiOpen()}
                        title="Emoji"
                        onClick={toggleEmoji}
                    >
                        <EmojiIcon />
                    </button>
                    <textarea
                        ref={composerInput}
                        rows={1}
                        placeholder="Encrypted message…"
                        aria-label="Private message"
                        value={draft()}
                        onFocus={() => setEmojiOpen(false)}
                        onInput={(event) => {
                            setDraft(event.currentTarget.value);
                            autoGrowComposer();
                        }}
                    />
                    <button
                        class="send-button"
                        type="submit"
                        aria-label="Send private message"
                        disabled={sending() || !draft().trim()}
                    >
                        <SendIcon />
                    </button>
                </div>
            </form>
            <Show when={emojiOpen()}>
                <div
                    class="emoji-keyboard"
                    style={{ height: `${emojiHeight()}px` }}
                    role="group"
                    aria-label="Emoji keyboard"
                >
                    <div class="emoji-keyboard-grid">
                        <For each={EMOJIS}>
                            {(emoji) => (
                                <button
                                    type="button"
                                    class="emoji-key"
                                    onClick={() => insertEmoji(emoji)}
                                >
                                    {emoji}
                                </button>
                            )}
                        </For>
                    </div>
                </div>
            </Show>
        </section>
    );
}
