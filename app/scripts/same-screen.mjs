import { readFileSync } from "node:fs";
import { decodePng, diffImages } from "../../web/e2e/png.mjs";

const [left, right] = process.argv.slice(2);
if (!left || !right) process.exit(2);
try {
    const result = diffImages(
        decodePng(readFileSync(left)),
        decodePng(readFileSync(right)),
        10,
    );
    process.exit(result.ratio < 0.001 ? 0 : 1);
} catch {
    process.exit(2);
}
