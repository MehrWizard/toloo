import { createHash } from "node:crypto";
import {
    readFileSync,
    readdirSync,
    writeFileSync,
} from "node:fs";
import path from "node:path";

const EXCLUDED_FILES = new Set(["sw.js"]);

export function collectPrecache(distDir) {
    const files = [];
    walk(distDir, "", files);
    return files.sort();
}

function walk(dir, prefix, files) {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
        const relative = prefix ? `${prefix}/${entry.name}` : entry.name;
        if (entry.isDirectory()) {
            walk(path.join(dir, entry.name), relative, files);
            continue;
        }
        if (!entry.isFile()) continue;
        if (EXCLUDED_FILES.has(relative) || entry.name.startsWith(".")) continue;
        if (entry.name.endsWith(".map")) continue;
        files.push(relative);
    }
}

export function hashPrecache(distDir, files) {
    const hash = createHash("sha256");
    for (const file of files) {
        hash.update(file);
        hash.update("\0");
        hash.update(readFileSync(path.join(distDir, file)));
        hash.update("\0");
    }
    return hash.digest("hex").slice(0, 16);
}

export function renderServiceWorker(template, version, entries) {
    for (const placeholder of ["__CACHE_VERSION__", "__PRECACHE__"]) {
        if (!template.includes(placeholder)) {
            throw new Error(`service worker template is missing ${placeholder}`);
        }
    }
    return template
        .replace("__CACHE_VERSION__", version)
        .replace("__PRECACHE__", JSON.stringify(entries));
}

export function buildServiceWorker({ distDir, templatePath }) {
    const entries = collectPrecache(distDir);
    if (!entries.includes("index.html")) {
        throw new Error("web build is missing index.html");
    }
    const version = hashPrecache(distDir, entries);
    const template = readFileSync(templatePath, "utf8");
    const output = renderServiceWorker(template, version, entries);
    writeFileSync(path.join(distDir, "sw.js"), output);
    return { version, entries };
}
