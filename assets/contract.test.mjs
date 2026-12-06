import assert from "node:assert/strict";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const assetsDir = path.dirname(fileURLToPath(import.meta.url));
const repo = path.dirname(assetsDir);
const read = (relative) => readFileSync(path.join(repo, relative), "utf8");
const readJson = (relative) => JSON.parse(read(relative));
const contract = readJson("assets/contract.json");

function generatedTsArray(name) {
    const source = read("web/src/generated/design.ts");
    const match = source.match(
        new RegExp(`export const ${name} = ([\\s\\S]*?) as const;`),
    );
    assert.ok(match, `missing generated array ${name}`);
    return JSON.parse(match[1]);
}

function settingsIds(platform) {
    return contract.settings
        .filter(
            (section) =>
                !section.platforms || section.platforms.includes(platform),
        )
        .map((section) => section.id);
}

function themeValues() {
    const native = new Map(
        [
            ...read("app/ui/theme.slint").matchAll(
                /(?:out|in-out) property <(?:color|length)> ([\w-]+): ([^;]+);/g,
            ),
        ].map((match) => [match[1], match[2].trim()]),
    );
    const root = read("web/src/generated/design.css").match(
        /:root \{([\s\S]*?)\n\}/,
    );
    assert.ok(root, "web design.css has no :root block");
    const web = new Map(
        [...root[1].matchAll(/--([\w-]+): ([^;]+);/g)].map((match) => [
            match[1],
            match[2].trim(),
        ]),
    );
    return { native, web };
}

test("settings tabs are valid and ordered", () => {
    const tabs = contract.settingsTabs;
    assert.equal(new Set(tabs.map((tab) => tab.id)).size, tabs.length);
    const tabIds = new Set(tabs.map((tab) => tab.id));
    for (const section of contract.settings) {
        assert.ok(
            tabIds.has(section.tab),
            `${section.id} points at unknown tab ${section.tab}`,
        );
        const platforms = section.platforms ?? ["native", "web"];
        for (const platform of platforms) {
            assert.ok(
                platform === "native" || platform === "web",
                `${section.id} has unknown platform ${platform}`,
            );
        }
    }
    assert.deepEqual(generatedTsArray("SETTINGS_TABS"), tabs);
    assert.deepEqual(generatedTsArray("SETTINGS_SECTIONS"), contract.settings);
});

test("native and web render the contract settings sections", () => {
    const nativeCopy = new Map(
        [
            ...read("app/ui/design-copy.slint").matchAll(
                /out property <string> (\w+): "([^"]*)";/g,
            ),
        ].map((match) => [match[1], match[2]]),
    );
    for (const section of contract.settings) {
        assert.equal(nativeCopy.get(section.id), section.title);
    }

    const nativeRefs = new Set(
        [
            ...read("app/ui/sheets.slint").matchAll(
                /SettingsCopy\.(\w+)/g,
            ),
        ].map((match) => match[1]),
    );
    assert.deepEqual(
        [...nativeRefs].sort(),
        settingsIds("native").sort(),
        "native settings sections drifted from the contract",
    );

    const webRefs = new Set(
        [...read("web/src/components/Modals.tsx").matchAll(
            /sectionTitle\("(\w+)"\)/g,
        )].map((match) => match[1]),
    );
    assert.deepEqual(
        [...webRefs].sort(),
        settingsIds("web").sort(),
        "web settings sections drifted from the contract",
    );

    const generatedTabs = choiceItems("SettingsTabsCopy");
    assert.deepEqual(generatedTabs, contract.settingsTabs);
});

