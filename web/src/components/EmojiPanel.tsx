import { For, createEffect, createMemo, createSignal, type JSX } from "solid-js";
import { EMOJI_CATEGORIES, searchEmojis } from "../lib/emoji";

export function EmojiPanel(props: {
    height: number;
    onPick: (emoji: string) => void;
}): JSX.Element {
    const [category, setCategory] = createSignal(EMOJI_CATEGORIES[0].id);
    const [query, setQuery] = createSignal("");
    const results = createMemo(() => searchEmojis(category(), query()));
    let grid: HTMLDivElement | undefined;

    createEffect(() => {
        category();
        query();
        if (grid) grid.scrollTop = 0;
    });

    return (
        <div
            class="emoji-keyboard"
            style={{ height: `${props.height}px` }}
            role="group"
            aria-label="Emoji keyboard"
        >
            <div class="emoji-search">
                <input
                    type="search"
                    placeholder="Search emoji"
                    aria-label="Search emoji"
                    autocomplete="off"
                    spellcheck={false}
                    value={query()}
                    onInput={(event) => setQuery(event.currentTarget.value)}
                />
            </div>
            <div class="emoji-categories" role="tablist" aria-label="Emoji categories">
                <For each={EMOJI_CATEGORIES}>
                    {(item) => (
                        <button
                            type="button"
                            role="tab"
                            aria-selected={category() === item.id}
                            aria-label={item.title}
                            title={item.title}
                            classList={{ active: category() === item.id }}
                            onClick={() => {
                                setCategory(item.id);
                                setQuery("");
                            }}
                        >
                            {item.glyph}
                        </button>
                    )}
                </For>
            </div>
            <div ref={grid} class="emoji-keyboard-grid">
                <For each={results()}>
                    {(emoji) => (
                        <button
                            type="button"
                            class="emoji-key"
                            aria-label={`Emoji ${emoji}`}
                            onClick={() => props.onPick(emoji)}
                        >
                            {emoji}
                        </button>
                    )}
                </For>
            </div>
        </div>
    );
}
