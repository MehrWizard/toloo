import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
    findChrome,
    launchClient,
    resolveCli,
    sleep,
    startRelay,
    startStaticServer,
} from "./harness.mjs";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, "../..");
const distDir = path.join(repoRoot, "web", "dist");
const INDEX = path.join(distDir, "index.html");
const ROOM = "E2E Room";
const ALICE_TEXT = "Hello from Alice";
const BOB_TEXT = "Hello from Bob";
const DM_TEXT = "Hello over the encrypted DM";
const SYNC_BUTTON = '[aria-label="Sync room"]';
const ARTIFACTS = process.env.TOLOO_E2E_ARTIFACTS;
const SYNC_IDLE = `(() => {
    const button = document.querySelector(${JSON.stringify(SYNC_BUTTON)});
    return button && !button.disabled && !button.classList.contains("spinning");
})()`;

function sentExpression(text) {
    return `(() => {
        const article = [...document.querySelectorAll(".message")]
            .find((node) => node.querySelector(".bubble-text")?.textContent === ${JSON.stringify(text)});
        return article?.querySelector(".bubble-status")?.textContent.trim() === "sent";
    })()`;
}

async function setupClient(page, relayUrl) {
    await page.wait(`!!document.querySelector(".sidebar")`, "app shell");
    await page.click('[aria-label="Identity and settings"]');
    await page.wait(`!!document.querySelector(".modal-panel")`, "settings");
    await page.clickText(".modal-panel button", "Create identity");
    await page.wait(`!document.querySelector(".lock-screen")`, "device vault ready");
    await page.wait(
        `document.querySelectorAll(".identity-key-block code").length === 2`,
        "identity keys",
    );

    await page.clickText(".settings-tabs button", "Relays");
    await page.setValue(".inline-form input", relayUrl);
    await page.wait(
        `!([...document.querySelectorAll(".inline-form button")].find((node) => node.textContent.includes("Add")))?.disabled`,
        "relay add enabled",
    );
    await page.clickText(".inline-form button", "Add");
    await page.wait(
        `[...document.querySelectorAll(".relay-list code")].some((node) => node.textContent.includes(${JSON.stringify(relayUrl)}))`,
        "relay saved",
    );
    await page.click('.modal-panel [aria-label="Close"]');
    await page.wait(`!document.querySelector(".modal-panel")`, "settings closed");
}

async function openCompose(page, item) {
    await page.click('[aria-label="Start something new"]');
    await page.wait(`!!document.querySelector(".dropdown")`, "compose menu");
    await page.clickText(".dropdown-item", item);
}

async function createRoom(page) {
    await openCompose(page, "New room");
    await page.wait(
        `!!document.querySelector('input[placeholder="Room name (optional)"]')`,
        "new room modal",
    );
    await page.setValue('input[placeholder="Room name (optional)"]', ROOM);
    await page.clickText(".modal-panel button", "Create Room");
    await page.wait(`!document.querySelector(".modal-panel")`, "room modal closed");
    await page.wait(`!!document.querySelector('[aria-label="Message"]')`, "composer");
    await page.wait(
        `document.body.textContent.includes(${JSON.stringify(ROOM)})`,
        "room title",
    );
}

async function sendMessage(page, text) {
    await page.setValue('[aria-label="Message"]', text);
    await page.wait(
        `!document.querySelector('[aria-label="Send message"]')?.disabled`,
        "send enabled",
    );
    await page.click('[aria-label="Send message"]');
    await page.waitForMessage(text, 25000);
    await page.wait(
        `!document.querySelector(".composer")?.classList.contains("sending")`,
        "send finished",
        30000,
    );
}

async function sendDm(page, text) {
    await page.setValue('[aria-label="Private message"]', text);
    await page.wait(
        `!document.querySelector('[aria-label="Send private message"]')?.disabled`,
        "DM send enabled",
    );
    await page.click('[aria-label="Send private message"]');
}

