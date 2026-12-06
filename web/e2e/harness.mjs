import {
    execFileSync,
    spawn,
    spawnSync,
} from "node:child_process";
import { createServer } from "node:http";
import {
    createReadStream,
    existsSync,
    mkdtempSync,
    rmSync,
    statSync,
    writeFileSync,
} from "node:fs";
import net from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";

const MIME = {
    ".css": "text/css; charset=utf-8",
    ".html": "text/html; charset=utf-8",
    ".js": "text/javascript; charset=utf-8",
    ".json": "application/json",
    ".png": "image/png",
    ".svg": "image/svg+xml",
    ".wasm": "application/wasm",
    ".webmanifest": "application/manifest+json",
};

export async function sleep(ms) {
    await new Promise((resolve) => setTimeout(resolve, ms));
}

export async function poll(fn, timeoutMs = 20000, label = "condition") {
    const deadline = Date.now() + timeoutMs;
    let lastError;
    while (Date.now() < deadline) {
        try {
            const value = await fn();
            if (value) return value;
        } catch (error) {
            lastError = error;
        }
        await sleep(50);
    }
    throw new Error(
        `timed out waiting for ${label}${lastError ? `: ${lastError}` : ""}`,
    );
}

export async function freePort() {
    const server = net.createServer();
    await new Promise((resolve, reject) => {
        server.once("error", reject);
        server.listen(0, "127.0.0.1", resolve);
    });
    const address = server.address();
    const port = typeof address === "object" ? address.port : 0;
    await new Promise((resolve) => server.close(resolve));
    return port;
}

export async function startStaticServer(distDir) {
    const root = path.resolve(distDir);
    const server = createServer((request, response) => {
        try {
            if (request.method !== "GET" && request.method !== "HEAD") {
                response.writeHead(405).end();
                return;
            }
            const url = new URL(request.url ?? "/", "http://127.0.0.1");
            let relative = decodeURIComponent(url.pathname);
            if (relative.endsWith("/")) relative += "index.html";
            const file = path.resolve(root, `.${relative}`);
            if (
                !file.startsWith(`${root}${path.sep}`) ||
                !existsSync(file) ||
                !statSync(file).isFile()
            ) {
                response.writeHead(404).end("not found");
                return;
            }
            response.writeHead(200, {
                "content-type":
                    MIME[path.extname(file)] ?? "application/octet-stream",
                "cache-control": "no-store",
            });
            if (request.method === "HEAD") {
                response.end();
                return;
            }
            createReadStream(file).pipe(response);
        } catch {
            response.writeHead(400).end("bad request");
        }
    });
    await new Promise((resolve, reject) => {
        server.once("error", reject);
        server.listen(0, "127.0.0.1", resolve);
    });
    const address = server.address();
    const port = typeof address === "object" ? address.port : 0;
    return {
        url: `http://127.0.0.1:${port}/`,
        close: () =>
            new Promise((resolve) => {
                server.close(resolve);
            }),
    };
}

export function resolveCli(repoRoot) {
    const suffix = process.platform === "win32" ? ".exe" : "";
    const candidates = [
        process.env.TOLOO_CLI_BIN,
        path.join(repoRoot, "target", "debug", `toloo${suffix}`),
        path.join(repoRoot, "target", "release", `toloo${suffix}`),
    ].filter(Boolean);
    const found = candidates.find((candidate) => existsSync(candidate));
    if (!found) {
        throw new Error(
            "toloo CLI binary not found; run `cargo build -p toloo-cli` or set TOLOO_CLI_BIN.",
        );
    }
    return found;
}

export function findChrome() {
    const candidates = [
        process.env.CHROME_BIN,
        "google-chrome",
        "google-chrome-stable",
        "chromium",
        "chromium-browser",
        "/usr/bin/google-chrome",
        "/usr/bin/chromium",
        "/opt/google/chrome/chrome",
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    ].filter(Boolean);
    for (const candidate of candidates) {
        const probe = spawnSync(candidate, ["--version"], {
            stdio: "ignore",
            timeout: 5000,
        });
        if (probe.status === 0) return candidate;
    }
    throw new Error(
        "Chrome/Chromium not found; install one or set CHROME_BIN.",
    );
}

