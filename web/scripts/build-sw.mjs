import path from "node:path";
import { fileURLToPath } from "node:url";
import { buildServiceWorker } from "./service-worker.mjs";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const webDir = path.dirname(scriptDir);
const { version, entries } = buildServiceWorker({
    distDir: path.join(webDir, "dist"),
    templatePath: path.join(webDir, "sw-template.js"),
});

console.log(
    `generated sw.js (${entries.length} precached files, cache ${version})`,
);