async function identityKeys(page) {
    await page.click('[aria-label="Identity and settings"]');
    await page.wait(`!!document.querySelector(".modal-panel")`, "settings");
    await page.wait(
        `document.querySelectorAll(".identity-key-block code").length === 2`,
        "identity keys",
    );
    const keys = await page.evaluate(
        `[...document.querySelectorAll(".identity-key-block code")].map((node) => node.textContent)`,
    );
    await page.click('.modal-panel [aria-label="Close"]');
    await page.wait(`!document.querySelector(".modal-panel")`, "settings closed");
    return { sigPub: keys[0], encPub: keys[1] };
}

async function addDmContact(page, keys, name) {
    await openCompose(page, "New message");
    await page.wait(
        `!!document.querySelector('input[placeholder="Signing public key"]')`,
        "new DM modal",
    );
    await page.setValue('input[placeholder="Signing public key"]', keys.sigPub);
    await page.setValue(
        'input[placeholder="Encryption public key"]',
        keys.encPub,
    );
    await page.setValue('input[placeholder="Display name (optional)"]', name);
    await page.clickText(".modal-panel button", "Start conversation");
    await page.wait(`!document.querySelector(".modal-panel")`, "DM modal closed");
    await page.wait(
        `[...document.querySelectorAll(".room-row-main .room-row-name")].some((node) => node.textContent === ${JSON.stringify(name)})`,
        "DM row",
    );
}

async function openDm(page, name) {
    await page.clickText(".room-row-main", name);
    await page.wait(
        `!!document.querySelector('[aria-label="Private message"]')`,
        "DM composer",
    );
}

async function syncDmUntil(page, expression, label, timeout = 30000) {
    const deadline = Date.now() + timeout;
    const idle = `(() => {
        const button = document.querySelector('[aria-label="Sync direct messages"]');
        return button && !button.disabled && !button.classList.contains("spinning");
    })()`;
    while (Date.now() < deadline) {
        if (await page.evaluate(expression)) return;
        if (await page.evaluate(idle)) {
            await page.click('[aria-label="Sync direct messages"]');
        }
        await sleep(250);
    }
    throw new Error(`${page.name}: timed out waiting for ${label}`);
}

async function readInvite(page) {
    await page.click('[aria-label="Room actions"]');
    await page.wait(`!!document.querySelector(".dropdown")`, "room menu");
    await page.clickText(".dropdown-item", "Share invite");
    await page.wait(`!!document.querySelector(".invite-box")`, "invite box");
    const invite = await page.evaluate(
        'document.querySelector(".invite-box").value',
    );
    if (!invite) throw new Error("invite is empty");
    await page.clickText(".modal-panel button", "Done");
    await page.wait(`!document.querySelector(".modal-panel")`, "invite closed");
    return invite;
}

async function joinRoom(page, invite) {
    await openCompose(page, "Join room");
    await page.wait(
        `!!document.querySelector('input[placeholder="toloo:// invite or room key"]')`,
        "join room modal",
    );
    await page.setValue(
        'input[placeholder="toloo:// invite or room key"]',
        invite,
    );
    await page.wait(
        `!([...document.querySelectorAll(".modal-panel button")].find((node) => node.textContent.includes("Join Room")))?.disabled`,
        "join enabled",
    );
    await page.clickText(".modal-panel button", "Join Room");
    await page.wait(`!document.querySelector(".modal-panel")`, "join modal closed", 25000);
    await page.wait(`!!document.querySelector('[aria-label="Message"]')`, "composer");
}

async function syncUntil(page, expression, label, timeout = 30000) {
    const deadline = Date.now() + timeout;
    while (Date.now() < deadline) {
        if (await page.evaluate(expression)) return;
        if (await page.evaluate(SYNC_IDLE)) {
            await page.click(SYNC_BUTTON);
        }
        await sleep(250);
    }
    throw new Error(`${page.name}: timed out waiting for ${label}`);
}

async function waitSyncIdle(page) {
    await page.wait(SYNC_IDLE, "sync idle", 30000);
}