export async function startRelay({ cliBin, workDir }) {
    const port = await freePort();
    const httpPort = await freePort();
    const identityPath = path.join(workDir, "relay-identity.json");
    const identity = execFileSync(cliBin, ["keygen"], {
        encoding: "utf8",
    });
    writeFileSync(identityPath, identity);
    const child = spawn(
        cliBin,
        [
            "relay",
            "--host",
            "127.0.0.1",
            "--port",
            String(port),
            "--http-port",
            String(httpPort),
            "--http-path",
            "/toloo",
            "--identity",
            identityPath,
            "--db",
            path.join(workDir, "relay-pool"),
        ],
        { stdio: ["ignore", "pipe", "pipe"] },
    );
    let output = "";
    let exited = false;
    child.stdout.on("data", (chunk) => {
        output += chunk.toString();
    });
    child.stderr.on("data", (chunk) => {
        output += chunk.toString();
    });
    child.on("exit", () => {
        exited = true;
    });
    try {
        await poll(
            () => {
                if (exited) throw new Error("relay exited during startup");
                return output.includes("WS relay listening");
            },
            15000,
            "relay startup",
        );
    } catch (error) {
        child.kill("SIGKILL");
        throw new Error(`${error.message}\n${output}`);
    }
    const httpUrl = `http://127.0.0.1:${httpPort}/toloo`;
    try {
        await poll(
            async () => {
                if (exited) throw new Error("relay exited during startup");
                try {
                    const response = await fetch(httpUrl, { method: "OPTIONS" });
                    return response.status === 204;
                } catch {
                    return false;
                }
            },
            15000,
            "HTTP relay startup",
        );
    } catch (error) {
        child.kill("SIGKILL");
        throw new Error(`${error.message}\n${output}`);
    }
    const done = new Promise((resolve) => child.once("exit", resolve));
    return {
        url: `ws://127.0.0.1:${port}`,
        httpUrl,
        close: async () => {
            child.kill("SIGKILL");
            await Promise.race([done, sleep(2000)]);
        },
    };
}

class Cdp {
    constructor(url) {
        this.ws = new WebSocket(url);
        this.nextId = 0;
        this.pending = new Map();
        this.listeners = new Map();
        this.ready = new Promise((resolve, reject) => {
            this.ws.addEventListener("open", resolve, { once: true });
            this.ws.addEventListener("error", reject, { once: true });
        });
        this.ws.addEventListener("message", (event) => {
            const message = JSON.parse(event.data);
            if (!message.id) {
                const listeners = this.listeners.get(message.method);
                if (listeners) {
                    for (const listener of listeners) listener(message.params);
                }
                return;
            }
            const pending = this.pending.get(message.id);
            if (!pending) return;
            this.pending.delete(message.id);
            clearTimeout(pending.timer);
            if (message.error) {
                pending.reject(new Error(message.error.message));
            } else {
                pending.resolve(message.result);
            }
        });
        this.ws.addEventListener("close", () => {
            for (const pending of this.pending.values()) {
                clearTimeout(pending.timer);
                pending.reject(new Error("CDP connection closed"));
            }
            this.pending.clear();
        });
    }

    on(method, listener) {
        const listeners = this.listeners.get(method) ?? [];
        listeners.push(listener);
        this.listeners.set(method, listeners);
    }

    async send(method, params = {}) {
        await this.ready;
        const id = ++this.nextId;
        return new Promise((resolve, reject) => {
            const timer = setTimeout(() => {
                this.pending.delete(id);
                reject(new Error(`CDP ${method} timed out`));
            }, 30000);
            this.pending.set(id, { resolve, reject, timer });
            this.ws.send(JSON.stringify({ id, method, params }));
        });
    }

    close() {
        this.ws.close();
    }
}

export class Page {
    constructor(cdp, name) {
        this.cdp = cdp;
        this.name = name;
    }

    async evaluate(expression, awaitPromise = false) {
        const result = await this.cdp.send("Runtime.evaluate", {
            expression,
            awaitPromise,
            returnByValue: true,
        });
        if (result.exceptionDetails) {
            throw new Error(
                result.exceptionDetails.exception?.description ??
                    result.exceptionDetails.text ??
                    "page evaluation failed",
            );
        }
        return result.result.value;
    }

    wait(expression, label, timeout = 20000) {
        return poll(
            () => this.evaluate(expression),
            timeout,
            `${this.name}: ${label}`,
        );
    }

    async click(selector) {
        const clicked = await this.evaluate(
            `(() => {
                const element = document.querySelector(${JSON.stringify(selector)});
                if (!element) return false;
                element.click();
                return true;
            })()`,
        );
        if (!clicked) throw new Error(`${this.name}: missing ${selector}`);
    }

    async screenshot(file) {
        const result = await this.cdp.send("Page.captureScreenshot", {
            format: "png",
        });
        writeFileSync(file, Buffer.from(result.data, "base64"));
    }

    async clickText(selector, text) {
        const clicked = await this.evaluate(
            `(() => {
                const element = [...document.querySelectorAll(${JSON.stringify(selector)})]
                    .find((node) => node.textContent.includes(${JSON.stringify(text)}));
                if (!element) return false;
                element.click();
                return true;
            })()`,
        );
        if (!clicked) {
            throw new Error(`${this.name}: missing ${selector} with "${text}"`);
        }
    }

