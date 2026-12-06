import { EMOJI_CATEGORIES } from "../generated/emoji";

export { EMOJI_CATEGORIES };
export type { EmojiCategory, EmojiEntry } from "../generated/emoji";

export function searchEmojis(category: string, query: string): string[] {
    const needle = query.trim().toLowerCase();
    if (!needle) {
        const selected =
            EMOJI_CATEGORIES.find((item) => item.id === category) ??
            EMOJI_CATEGORIES[0];
        return selected.emojis.map((entry) => entry.emoji);
    }
    const result: string[] = [];
    const seen = new Set<string>();
    for (const item of EMOJI_CATEGORIES) {
        for (const entry of item.emojis) {
            if (
                entry.name.toLowerCase().includes(needle) ||
                entry.keywords.toLowerCase().includes(needle)
            ) {
                if (!seen.has(entry.emoji)) {
                    seen.add(entry.emoji);
                    result.push(entry.emoji);
                }
            }
        }
    }
    return result;
}