async function main() {
    if (!existsSync(INDEX)) {
        throw new Error(
            "web/dist is missing; run `TOLOO_WEB_CSP_INSECURE=1 npm run build` from web/.",
        );
    }
    if (!readFileSync(INDEX, "utf8").includes("http: ws:")) {
        throw new Error(
            "E2E must run against an HTTP build; rebuild with TOLOO_WEB_CSP_INSECURE=1.",
        );
    }
    const chromeBin = findChrome();
    const cliBin = resolveCli(repoRoot);
    const workDir = mkdtempSync(path.join(tmpdir(), "toloo-e2e-"));
    let server;
    let relay;
    let alice;
    let bob;

    try {
        console.log("e2e: starting local relay and static server");
        server = await startStaticServer(distDir);
        relay = await startRelay({ cliBin, workDir });

        console.log("e2e: Alice creates an identity and room");
        alice = await launchClient({
            chromeBin,
            appUrl: server.url,
            name: "alice",
        });
        await setupClient(alice.page, relay.url);
        await createRoom(alice.page);
        await sendMessage(alice.page, ALICE_TEXT);
        await alice.page.waitForSent(ALICE_TEXT, 30000);
        const invite = await readInvite(alice.page);

        console.log("e2e: Bob joins and sends");
        bob = await launchClient({
            chromeBin,
            appUrl: server.url,
            name: "bob",
        });
        await setupClient(bob.page, relay.httpUrl);
        await joinRoom(bob.page, invite);
        await bob.page.waitForMessage(ALICE_TEXT, 30000);
        await sendMessage(bob.page, BOB_TEXT);

        console.log("e2e: key holder commits Bob's pending message");
        await syncUntil(
            alice.page,
            `[...document.querySelectorAll(".bubble-text")].some((node) => node.textContent === ${JSON.stringify(BOB_TEXT)})`,
            "key holder to fetch Bob's message",
        );
        await waitSyncIdle(alice.page);

        console.log("e2e: Bob receives the commit");
        await syncUntil(
            bob.page,
            sentExpression(BOB_TEXT),
            "Bob's message to be committed",
        );

        const bobState = await bob.page.messageState(BOB_TEXT);
        const aliceState = await alice.page.messageState(ALICE_TEXT);
        if (bobState?.status !== "sent" || aliceState?.status !== "sent") {
            throw new Error(
                `unexpected statuses: Bob=${bobState?.status} Alice=${aliceState?.status}`,
            );
        }

        console.log("e2e: inbox shell, appearance, and motion");
        const shell = await alice.page.evaluate(`(() => {
            const tabs = [...document.querySelectorAll(".sidebar-tabs button")].map((node) => node.textContent.trim());
            return {
                tabs,
                hasDmHeading: [...document.querySelectorAll(".sidebar *")].some((node) => node.children.length === 0 && node.textContent.trim() === "Direct messages"),
                hasFab: !!document.querySelector('[aria-label="Start something new"]'),
                hasHeaderCompose: !!document.querySelector('.sidebar-head [aria-label="New message, room, or join"]'),
                hasLatency: !!document.querySelector('.latency-button'),
                hasRelayFooter: !!document.querySelector('.sidebar-foot'),
            };
        })()`);
        if (shell.tabs.join("|") !== "Messages|Mini Apps") {
            throw new Error(`unexpected sidebar tabs: ${shell.tabs.join("|")}`);
        }
        if (shell.hasDmHeading) throw new Error("legacy Direct messages heading is still rendered");
        if (!shell.hasFab) throw new Error("missing compose FAB");
        if (shell.hasHeaderCompose) throw new Error("legacy header compose button is still rendered");
        if (!shell.hasLatency) throw new Error("missing relay latency indicator");
        if (shell.hasRelayFooter) throw new Error("legacy relay footer is still rendered");
        const layout = await alice.page.evaluate(`(() => {
            const fab = document.querySelector(".sidebar-fab")?.getBoundingClientRect();
            const sidebar = document.querySelector(".sidebar")?.getBoundingClientRect();
            const composer = document.querySelector(".composer")?.getBoundingClientRect();
            return {
                fabInside: !!fab && !!sidebar && fab.right <= sidebar.right + 1 && fab.bottom <= sidebar.bottom + 1,
                noHorizontalOverflow: document.documentElement.scrollWidth <= window.innerWidth + 1,
                composerVisible: !composer || (composer.bottom <= window.innerHeight + 1 && composer.top > 0),
            };
        })()`);
        if (!layout.fabInside) throw new Error("compose FAB is outside the sidebar");
        if (!layout.noHorizontalOverflow) throw new Error("the app overflows horizontally");
        if (!layout.composerVisible) throw new Error("the composer is clipped by the viewport");
        if (ARTIFACTS) {
            mkdirSync(ARTIFACTS, { recursive: true });
            await alice.page.screenshot(path.join(ARTIFACTS, "inbox.png"));
        }

        await alice.page.click('[aria-label="Start something new"]');
        await alice.page.wait(`!!document.querySelector(".dropdown")`, "compose menu");
        const composeLabels = await alice.page.evaluate(
            `[...document.querySelectorAll(".dropdown-item span")].map((node) => node.textContent)`,
        );
        for (const label of ["New message", "New room", "Join room", "Import room key"]) {
            if (!composeLabels.includes(label)) {
                throw new Error(`compose menu is missing ${label}`);
            }
        }
        await alice.page.evaluate(
            `document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }))`,
        );
        await alice.page.wait(`!document.querySelector(".dropdown")`, "compose menu closed");

        await alice.page.click('[aria-label="Identity and settings"]');
        await alice.page.clickText(".settings-tabs button", "Appearance");
        const themeChoices = await alice.page.evaluate(
            `document.querySelectorAll(".choice-chip .theme-swatch").length`,
        );
        if (themeChoices < 6) throw new Error("theme palette swatches are missing");
        await alice.page.clickText(".choice-chip", "Midnight");
        await alice.page.wait(
            `document.documentElement.dataset.theme === "midnight"`,
            "midnight theme",
        );
        await alice.page.clickText(".choice-chip", "Waves");
        await alice.page.wait(
            `document.querySelector(".chat")?.dataset.pattern === "waves"`,
            "waves chat background",
        );
        await alice.page.clickText(".ghost-button", "Motion: full");
        await alice.page.wait(
            `document.documentElement.dataset.motion === "reduced"`,
            "reduced motion",
        );
        await alice.page.clickText(".ghost-button", "Motion: reduced");
        await alice.page.click('.modal-panel [aria-label="Close"]');
        await alice.page.wait(`!document.querySelector(".modal-panel")`, "appearance closed");

        const messageMenu = await alice.page.evaluate(`(() => {
            const button = document.querySelector(".message-more");
            if (!button) return null;
            button.click();
            return true;
        })()`);
        if (!messageMenu) throw new Error("missing message actions button");
        await alice.page.wait(`!!document.querySelector(".dropdown")`, "message menu");
        const menu = await alice.page.evaluate(`({
            reactions: document.querySelectorAll(".dropdown-reaction").length,
            labels: [...document.querySelectorAll(".dropdown-item span")].map((node) => node.textContent),
        })`);
        if (menu.reactions !== 5) throw new Error("quick reactions are missing from the message menu");
        for (const label of ["Copy text", "Report message", "Trust author"]) {
            if (!menu.labels.includes(label)) {
                throw new Error(`message menu is missing ${label}`);
            }
        }
        if (menu.labels.includes("Attest +")) {
            throw new Error("legacy attest label is still present");
        }
        await alice.page.evaluate(
            `document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }))`,
        );
        await alice.page.wait(`!document.querySelector(".dropdown")`, "message menu closed");

        console.log("e2e: emoji picker and composer focus");
        await alice.page.click('[aria-label="Emoji"]');
        await alice.page.wait(
            `!!document.querySelector(".emoji-keyboard")`,
            "emoji keyboard",
        );
        if (ARTIFACTS) {
            await alice.page.screenshot(path.join(ARTIFACTS, "emoji.png"));
        }
        const emojiCategories = await alice.page.evaluate(
            `document.querySelectorAll(".emoji-categories button").length`,
        );
        if (emojiCategories < 5) throw new Error("missing emoji categories");
        await alice.page.setValue('[aria-label="Search emoji"]', "pizza");
        await alice.page.wait(
            `[...document.querySelectorAll(".emoji-key")].some((node) => node.textContent === "🍕")`,
            "emoji search result",
        );
        await alice.page.setValue('[aria-label="Search emoji"]', "خنده");
        await alice.page.wait(
            `document.querySelectorAll(".emoji-key").length > 0`,
            "Persian emoji search",
        );
        await alice.page.setValue('[aria-label="Search emoji"]', "pizza");
        await alice.page.wait(
            `[...document.querySelectorAll(".emoji-key")].some((node) => node.textContent === "🍕")`,
            "emoji search result again",
        );
        await alice.page.click(".emoji-key");
        const emojiDraft = await alice.page.evaluate(
            `document.querySelector('[aria-label="Message"]').value`,
        );
        if (!emojiDraft.includes("🍕")) {
            throw new Error("search did not filter the emoji grid");
        }
        await alice.page.click('[aria-label="Emoji"]');
        await alice.page.wait(
            `document.activeElement === document.querySelector('[aria-label="Message"]')`,
            "composer focus after emoji close",
        );
        await alice.page.setValue('[aria-label="Message"]', "");
        const daySeparators = await alice.page.evaluate(
            `document.querySelectorAll(".day-separator").length`,
        );
        if (daySeparators < 1) throw new Error("missing day separator");

        if (ARTIFACTS) {
            await alice.page.screenshot(path.join(ARTIFACTS, "chat.png"));
        }

        console.log("e2e: scroll position and new-message pill");
        await alice.page.cdp.send("Emulation.setDeviceMetricsOverride", {
            width: 900,
            height: 420,
            deviceScaleFactor: 1,
            mobile: false,
        });
        const scrollMessages = Array.from(
            { length: 8 },
            (_, index) => `Scroll message ${index + 1}`,
        );
        for (const text of scrollMessages) {
            await sendMessage(bob.page, text);
        }
        await syncUntil(
            alice.page,
            `[...document.querySelectorAll(".bubble-text")].some((node) => node.textContent === ${JSON.stringify(scrollMessages.at(-1))})`,
            "scroll messages",
        );
        await alice.page.evaluate(
            `(() => {
                const area = document.querySelector(".message-scroll");
                area.scrollTop = 0;
                area.dispatchEvent(new Event("scroll"));
            })()`,
        );
        await sendMessage(bob.page, "New message while reading");
        await syncUntil(
            alice.page,
            `[...document.querySelectorAll(".bubble-text")].some((node) => node.textContent === "New message while reading")`,
            "new message while scrolled up",
        );
        await alice.page.wait(
            `!!document.querySelector(".new-message-pill")`,
            "new-message pill",
        );
        await alice.page.click(".new-message-pill");
        await alice.page.wait(
            `(() => {
                const area = document.querySelector(".message-scroll");
                return !document.querySelector(".new-message-pill")
                    && area.scrollHeight - area.scrollTop - area.clientHeight < 32;
            })()`,
            "jump to bottom",
        );
        await alice.page.cdp.send("Emulation.clearDeviceMetricsOverride");

        console.log("e2e: encrypted DM message");
        const aliceKeys = await identityKeys(alice.page);
        const bobKeys = await identityKeys(bob.page);
        await addDmContact(bob.page, aliceKeys, "Alice E2E");
        await addDmContact(alice.page, bobKeys, "Bob E2E");
        await openDm(bob.page, "Alice E2E");
        await sendDm(bob.page, DM_TEXT);
        await openDm(alice.page, "Bob E2E");
        await syncDmUntil(
            alice.page,
            `[...document.querySelectorAll(".bubble-text")].some((node) => node.textContent === ${JSON.stringify(DM_TEXT)})`,
            "encrypted DM message",
        );

        const textOnly = await alice.page.evaluate(
            `!document.querySelector(".attachment-card, .attachment-input, .composer-attach, .transfer-banner")`,
        );
        if (!textOnly) throw new Error("attachment UI is still present");

        console.log("PASS browser E2E: identity → relay → chat → encrypted DM");
    } catch (error) {
        for (const client of [alice, bob]) {
            if (!client) continue;
            try {
                const text = await client.page.bodyText();
                console.error(
                    `\n${client.page.name} page:\n${text.slice(0, 2000)}`,
                );
            } catch {
                // The browser may already be gone.
            }
        }
        throw error;
    } finally {
        if (alice) await alice.close();
        if (bob) await bob.close();
        if (relay) await relay.close();
        if (server) await server.close();
        rmSync(workDir, { recursive: true, force: true });
    }
}

main().then(
    () => process.exit(0),
    (error) => {
        console.error(error);
        process.exit(1);
    },
);
