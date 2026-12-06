import zlib from "node:zlib";

const SIGNATURE = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);

/** Decode 8-bit RGB/RGBA PNG into RGBA pixels. */
export function decodePng(buffer) {
    if (!buffer.subarray(0, 8).equals(SIGNATURE)) {
        throw new Error("not a PNG");
    }
    let pos = 8;
    let width = 0;
    let height = 0;
    let bitDepth = 0;
    let colorType = 0;
    const chunks = [];
    while (pos < buffer.length) {
        const length = buffer.readUInt32BE(pos);
        const type = buffer.toString("ascii", pos + 4, pos + 8);
        const data = buffer.subarray(pos + 8, pos + 8 + length);
        if (type === "IHDR") {
            width = data.readUInt32BE(0);
            height = data.readUInt32BE(4);
            bitDepth = data[8];
            colorType = data[9];
        } else if (type === "IDAT") {
            chunks.push(data);
        }
        pos += 12 + length;
    }
    if (bitDepth !== 8) throw new Error(`unsupported PNG depth ${bitDepth}`);
    const channels =
        colorType === 6 ? 4 : colorType === 2 ? 3 : colorType === 0 ? 1 : 0;
    if (!channels) throw new Error(`unsupported PNG color type ${colorType}`);

    const raw = zlib.inflateSync(Buffer.concat(chunks));
    const stride = width * channels;
    const rgba = Buffer.alloc(width * height * 4);
    let previous = Buffer.alloc(stride);
    for (let y = 0; y < height; y += 1) {
        const filter = raw[y * (stride + 1)];
        const line = raw.subarray(
            y * (stride + 1) + 1,
            (y + 1) * (stride + 1),
        );
        const current = Buffer.alloc(stride);
        for (let x = 0; x < stride; x += 1) {
            const left = x >= channels ? current[x - channels] : 0;
            const up = previous[x];
            const upLeft = x >= channels ? previous[x - channels] : 0;
            let value = line[x];
            if (filter === 1) value = (value + left) & 255;
            else if (filter === 2) value = (value + up) & 255;
            else if (filter === 3) value = (value + ((left + up) >> 1)) & 255;
            else if (filter === 4) {
                const p = left + up - upLeft;
                const pa = Math.abs(p - left);
                const pb = Math.abs(p - up);
                const pc = Math.abs(p - upLeft);
                value =
                    (value + (pa <= pb && pa <= pc ? left : pb <= pc ? up : upLeft)) &
                    255;
            }
            current[x] = value;
        }
        for (let x = 0; x < width; x += 1) {
            const source = x * channels;
            const target = (y * width + x) * 4;
            if (channels === 1) {
                rgba[target] = current[source];
                rgba[target + 1] = current[source];
                rgba[target + 2] = current[source];
                rgba[target + 3] = 255;
            } else {
                rgba[target] = current[source];
                rgba[target + 1] = current[source + 1];
                rgba[target + 2] = current[source + 2];
                rgba[target + 3] = channels === 4 ? current[source + 3] : 255;
            }
        }
        previous = current;
    }
    return { width, height, data: rgba };
}

function crc32(buffer) {
    let crc = 0xffffffff;
    for (const byte of buffer) {
        crc ^= byte;
        for (let index = 0; index < 8; index += 1) {
            crc = crc & 1 ? 0xedb88320 ^ (crc >>> 1) : crc >>> 1;
        }
    }
    return (crc ^ 0xffffffff) >>> 0;
}

function chunk(type, data) {
    const output = Buffer.alloc(12 + data.length);
    output.writeUInt32BE(data.length, 0);
    output.write(type, 4, "ascii");
    data.copy(output, 8);
    output.writeUInt32BE(crc32(output.subarray(4, 8 + data.length)), 8 + data.length);
    return output;
}

export function encodePng(image) {
    const { width, height, data } = image;
    const header = Buffer.alloc(13);
    header.writeUInt32BE(width, 0);
    header.writeUInt32BE(height, 4);
    header[8] = 8;
    header[9] = 6;
    const lines = Buffer.alloc(height * (width * 4 + 1));
    for (let y = 0; y < height; y += 1) {
        lines[y * (width * 4 + 1)] = 0;
        data.copy(
            lines,
            y * (width * 4 + 1) + 1,
            y * width * 4,
            (y + 1) * width * 4,
        );
    }
    return Buffer.concat([
        SIGNATURE,
        chunk("IHDR", header),
        chunk("IDAT", zlib.deflateSync(lines)),
        chunk("IEND", Buffer.alloc(0)),
    ]);
}

export function diffImages(expected, actual, threshold = 10) {
    if (expected.width !== actual.width || expected.height !== actual.height) {
        throw new Error(
            `size mismatch: ${expected.width}x${expected.height} vs ${actual.width}x${actual.height}`,
        );
    }
    const total = expected.width * expected.height;
    let changed = 0;
    const diff = {
        width: actual.width,
        height: actual.height,
        data: Buffer.alloc(total * 4),
    };
    for (let index = 0; index < total; index += 1) {
        const offset = index * 4;
        const delta = Math.max(
            Math.abs(expected.data[offset] - actual.data[offset]),
            Math.abs(expected.data[offset + 1] - actual.data[offset + 1]),
            Math.abs(expected.data[offset + 2] - actual.data[offset + 2]),
        );
        if (delta > threshold) {
            changed += 1;
            diff.data[offset] = 255;
            diff.data[offset + 1] = 0;
            diff.data[offset + 2] = 120;
        } else {
            const dim = Math.round(actual.data[offset] * 0.35);
            diff.data[offset] = dim;
            diff.data[offset + 1] = dim;
            diff.data[offset + 2] = dim;
        }
        diff.data[offset + 3] = 255;
    }
    return { changed, total, ratio: changed / total, diff };
}
