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
const screenshot = process.argv[2];
if (!screenshot) {
    console.error(
        "usage: native-baseline.mjs <screenshot.png> [artifact-dir] [scene]",
    );
    process.exit(2);
}
const artifacts = process.argv[3] ? path.resolve(process.argv[3]) : path.dirname(screenshot);
const scene = process.argv[4] ?? "inbox";
const baselinePath = path.join(baselineDir, `native-${scene}.png`);
mkdirSync(baselineDir, { recursive: true });
mkdirSync(artifacts, { recursive: true });

if (!existsSync(baselinePath)) {
    mkdirSync(baselineDir, { recursive: true });
    writeFileSync(baselinePath, readFileSync(screenshot));
    writeFileSync(
        path.join(artifacts, "native-baseline.png"),
        readFileSync(screenshot),
    );
    console.log(
        `native visual: created ${scene} baseline; review and commit app/tests/baselines/native-${scene}.png`,
    );
    process.exit(0);
}

const expected = decodePng(readFileSync(baselinePath));
const actual = decodePng(readFileSync(screenshot));
try {
    const result = diffImages(expected, actual, 10);
    const percent = (result.ratio * 100).toFixed(3);
    writeFileSync(path.join(artifacts, "native.png"), readFileSync(screenshot));
    if (result.ratio > 0.002) {
        writeFileSync(
            path.join(artifacts, "native-diff.png"),
            encodePng(result.diff),
        );
        console.error(
            `native visual: ${scene} differs: ${percent}% (${result.changed} px)`,
        );
        process.exit(1);
    }
    console.log(`native visual: ${scene} stable (${percent}% diff)`);
} catch (error) {
    console.error(`native visual: ${error.message}`);
    process.exit(1);
}
