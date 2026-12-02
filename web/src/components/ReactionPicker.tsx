import { For, onCleanup, onMount, type JSX } from "solid-js";
import { Portal } from "solid-js/web";
import type { Message } from "../lib/client";

const QUICK_REACTIONS = [
    "👍",
    "❤️",
    "😂",
    "🎉",
    "😢",
    "😮",
    "🙏",
    "🔥",
    "👏",
    "💯",
];

export function ReactionPicker(props: {
    message: Message;
    x: number;
    y: number;
    onPick: (emoji: string) => void;
    onClose: () => void;
}): JSX.Element {
    let picker: HTMLDivElement | undefined;

    onMount(() => {
        const onKey = (event: KeyboardEvent) => {
            if (event.key === "Escape") props.onClose();
        };
        const onPointer = (event: PointerEvent) => {
            if (picker && !picker.contains(event.target as Node)) props.onClose();
        };
        document.addEventListener("keydown", onKey);
        document.addEventListener("pointerdown", onPointer, true);
        queueMicrotask(() => {
            if (!picker) return;
            const rect = picker.getBoundingClientRect();
            picker.style.left = `${Math.max(8, Math.min(props.x, window.innerWidth - rect.width - 8))}px`;
            picker.style.top = `${Math.max(8, Math.min(props.y, window.innerHeight - rect.height - 8))}px`;
        });
        onCleanup(() => {
            document.removeEventListener("keydown", onKey);
            document.removeEventListener("pointerdown", onPointer, true);
        });
    });

    return (
        <Portal>
            <div
                ref={picker}
                class="reaction-picker"
                role="menu"
                aria-label="Add reaction"
                style={{ left: `${props.x}px`, top: `${props.y}px` }}
            >
                <For each={QUICK_REACTIONS}>
                    {(emoji) => {
                        const already = () =>
                            props.message.reactions.some(
                                (reaction) =>
                                    reaction.mine && reaction.emoji === emoji,
                            );
                        return (
                            <button
                                type="button"
                                class="reaction-choice"
                                classList={{ active: already() }}
                                role="menuitem"
                                aria-label={`React with ${emoji}`}
                                aria-pressed={already()}
                                disabled={already()}
                                title={
                                    already()
                                        ? "You already reacted"
                                        : `React with ${emoji}`
                                }
                                onClick={() => {
                                    props.onPick(emoji);
                                    props.onClose();
                                }}
                            >
                                {emoji}
                            </button>
                        );
                    }}
                </For>
            </div>
        </Portal>
    );
}
