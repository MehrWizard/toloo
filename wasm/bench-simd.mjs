#!/usr/bin/env node
// Build scalar and +simd128 wasm packages, then compare envelope parsing.
//
// Both use identical release settings and skip wasm-opt so only the target
// feature differs.
//
// Usage: ./wasm/bench-simd.mjs [--keep]
//
// Requires the wasm32-unknown-unknown target and wasm-bindgen-cli 0.2.126.
// Both packages build in temporary target directories so neither the normal
// Cargo cache nor one build's target flags can affect the other.

import { execFileSync } from "node:child_process";
import { mkdtemp, mkdir, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import os from "node:os";

const BINDGEN_VERSION = "0.2.126";
const KEEP = process.argv.includes("--keep");
const ROUNDS = Number(process.env.BENCH_ROUNDS ?? 5);
const TARGET_MS = Number(process.env.BENCH_TARGET_MS ?? 100);

const here = path.dirname(fileURLToPath(import.meta.url));
const workspace = path.resolve(here, "..");
const tmpRoot = await mkdtemp(path.join(tmpdir(), "toloo-wasm-simd-"));

let sink = 0;

function buildEnv(rustflags) {
    const env = { ...process.env };
    delete env.CARGO_ENCODED_RUSTFLAGS;
    if (rustflags) env.RUSTFLAGS = rustflags;
    else delete env.RUSTFLAGS;
    return env;
}

function cargoBuild(kind, targetDir) {
    const simd = kind === "simd";
    const args = [
        "build",
        "-p",
        "toloo-wasm",
        "--release",
        "--target",
        "wasm32-unknown-unknown",
    ];
    if (simd) args.push("--features", "simd");
    console.log(`building ${kind} wasm...`);
    execFileSync("cargo", args, {
        cwd: workspace,
        stdio: "inherit",
        env: {
            ...buildEnv(simd ? "-C target-feature=+simd128" : ""),
            CARGO_TARGET_DIR: targetDir,
        },
    });
    return path.join(
        targetDir,
        "wasm32-unknown-unknown",
        "release",
        "toloo_wasm.wasm",
    );
}

async function makePackage(kind, targetDir) {
    const wasmPath = cargoBuild(kind, targetDir);
    const outDir = path.join(tmpRoot, kind);
    await mkdir(outDir, { recursive: true });
    execFileSync(
        "wasm-bindgen",
        [
            "--target",
            "web",
            "--out-dir",
            outDir,
            "--out-name",
            "toloo_wasm",
            wasmPath,
        ],
        { cwd: workspace, stdio: "inherit" },
    );

    const bytes = await readFile(path.join(outDir, "toloo_wasm_bg.wasm"));
    const module = await import(
        pathToFileURL(path.join(outDir, "toloo_wasm.js")).href
    );
    await module.default({ module_or_path: bytes });
    return { bytes, module };
}

function timed(fn, iterations) {
    let localSink = 0;
    const start = performance.now();
    for (let i = 0; i < iterations; i += 1) {
        localSink += fn().length;
    }
    const elapsed = performance.now() - start;
    sink = (sink + localSink) >>> 0;
    return (elapsed * 1e6) / iterations;
}

function calibrate(fn) {
    let iterations = 16;
    for (;;) {
        const ns = timed(fn, iterations);
        if ((ns * iterations) / 1e6 >= TARGET_MS || iterations >= 1_000_000) {
            return iterations;
        }
        iterations = Math.min(iterations * 2, 1_000_000);
    }
}

function median(values) {
    const sorted = [...values].sort((a, b) => a - b);
    const mid = Math.floor(sorted.length / 2);
    return sorted.length % 2 === 0
        ? (sorted[mid - 1] + sorted[mid]) / 2
        : sorted[mid];
}

function fmtNs(ns) {
    return ns >= 1000 ? `${(ns / 1000).toFixed(1)} us` : `${ns.toFixed(0)} ns`;
}

function fmtBytes(bytes) {
    return `${(bytes / 1024).toFixed(1)} KiB`;
}

try {
    const version = execFileSync("wasm-bindgen", ["--version"], {
        encoding: "utf8",
    }).trim();
    if (version !== `wasm-bindgen ${BINDGEN_VERSION}`) {
        throw new Error(
            `wasm-bindgen ${BINDGEN_VERSION} required (found ${version})`,
        );
    }

    const scalarTarget = path.join(tmpRoot, "target-scalar");
    const simdTarget = path.join(tmpRoot, "target-simd");

    const scalar = await makePackage("scalar", scalarTarget);
    const simd = await makePackage("simd", simdTarget);

    if (scalar.bytes.equals(simd.bytes)) {
        throw new Error(
            "scalar and SIMD wasm binaries are identical; RUSTFLAGS was not applied",
        );
    }

    const identity = JSON.parse(scalar.module.generateIdentity());
    const room = JSON.parse(scalar.module.generateRoomIdentity());
    const identityJson = JSON.stringify(identity);
    const roomMessage = (size) =>
        scalar.module.makeRoomMessage(
            identityJson,
            room.sigPub,
            1,
            "x".repeat(size),
            null,
        );
    const nodeMessage = (size) =>
        scalar.module.makeNodeEnvelope(
            "node.meta",
            JSON.stringify({ payload: "x".repeat(size) }),
            identity.sigPub,
            identity.sigSeed,
            null,
        );

    const workloads = [];
    for (const size of [256, 4096]) {
        const message = roomMessage(size);
        workloads.push({
            name: `room info ${size}B`,
            scalar: () => scalar.module.envelopeInfo(message),
            simd: () => simd.module.envelopeInfo(message),
        });
    }
    const node = nodeMessage(12288);
    workloads.push({
        name: "node info 12288B",
        scalar: () => scalar.module.envelopeInfo(node),
        simd: () => simd.module.envelopeInfo(node),
    });
    const message = roomMessage(4096);
    workloads.push({
        name: "room verify 4096B",
        scalar: () => scalar.module.verifyChain(message),
        simd: () => simd.module.verifyChain(message),
    });
    workloads.push({
        name: "node verify 12288B",
        scalar: () => scalar.module.verifyChain(node),
        simd: () => simd.module.verifyChain(node),
    });

    const rows = [];
    for (const workload of workloads) {
        if (workload.scalar() !== workload.simd()) {
            throw new Error(`${workload.name}: scalar and SIMD outputs differ`);
        }
        const iterations = calibrate(workload.scalar);
        timed(workload.scalar, Math.max(16, iterations >> 3));
        timed(workload.simd, Math.max(16, iterations >> 3));

        const samples = { scalar: [], simd: [] };
        for (let round = 0; round < ROUNDS; round += 1) {
            const order = round % 2 === 0 ? ["scalar", "simd"] : ["simd", "scalar"];
            for (const kind of order) {
                samples[kind].push(timed(workload[kind], iterations));
            }
        }
        const scalarNs = median(samples.scalar);
        const simdNs = median(samples.simd);
        rows.push({
            name: workload.name,
            iterations,
            scalarNs,
            simdNs,
            delta: ((simdNs - scalarNs) / scalarNs) * 100,
        });
    }

    const cpu = os.cpus()[0]?.model?.trim() || "unknown CPU";
    console.log(`\nWasm SIMD comparison on ${cpu} (${process.platform}/${process.arch}, Node ${process.version})`);
    console.log(`rounds: ${ROUNDS}, median ns/op, lower is better\n`);
    console.log(
        "operation".padEnd(26) +
            "scalar".padStart(12) +
            "simd128".padStart(12) +
            "delta".padStart(10) +
            "iters".padStart(10),
    );
    console.log("-".repeat(70));
    for (const row of rows) {
        console.log(
            row.name.padEnd(26) +
                fmtNs(row.scalarNs).padStart(12) +
                fmtNs(row.simdNs).padStart(12) +
                `${row.delta >= 0 ? "+" : ""}${row.delta.toFixed(1)}%`.padStart(10) +
                String(row.iterations).padStart(10),
        );
    }
    console.log(
        `\nwasm size: scalar ${fmtBytes(scalar.bytes.length)}, ` +
            `simd128 ${fmtBytes(simd.bytes.length)} ` +
            `(+${(((simd.bytes.length - scalar.bytes.length) / scalar.bytes.length) * 100).toFixed(1)}%)`,
    );
    console.log(`sink: ${sink}`);
} finally {
    if (KEEP) {
        console.log(`kept temporary packages in ${tmpRoot}`);
    } else {
        await rm(tmpRoot, { recursive: true, force: true });
    }
}