function choiceItems(name) {
    const source = read("app/ui/design-copy.slint");
    const start = source.indexOf(`export global ${name}`);
    assert.ok(start >= 0, `missing ${name}`);
    const end = source.indexOf("\n}", start);
    const block = source.slice(start, end);
    return [
        ...block.matchAll(
            /\{ id: "([^"]+)", title: "([^"]*)"(?:, bg: (#[0-9a-f]{6}), surface: (#[0-9a-f]{6}), accent: (#[0-9a-f]{6}))? \}/gi,
        ),
    ].map((match) =>
        match[3]
            ? {
                  id: match[1],
                  title: match[2],
                  bg: match[3],
                  surface: match[4],
                  accent: match[5],
              }
            : { id: match[1], title: match[2] },
    );
}

test("emoji datasets are generated from the contract", () => {
    const expected = contract.emojiCategories.flatMap((category) =>
        category.emojis.map(([emoji, name, keywords = ""]) => ({
            emoji,
            name,
            keywords: [keywords, contract.emojiAliases?.[emoji] ?? ""]
                .filter(Boolean)
                .join(" "),
        })),
    );
    assert.ok(expected.length > 0);
    for (const category of contract.emojiCategories) {
        const seen = new Set();
        for (const [emoji, name] of category.emojis) {
            assert.ok(emoji.length > 0);
            assert.ok(name.length > 0, `${category.id} has an unnamed emoji`);
            assert.ok(
                !seen.has(emoji),
                `${category.id} contains duplicate ${emoji}`,
            );
            seen.add(emoji);
        }
    }

    const rust = [
        ...read("app/src/emoji_data.rs").matchAll(
            /EmojiEntry \{ emoji: "([^"]*)", name: "([^"]*)", keywords: "([^"]*)" \}/g,
        ),
    ].map((match) => ({
        emoji: match[1],
        name: match[2],
        keywords: match[3],
    }));
    assert.deepEqual(rust, expected);

    const web = [
        ...read("web/src/generated/emoji.ts").matchAll(
            /\{ emoji: "([^"]*)", name: "([^"]*)", keywords: "([^"]*)" \}/g,
        ),
    ].map((match) => ({
        emoji: match[1],
        name: match[2],
        keywords: match[3],
    }));
    assert.deepEqual(web, expected);

    const expectedIds = contract.emojiCategories.map((category) => category.id);
    const rustIds = [
        ...read("app/src/emoji_data.rs").matchAll(/\n        id: "([^"]+)",/g),
    ].map((match) => match[1]);
    assert.deepEqual(rustIds, expectedIds);
    const webIds = [
        ...read("web/src/generated/emoji.ts").matchAll(/\n        id: "([^"]+)",/g),
    ].map((match) => match[1]);
    assert.deepEqual(webIds, expectedIds);
});

test("emoji keywords include multilingual aliases", () => {
    const emojis = new Set(
        contract.emojiCategories.flatMap((category) =>
            category.emojis.map(([emoji]) => emoji),
        ),
    );
    for (const emoji of Object.keys(contract.emojiAliases ?? {})) {
        assert.ok(emojis.has(emoji), `alias for unknown emoji ${emoji}`);
    }
    const rust = read("app/src/emoji_data.rs");
    for (const needle of ["خنده", "corazón", "schokolade"]) {
        assert.ok(rust.includes(needle), `missing multilingual keyword ${needle}`);
    }
    assert.ok(
        contract.emojiCategories.reduce(
            (total, category) => total + category.emojis.length,
            0,
        ) >= 450,
        "emoji dataset regressed below 450 entries",
    );
});

test("theme tokens stay in parity; only accents differ", () => {
    const { native, web } = themeValues();
    const tokens = {
        bg: "bg",
        "bg-raised": "bg-raised",
        surface: "panel",
        "surface-2": "panel-2",
        "surface-3": "panel-3",
        border: "line",
        "border-strong": "line-strong",
        text: "text",
        "text-2": "text-soft",
        muted: "muted",
        success: "success",
        warn: "warn",
        danger: "danger",
        "bubble-mine": "bubble-mine",
        "bubble-mine-border": "bubble-mine-border",
        radius: "radius",
        "radius-sm": "radius-sm",
        "sidebar-width": "sidebar-width",
        "rail-width": "rail-width",
        "header-height": "header-height",
        "settings-width": "settings-width",
        "touch-target": "touch-target",
        "font-xs": "font-xs",
        "font-sm": "font-sm",
        "font-ui": "font-ui",
        "font-title": "font-title",
        "font-brand": "font-brand",
    };
    for (const [nativeName, webName] of Object.entries(tokens)) {
        assert.equal(
            native.get(nativeName),
            web.get(webName),
            `${nativeName}/${webName} drifted`,
        );
    }
    assert.equal(native.get("accent"), contract.colors.native.accent);
    assert.equal(
        native.get("accent-strong"),
        contract.colors.native.accentStrong,
    );
    assert.equal(native.get("accent-ink"), contract.colors.native.accentInk);
    assert.equal(web.get("accent"), contract.colors.web.accent);
    assert.equal(web.get("accent-strong"), contract.colors.web.accentStrong);
    assert.equal(web.get("accent-ink"), contract.colors.web.accentInk);
});

test("icon references are declared in the shared contract", () => {
    const declared = new Set(contract.icons);
    for (const file of readdirSync(path.join(assetsDir, "icons"))) {
        if (file.endsWith(".svg")) {
            assert.ok(
                declared.has(file.slice(0, -4)),
                `assets/icons/${file} is not in contract.icons`,
            );
        }
    }
    for (const file of readdirSync(path.join(repo, "app", "ui"))) {
        if (!file.endsWith(".slint")) continue;
        const source = read(path.join("app/ui", file));
        for (const match of source.matchAll(
            /@image-url\("\.\.\/\.\.\/assets\/icons\/([^"]+)\.svg"\)/g,
        )) {
            assert.ok(
                declared.has(match[1]),
                `app/ui/${file} references undeclared icon ${match[1]}`,
            );
        }
    }
    const generatedIcons = new Set(
        [
            ...read("web/src/generated/icons.ts").matchAll(
                /^    (\w+): /gm,
            ),
        ].map((match) => match[1]),
    );
    assert.deepEqual([...generatedIcons].sort(), [...declared].sort());
});