    async setValue(selector, value) {
        const set = await this.evaluate(
            `(() => {
                const element = document.querySelector(${JSON.stringify(selector)});
                if (!element) return false;
                const prototype = element instanceof HTMLTextAreaElement
                    ? HTMLTextAreaElement.prototype
                    : HTMLInputElement.prototype;
                const setter = Object.getOwnPropertyDescriptor(prototype, "value").set;
                setter.call(element, ${JSON.stringify(value)});
                element.dispatchEvent(new Event("input", { bubbles: true }));
                return true;
            })()`,
        );
        if (!set) throw new Error(`${this.name}: missing ${selector}`);
    }

    text(selector) {
        return this.evaluate(
            `document.querySelector(${JSON.stringify(selector)})?.textContent ?? ""`,
        );
    }

    bodyText() {
        return this.evaluate("document.body.innerText");
    }

    messageState(text) {
        return this.evaluate(
            `(() => {
                const article = [...document.querySelectorAll(".message")]
                    .find((node) => node.querySelector(".bubble-text")?.textContent === ${JSON.stringify(text)});
                if (!article) return null;
                return {
                    mine: article.classList.contains("mine"),
                    status: article.querySelector(".bubble-status")?.textContent.trim() ?? "",
                };
            })()`,
        );
    }

    waitForMessage(text, timeout = 20000) {
        return this.wait(
            `[...document.querySelectorAll(".bubble-text")].some((node) => node.textContent === ${JSON.stringify(text)})`,
            `message "${text}"`,
            timeout,
        );
    }

    waitForSent(text, timeout = 20000) {
        return this.wait(
            `(() => {
                const article = [...document.querySelectorAll(".message")]
                    .find((node) => node.querySelector(".bubble-text")?.textContent === ${JSON.stringify(text)});
                return article?.querySelector(".bubble-status")?.textContent.trim() === "sent";
            })()`,
            `message "${text}" committed`,
            timeout,
        );
    }

    close() {
        this.cdp.close();
    }
}

export async function launchClient({
    chromeBin,
    appUrl,
    name,
    width = 1200,
    height = 900,
}) {
    const port = await freePort();
    const profile = mkdtempSync(path.join(tmpdir(), `toloo-e2e-${name}-`));
    const child = spawn(
        chromeBin,
        [
            "--headless=new",
            "--no-sandbox",
            "--disable-gpu",
            "--disable-dev-shm-usage",
            "--disable-extensions",
            "--disable-background-networking",
            "--disable-background-timer-throttling",
            "--disable-renderer-backgrounding",
            "--disable-component-update",
            "--disable-sync",
            "--no-first-run",
            "--no-default-browser-check",
            "--remote-allow-origins=*",
            `--window-size=${width},${height}`,
            `--user-data-dir=${profile}`,
            `--remote-debugging-port=${port}`,
            "about:blank",
        ],
        { stdio: "ignore", detached: true },
    );
    child.on("error", () => {});
    let closed = false;
    const close = async () => {
        if (closed) return;
        closed = true;
        try {
            process.kill(-child.pid, "SIGKILL");
        } catch {
            try {
                child.kill("SIGKILL");
            } catch {
                // The browser already exited.
            }
        }
        const done = new Promise((resolve) => child.once("exit", resolve));
        await Promise.race([done, sleep(2000)]);
        rmSync(profile, { recursive: true, force: true });
    };

    try {
        await poll(
            async () => {
                try {
                    const response = await fetch(
                        `http://127.0.0.1:${port}/json/version`,
                    );
                    return response.ok;
                } catch {
                    return false;
                }
            },
            20000,
            `${name}: chrome devtools`,
        );
        const response = await fetch(
            `http://127.0.0.1:${port}/json/new?${encodeURIComponent(appUrl)}`,
            { method: "PUT" },
        );
        if (!response.ok) {
            throw new Error(`${name}: chrome target ${response.status}`);
        }
        const target = await response.json();
        const cdp = new Cdp(target.webSocketDebuggerUrl);
        await cdp.send("Page.enable");
        await cdp.send("Runtime.enable");
        cdp.on("Runtime.consoleAPICalled", (params) => {
            if (params.type !== "error" && params.type !== "warning") return;
            const text = (params.args ?? [])
                .map((arg) => arg.value ?? arg.description ?? "")
                .join(" ");
            console.error(`${name} console.${params.type}: ${text}`);
        });
        cdp.on("Runtime.exceptionThrown", (params) => {
            const details = params.exceptionDetails;
            console.error(
                `${name} exception: ${
                    details?.exception?.description ?? details?.text ?? "unknown"
                }`,
            );
        });
        return { page: new Page(cdp, name), close };
    } catch (error) {
        await close();
        throw error;
    }
}
