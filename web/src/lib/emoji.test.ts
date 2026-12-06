import { describe, expect, it } from "vitest";
import { searchEmojis } from "./emoji";

describe("emoji search", () => {
    it("finds emoji by English name", () => {
        expect(searchEmojis("smileys", "pizza")).toContain("🍕");
    });

    it("finds emoji by Persian keyword", () => {
        expect(searchEmojis("smileys", "خنده")).toContain("😂");
        expect(searchEmojis("smileys", "قلب")).toContain("❤️");
    });

    it("finds emoji by Spanish keyword", () => {
        expect(searchEmojis("smileys", "corazon")).toContain("❤️");
    });

    it("ignores diacritics", () => {
        expect(searchEmojis("smileys", "café")).toContain("☕");
        expect(searchEmojis("smileys", "cafe")).toContain("☕");
    });

    it("returns the selected category for an empty query", () => {
        expect(searchEmojis("flags", "")).toContain("🇮🇷");
    });
});
