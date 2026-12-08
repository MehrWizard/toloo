import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
    decodePng,
    diffImages,
    encodePng,
} from "../../web/e2e/png.mjs";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const baselineDir = path.resolve(scriptDir, "../tests/baselines");
const baselinePath = path.join(baselineDir, "native-inbox.png");
const screenshot = process.argv[2];
if (!screenshot) {
    console.error("usage: native-baseline.mjs <screenshot.png> [artifact-dir]");
    process.exit(2);
}
const artifacts = process.argv[3] ? path.resolve(process.argv[3]) : path.dirname(screenshot);
mkdirSync(baselineDir, { recursive: true });
mkdirSync(artifacts, { recursive: true });

if (!existsSync(baselinePath)) {
    mkdirSync(baselineDir, { recursive: true });
    writeFileSync(baselinePath, readFileSync(screenshot));
    writeFileSync(path.join(artifacts, "native-inbox-baseline.png"), readFileSync(screenshot));
    console.log("native visual: created baseline; review and commit app/tests/baselines/native-inbox.png");
    process.exit(0);
}

const expected = decodePng(readFileSync(baselinePath));
const actual = decodePng(readFileSync(screenshot));
try {
    const result = diffImages(expected, actual, 10);
    const percent = (result.ratio * 100).toFixed(3);
    writeFileSync(path.join(artifacts, "native-inbox.png"), readFileSync(screenshot));
    if (result.ratio > 0.002) {
        writeFileSync(
            path.join(artifacts, "native-inbox-diff.png"),
            encodePng(result.diff),
        );
        console.error(
            `native visual: inbox differs: ${percent}% (${result.changed} px)`,
        );
        process.exit(1);
    }
    console.log(`native visual: inbox stable (${percent}% diff)`);
} catch (error) {
    console.error(`native visual: ${error.message}`);
    process.exit(1);
}
