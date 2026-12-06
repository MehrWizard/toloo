import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
    findChrome,
    launchClient,
    sleep,
    startStaticServer,
} from "./harness.mjs";
import { decodePng, diffImages, encodePng } from "./png.mjs";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const distDir = path.resolve(scriptDir, "../dist-visual");
const baselineDir = path.join(scriptDir, "baselines");
const artifacts = process.env.TOLOO_VISUAL_ARTIFACTS
    ? path.resolve(process.env.TOLOO_VISUAL_ARTIFACTS)
    : path.join(scriptDir, "artifacts");

const scenes = [
    { name: "inbox", query: "" },
    { name: "emoji", query: "?emoji=1" },
    { name: "theme-midnight", query: "?theme=midnight" },
    { name: "theme-daylight", query: "?theme=daylight" },
    { name: "theme-forest", query: "?theme=forest" },
    { name: "theme-plum", query: "?theme=plum" },
    { name: "theme-rose", query: "?theme=rose" },
    { name: "pattern-grid", query: "?pattern=grid" },
    { name: "pattern-waves", query: "?pattern=waves" },
    { name: "pattern-plain", query: "?pattern=none" },
];

async function capture(chromeBin, url, name) {
    const client = await launchClient({
        chromeBin,
        appUrl: url,
        name,
        width: 1200,
        height: 800,
    });
    try {
        await client.page.cdp.send("Emulation.setDeviceMetricsOverride", {
            width: 1200,
            height: 800,
            deviceScaleFactor: 1,
            mobile: false,
        });
        await client.page.wait(
            `document.readyState === "complete" && !!document.querySelector(".app-shell")`,
            "gallery",
        );
        await client.page.evaluate(
            "document.fonts.ready.then(() => true)",
            true,
        );
        await sleep(250);
        const shot = await client.page.cdp.send("Page.captureScreenshot", {
            format: "png",
        });
        return Buffer.from(shot.data, "base64");
    } finally {
        await client.close();
    }
}

async function main() {
    if (!existsSync(distDir)) {
        throw new Error(
            "web/dist-visual is missing; run TOLOO_GALLERY=1 npm run build:visual",
        );
    }
    mkdirSync(baselineDir, { recursive: true });
    mkdirSync(artifacts, { recursive: true });
    const chromeBin = findChrome();
    const server = await startStaticServer(distDir);
    let failures = 0;
    let created = 0;
    try {
        for (const scene of scenes) {
            const png = await capture(
                chromeBin,
                `${server.url}gallery.html${scene.query}`,
                `visual-${scene.name}`,
            );
            const artifactPath = path.join(artifacts, `${scene.name}.png`);
            writeFileSync(artifactPath, png);
            const baselinePath = path.join(baselineDir, `${scene.name}.png`);
            if (!existsSync(baselinePath)) {
                writeFileSync(baselinePath, png);
                created += 1;
                console.log(
                    `visual: created baseline ${scene.name}.png (commit e2e/baselines)`,
                );
                continue;
            }
            const expected = decodePng(readFileSync(baselinePath));
            const actual = decodePng(png);
            try {
                const result = diffImages(expected, actual);
                const percent = (result.ratio * 100).toFixed(3);
                if (result.ratio > 0.0015) {
                    failures += 1;
                    const diffPath = path.join(
                        artifacts,
                        `${scene.name}-diff.png`,
                    );
                    writeFileSync(diffPath, encodePng(result.diff));
                    console.error(
                        `visual: ${scene.name} differs: ${percent}% (${result.changed} px)`,
                    );
                } else {
                    console.log(`visual: ${scene.name} stable (${percent}% diff)`);
                }
            } catch (error) {
                failures += 1;
                console.error(`visual: ${scene.name}: ${error.message}`);
            }
        }
    } finally {
        await server.close();
    }
    if (created > 0) {
        console.log(
            `visual: ${created} baseline(s) created; rerun after committing them`,
        );
    }
    if (failures > 0) process.exit(1);
}

main().then(
    () => process.exit(0),
    (error) => {
        console.error(error);
        process.exit(1);
    },
);