test("appearance, patterns, sidebar tabs, and motion stay in parity", () => {
    assert.deepEqual(
        generatedTsArray("SIDEBAR_TABS"),
        contract.sidebarTabs,
    );
    assert.deepEqual(generatedTsArray("CHAT_PATTERNS"), contract.chatPatterns);
    const generatedThemes = generatedTsArray("THEMES");
    assert.deepEqual(
        generatedThemes.map((theme) => ({ id: theme.id, title: theme.title })),
        contract.themes.map((theme) => ({
            id: theme.id,
            title: theme.title,
        })),
    );
    for (const theme of generatedThemes) {
        assert.match(theme.bg, /^#[0-9a-f]{6}$/i);
        assert.match(theme.surface, /^#[0-9a-f]{6}$/i);
        assert.match(theme.accent, /^#[0-9a-f]{6}$/i);
    }
    assert.deepEqual(generatedTsArray("MOTION"), contract.motion);

    assert.deepEqual(choiceItems("SidebarTabsCopy"), contract.sidebarTabs);
    assert.deepEqual(choiceItems("ChatPatternsCopy"), contract.chatPatterns);
    const nativeThemes = choiceItems("ThemesCopy");
    assert.deepEqual(
        nativeThemes.map((theme) => ({ id: theme.id, title: theme.title })),
        contract.themes.map((theme) => ({
            id: theme.id,
            title: theme.title,
        })),
    );
    for (const theme of nativeThemes) {
        assert.match(theme.accent, /^#[0-9a-f]{6}$/i);
    }

    const nativeTheme = read("app/ui/theme.slint");
    for (const theme of contract.themes) {
        assert.ok(
            nativeTheme.includes(`name == "${theme.id}"`),
            `native Theme.apply is missing ${theme.id}`,
        );
    }
    const webCss = read("web/src/generated/design.css");
    for (const theme of contract.themes.slice(1)) {
        assert.ok(
            webCss.includes(`:root[data-theme="${theme.id}"]`),
            `web theme ${theme.id} is missing`,
        );
    }

    const styles = read("web/src/styles.css");
    for (const pattern of contract.chatPatterns) {
        if (pattern.id === "none") continue;
        assert.ok(
            styles.includes(`.chat[data-pattern="${pattern.id}"]`),
            `web chat pattern ${pattern.id} is missing`,
        );
        assert.ok(
            existsSync(
                path.join(assetsDir, "patterns", `${pattern.id}.svg`),
            ),
            `native pattern ${pattern.id}.svg is missing`,
        );
    }
    for (const duration of ["fast", "base", "slow"]) {
        assert.ok(
            webCss.includes(`--motion-${duration}: ${contract.motion[duration]}ms`),
            `web motion token ${duration} drifted`,
        );
        assert.ok(
            nativeTheme.includes(
                `motion-${duration}: ${contract.motion[duration]}ms`,
            ),
            `native motion token ${duration} drifted`,
        );
    }
    assert.ok(
        styles.includes('[data-motion="reduced"]'),
        "web reduced-motion override is missing",
    );
    assert.ok(
        styles.includes("@media (prefers-reduced-motion: reduce)"),
        "system reduced-motion override is missing",
    );
});

test("icons render without unresolved currentColor", () => {
    for (const file of readdirSync(path.join(assetsDir, "icons"))) {
        if (!file.endsWith(".svg")) continue;
        const source = read(path.join("assets", "icons", file));
        assert.ok(
            !source.includes("currentColor"),
            `assets/icons/${file} uses currentColor, which native SVG rendering resolves to black`,
        );
    }
});

test("responsive breakpoints use the shared values", () => {
    const phoneMin = contract.breakpoints.phoneMax + 1;
    const tabletMin = contract.breakpoints.tabletMax + 1;
    const native = read("app/ui/app.slint");
    assert.ok(native.includes(`root.width < ${phoneMin}px`));
    assert.ok(native.includes(`root.width >= ${phoneMin}px`));
    assert.ok(native.includes(`root.width < ${tabletMin}px`));

    const css = read("web/src/styles.css");
    assert.ok(css.includes(`max-width: ${contract.breakpoints.phoneMax}px`));
    assert.ok(css.includes(`min-width: ${phoneMin}px`));
    assert.ok(css.includes(`max-width: ${contract.breakpoints.tabletMax}px`));
});
