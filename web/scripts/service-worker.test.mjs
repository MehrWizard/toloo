import {
    mkdirSync,
    mkdtempSync,
    readFileSync,
    rmSync,
    writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, expect, it } from "vitest";
import {
    buildServiceWorker,
    collectPrecache,
    hashPrecache,
    renderServiceWorker,
} from "./service-worker.mjs";

function tempDir() {
    const dir = mkdtempSync(path.join(tmpdir(), "toloo-sw-"));
    writeFileSync(path.join(dir, "index.html"), "<div id=\"root\"></div>");
    mkdirSync(path.join(dir, "assets"));
    writeFileSync(path.join(dir, "assets", "app.js"), "console.log(1);");
    writeFileSync(path.join(dir, "assets", "app.js.map"), "{}");
    writeFileSync(path.join(dir, "sw.js"), "old");
    writeFileSync(path.join(dir, ".hidden"), "ignored");
    return dir;
}

describe("service worker build", () => {
    it("collects precache files in stable order", () => {
        const dir = tempDir();
        try {
            expect(collectPrecache(dir)).toEqual([
                "assets/app.js",
                "index.html",
            ]);
        } finally {
            rmSync(dir, { recursive: true, force: true });
        }
    });

    it("changes the cache version when a public file changes", () => {
        const dir = tempDir();
        try {
            const files = collectPrecache(dir);
            const before = hashPrecache(dir, files);
            writeFileSync(path.join(dir, "index.html"), "<div id=\"root\">new</div>");
            const after = hashPrecache(dir, files);
            expect(after).not.toBe(before);
            expect(after).toMatch(/^[0-9a-f]{16}$/);
        } finally {
            rmSync(dir, { recursive: true, force: true });
        }
    });

    it("renders the version and precache manifest into the template", () => {
        const template = 'const V = "__CACHE_VERSION__"; const P = __PRECACHE__;';
        const rendered = renderServiceWorker(template, "abc123", [
            "index.html",
            "assets/app.js",
        ]);
        expect(rendered).toContain('const V = "abc123";');
        expect(rendered).toContain(
            'const P = ["index.html","assets/app.js"];',
        );
    });

    it("rejects a template without placeholders", () => {
        expect(() => renderServiceWorker("self.addEventListener", "abc", []))
            .toThrow(/__CACHE_VERSION__/);
    });

    it("writes sw.js and excludes it on rebuild", () => {
        const dir = tempDir();
        const templatePath = path.join(dir, ".template");
        writeFileSync(
            templatePath,
            'const V = "__CACHE_VERSION__"; const P = __PRECACHE__;',
        );
        try {
            const first = buildServiceWorker({ distDir: dir, templatePath });
            const second = buildServiceWorker({ distDir: dir, templatePath });
            expect(first.entries).toEqual(second.entries);
            expect(first.version).toBe(second.version);
            const output = readFileSync(path.join(dir, "sw.js"), "utf8");
            expect(output).toContain('"assets/app.js"');
            expect(output).not.toContain('"sw.js"');
        } finally {
            rmSync(dir, { recursive: true, force: true });
        }
    });
});
