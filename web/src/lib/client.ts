import { createMemo, createSignal } from "solid-js";
import * as db from "./db";
import type { EnvelopeRecord, RelayRecord, RoomRecord } from "./db";
import {
    RelayConnection,
    parseEndpoint,
    type RelayEndpoint,
} from "./transport";
import { downloadBytes, downloadText, formatBytes, shortKey } from "./ui";
import { notifyPreview, notifySender } from "./prefs";
import { decryptVault, encryptVault } from "./vault";
import * as protocol from "./wasm";
import type {
    BlobManifest,
    Envelope,
    Identity,
    PrivateBlobContent,
    RoomIdentity,
} from "./wasm";

export type SyncState = "idle" | "syncing" | "offline" | "error";

export interface Reaction {
    emoji: string;
    count: number;
    mine: boolean;
}

export interface Attachment {
    hash: string;
    name: string;
    mime: string;
    size: number;
}

interface BlobMeta extends Attachment {
    manifest: BlobManifest;
    key?: string;
    plainSize?: number;
}

export interface Message {
    eid: string;
    author: string;
    body: string;
    channel: number | null;
    ts: number;
    depth: number;
    tc: number | null;
    envelopeJson: string;
    mine: boolean;
    edited: boolean;
    reactions: Reaction[];
    attachment: Attachment | null;
}

export interface RoomSummary {
    preview: string;
    ts: number;
    unread: number;
}

export interface DmContact {
    sigPub: string;
    encPub: string;
    name: string;
}

export interface DmMessage {
    eid: string;
    peer: string;
    body: string;
    ts: number;
    depth: number;
    mine: boolean;
    attachment: Attachment | null;
}

export interface DmConversation extends DmContact {
    preview: string;
    ts: number;
    unread: number;
}

export interface TransferState {
    active: boolean;
    label: string;
    done: number;
    total: number;
}

const CHAT_CHANNEL = 1;
const ATTACHMENT_PIECE_SIZE = 256 * 1024;
const MAX_ATTACHMENT_BYTES = 16 * 1024 * 1024;
const DEFAULT_RULES = [
    { t: "join", allow: "*" },
    { t: "post", allow: "*" },
];

function base64urlToBytes(value: string): Uint8Array {
    const base64 = value.replace(/-/g, "+").replace(/_/g, "/");
    const padded = base64.padEnd(Math.ceil(base64.length / 4) * 4, "=");
    const binary = atob(padded);
    const bytes = new Uint8Array(binary.length);
    for (let index = 0; index < binary.length; index += 1) {
        bytes[index] = binary.charCodeAt(index);
    }
    return bytes;
}

function bytesToBase64url(bytes: Uint8Array): string {
    let binary = "";
    for (const byte of bytes) binary += String.fromCharCode(byte);
    return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function parseBlobMeta(content: Record<string, unknown> | null): BlobMeta | null {
    if (!content) return null;
    const hash = typeof content.hash === "string" ? content.hash : "";
    const size = typeof content.size === "number" ? content.size : 0;
    const pieceSize =
        typeof content.piece_size === "number" ? content.piece_size : 0;
    const pieces = Array.isArray(content.pieces)
        ? content.pieces.filter((piece): piece is string => typeof piece === "string")
        : [];
    if (!hash || !size || !pieceSize || pieces.length === 0) return null;
    return {
        hash,
        size,
        name:
            typeof content.name === "string" && content.name
                ? content.name
                : "attachment",
        mime:
            typeof content.mime === "string" && content.mime
                ? content.mime
                : "application/octet-stream",
        manifest: { hash, size, piece_size: pieceSize, pieces },
    };
}

function publicAttachment(meta: BlobMeta): Attachment {
    return {
        hash: meta.hash,
        name: meta.name,
        mime: meta.mime,
        size: meta.plainSize ?? meta.size,
    };
}

function randomId(): string {
    if (typeof crypto !== "undefined" && "randomUUID" in crypto) {
        return crypto.randomUUID();
    }
    return `${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}`;
}

function errorText(error: unknown): string {
    return error instanceof Error ? error.message : String(error);
}

function shortRoomName(pub: string): string {
    return `Room ${pub.slice(0, 6)}`;
}

function shortNodeName(pub: string): string {
    return `${pub.slice(0, 8)}…${pub.slice(-4)}`;
}

function previewOf(body: string): string {
    const text = body.replace(/\s+/g, " ").trim();
    return text.length > 44 ? `${text.slice(0, 44)}…` : text;
}

function sameReactions(a: Reaction[], b: Reaction[]): boolean {
    return (
        a.length === b.length &&
        a.every(
            (reaction, index) =>
                reaction.emoji === b[index].emoji &&
                reaction.count === b[index].count &&
                reaction.mine === b[index].mine,
        )
    );
}

function sameMessage(a: Message, b: Message): boolean {
    return (
        a.body === b.body &&
        a.depth === b.depth &&
        a.tc === b.tc &&
        a.mine === b.mine &&
        a.edited === b.edited &&
        sameReactions(a.reactions, b.reactions) &&
        a.attachment?.hash === b.attachment?.hash &&
        a.attachment?.name === b.attachment?.name &&
        a.attachment?.mime === b.attachment?.mime &&
        a.attachment?.size === b.attachment?.size
    );
}

function reconcileMessages(previous: Message[], next: Message[]): Message[] {
    const byEid = new Map(previous.map((message) => [message.eid, message]));
    let changed = previous.length !== next.length;
    const result = next.map((message) => {
        const existing = byEid.get(message.eid);
        if (existing && sameMessage(existing, message)) {
            return existing;
        }
        changed = true;
        return message;
    });
    return changed ? result : previous;
}

function sameDmMessage(a: DmMessage, b: DmMessage): boolean {
    return (
        a.body === b.body &&
        a.depth === b.depth &&
        a.mine === b.mine &&
        a.attachment?.hash === b.attachment?.hash &&
        a.attachment?.name === b.attachment?.name &&
        a.attachment?.mime === b.attachment?.mime &&
        a.attachment?.size === b.attachment?.size
    );
}

function reconcileDmThreads(
    previous: Record<string, DmMessage[]>,
    next: Record<string, DmMessage[]>,
): Record<string, DmMessage[]> {
    let changed =
        Object.keys(previous).length !== Object.keys(next).length ||
        Object.keys(previous).some((peer) => !(peer in next));
    const result: Record<string, DmMessage[]> = {};
    for (const [peer, messages] of Object.entries(next)) {
        const old = previous[peer];
        if (!old || old.length !== messages.length) {
            result[peer] = messages;
            changed = true;
            continue;
        }
        const oldByEid = new Map(old.map((message) => [message.eid, message]));
        let threadChanged = false;
        const thread = messages.map((message) => {
            const existing = oldByEid.get(message.eid);
            if (existing && sameDmMessage(existing, message)) return existing;
            threadChanged = true;
            return message;
        });
        result[peer] = threadChanged ? thread : old;
        if (threadChanged) changed = true;
    }
    return changed ? result : previous;
}

function editIsNewer(candidate: EnvelopeRecord, current: EnvelopeRecord): boolean {
    if (candidate.depth !== current.depth) return candidate.depth > current.depth;
    const candidateOrder = candidate.tc ?? candidate.ts;
    const currentOrder = current.tc ?? current.ts;
    if (candidateOrder !== currentOrder) return candidateOrder > currentOrder;
    if (candidate.ts !== current.ts) return candidate.ts > current.ts;
    return candidate.eid.localeCompare(current.eid) > 0;
}

function latestEdits(
    records: EnvelopeRecord[],
    blocked: string[],
): Map<string, Map<string, EnvelopeRecord>> {
    const edits = new Map<string, Map<string, EnvelopeRecord>>();
    for (const record of records) {
        if (record.type !== "room.edit" || !record.body) continue;
        if (blocked.includes(record.signer)) continue;
        let target: unknown;
        try {
            target = protocol.info(record.envelope).content?.target;
        } catch {
            continue;
        }
        if (typeof target !== "string" || !target) continue;
        let bySigner = edits.get(target);
        if (!bySigner) {
            bySigner = new Map();
            edits.set(target, bySigner);
        }
        const current = bySigner.get(record.signer);
        if (!current || editIsNewer(record, current)) {
            bySigner.set(record.signer, record);
        }
    }
    return edits;
}

function roomReactions(
    records: EnvelopeRecord[],
    visibleMessages: Set<string>,
    blocked: string[],
    self: string | undefined,
): Map<string, Reaction[]> {
    const targets = new Map<
        string,
        Map<string, { authors: Set<string>; firstTs: number }>
    >();
    for (const record of records) {
        if (record.type !== "room.react") continue;
        if (blocked.includes(record.signer)) continue;
        let target: unknown;
        let emoji: unknown;
        try {
            const content = protocol.info(record.envelope).content;
            target = content?.target;
            emoji = content?.emoji;
        } catch {
            continue;
        }
        if (typeof target !== "string" || !visibleMessages.has(target)) {
            continue;
        }
        if (typeof emoji !== "string" || !emoji) continue;
        let byEmoji = targets.get(target);
        if (!byEmoji) {
            byEmoji = new Map();
            targets.set(target, byEmoji);
        }
        let reaction = byEmoji.get(emoji);
        if (!reaction) {
            reaction = { authors: new Set(), firstTs: record.ts };
            byEmoji.set(emoji, reaction);
        }
        reaction.authors.add(record.signer);
    }

    const output = new Map<string, Reaction[]>();
    for (const [target, byEmoji] of targets) {
        const reactions = [...byEmoji.entries()]
            .map(([emoji, entry]) => ({
                emoji,
                count: entry.authors.size,
                mine: self !== undefined && entry.authors.has(self),
                firstTs: entry.firstTs,
            }))
            .sort(
                (a, b) =>
                    b.count - a.count ||
                    a.firstTs - b.firstTs ||
                    a.emoji.localeCompare(b.emoji),
            )
            .map(({ emoji, count, mine }) => ({ emoji, count, mine }));
        output.set(target, reactions);
    }
    return output;
}

export function createTolooClient() {
    const [initialized, setInitialized] = createSignal(false);
    const [identity, setIdentity] = createSignal<Identity | null>(null);
    const [locked, setLocked] = createSignal(false);
    const [lockMode, setLockMode] = createSignal<"unlock" | "setup" | null>(
        null,
    );
    const [lockError, setLockError] = createSignal("");
    const [vaultAuto, setVaultAuto] = createSignal(true);
    const [relays, setRelays] = createSignal<RelayRecord[]>([]);
    const [rooms, setRooms] = createSignal<RoomRecord[]>([]);
    const [roomSummaries, setRoomSummaries] = createSignal<
        Record<string, RoomSummary>
    >({});
    const [activePub, setActivePub] = createSignal<string | null>(null);
    const [messages, setMessages] = createSignal<Message[]>([]);
    const [dmContacts, setDmContacts] = createSignal<DmContact[]>([]);
    const [transfer, setTransfer] = createSignal<TransferState>({
        active: false,
        label: "",
        done: 0,
        total: 0,
    });
    let transferCancelled = false;

    function beginTransfer(label: string): void {
        transferCancelled = false;
        setTransfer({ active: true, label, done: 0, total: 0 });
    }

    function progressTransfer(done: number, total: number): void {
        setTransfer((current) => ({ ...current, active: true, done, total }));
    }

    function endTransfer(): void {
        setTransfer({ active: false, label: "", done: 0, total: 0 });
    }

    function cancelTransfer(): void {
        if (!transfer().active) return;
        transferCancelled = true;
        setTransfer((current) => ({
            ...current,
            label: "Cancelling transfer…",
        }));
    }

    function checkTransfer(): void {
        if (transferCancelled) throw new Error("Transfer cancelled.");
    }

    const [dmMessages, setDmMessages] = createSignal<
        Record<string, DmMessage[]>
    >({});
    const [dmSummaries, setDmSummaries] = createSignal<
        Record<string, RoomSummary>
    >({});
    const [activeDm, setActiveDm] = createSignal<string | null>(null);
    const [members, setMembers] = createSignal<string[]>([]);
    const [banned, setBanned] = createSignal<string[]>([]);
    const [syncState, setSyncState] = createSignal<SyncState>("idle");
    const [syncing, setSyncing] = createSignal(false);
    const [lastSync, setLastSync] = createSignal<number | null>(null);
    const [relayLatency, setRelayLatency] = createSignal<number | null>(null);
    const [blocked, setBlocked] = createSignal<string[]>([]);
    const [feedback, setFeedback] = createSignal("");

    const activeRoom = createMemo(
        () => rooms().find((room) => room.pub === activePub()) ?? null,
    );
    const activeDmContact = createMemo(
        () => dmContacts().find((contact) => contact.sigPub === activeDm()) ?? null,
    );
    const activeDmMessages = createMemo(
        () => dmMessages()[activeDm() ?? ""] ?? [],
    );
    const dmConversations = createMemo<DmConversation[]>(() => {
        const contacts = new Map(
            dmContacts().map((contact) => [contact.sigPub, contact]),
        );
        for (const peer of Object.keys(dmMessages())) {
            if (!contacts.has(peer)) {
                contacts.set(peer, {
                    sigPub: peer,
                    encPub: "",
                    name: shortNodeName(peer),
                });
            }
        }
        return [...contacts.values()]
            .map((contact) => ({
                ...contact,
                ...(dmSummaries()[contact.sigPub] ?? {
                    preview: "",
                    ts: 0,
                    unread: 0,
                }),
            }))
            .sort((a, b) => b.ts - a.ts || a.name.localeCompare(b.name));
    });

    const connections = new Map<string, RelayConnection>();
    const roomKeys = new Map<string, RoomIdentity>();
    const roomCursors = new Map<string, number>();
    let backgroundRoomIndex = 0;
    const dmCache = new protocol.PairKeyCache(64);
    const dmBodyCache = new Map<string, string>();
    const dmBlobRefCache = new Map<string, string>();
    const dmBlobCache = new Map<string, BlobMeta>();
    let dmReadMarks: Record<string, number> = {};
    let dmSyncInFlight = false;
    let vaultPassphrase: string | null = null;
    let pendingRooms: RoomRecord[] = [];

    function notify(
        text: string,
        kind: "info" | "success" | "error" = "info",
    ): void {
        if (kind === "error") setFeedback(text);
    }

    function dismissFeedback(): void {
        setFeedback("");
    }

    function connectionFor(relay: RelayRecord): RelayConnection {
        const existing = connections.get(relay.id);
        if (existing) return existing;
        const endpoint: RelayEndpoint = { proto: relay.proto, url: relay.url };
        const connection = new RelayConnection(endpoint);
        connections.set(relay.id, connection);
        return connection;
    }

    function closeConnection(id: string): void {
        connections.get(id)?.close();
        connections.delete(id);
    }

    async function refreshSummary(roomPub: string): Promise<void> {
        const records = await db.roomEnvelopes(roomPub);
        const mark = rooms().find((room) => room.pub === roomPub)?.lastReadAt ?? 0;
        const self = identity()?.sigPub;
        const unread = new Set<string>();
        const edits = latestEdits(records, blocked());
        let latest: EnvelopeRecord | null = null;
        let latestBody = "";
        for (const record of records) {
            if (record.type !== "room.message" || !record.body) continue;
            if (blocked().includes(record.signer)) continue;
            const edit = edits.get(record.eid)?.get(record.signer);
            const body = edit?.body ?? record.body;
            if (!latest || record.ts > latest.ts) {
                latest = record;
                latestBody = body;
            }
            if (record.ts > mark && record.signer !== self) {
                unread.add(record.eid);
            }
        }
        setRoomSummaries((current) => ({
            ...current,
            [roomPub]: latest
                ? {
                      preview: previewOf(latestBody),
                      ts: latest.ts,
                      unread: unread.size,
                  }
                : { preview: "", ts: 0, unread: 0 },
        }));
    }

    function hydrateRoomKeys(records: RoomRecord[]): RoomRecord[] {
        return records.map((room) => {
            const key = roomKeys.get(room.pub) ?? room.roomIdentity;
            return key ? { ...room, roomIdentity: key } : room;
        });
    }

    function newDeviceKey(): string {
        return bytesToBase64url(crypto.getRandomValues(new Uint8Array(32)));
    }

    async function deviceVaultKey(): Promise<string> {
        const stored = await db.getDeviceKey();
        if (stored) return stored;
        const key = newDeviceKey();
        await db.saveDeviceKey(key);
        return key;
    }

    async function persistVault(): Promise<void> {
        const current = identity();
        if (!current) return;
        const passphrase = vaultAuto()
            ? await deviceVaultKey()
            : vaultPassphrase;
        if (!passphrase) {
            throw new Error("Unlock the local vault first.");
        }
        vaultPassphrase = passphrase;
        const keys = Object.fromEntries(roomKeys);
        await db.saveVault(await encryptVault(current, keys, passphrase));
    }

    async function applyLoadedRooms(
        records: RoomRecord[],
        active?: string,
    ): Promise<void> {
        const hydrated = hydrateRoomKeys(records);
        setRooms(hydrated);
        await Promise.all(hydrated.map((room) => refreshSummary(room.pub)));
        const selected = active ?? activePub() ?? undefined;
        if (selected && hydrated.some((room) => room.pub === selected)) {
            setActivePub(selected);
            await refreshRoom(selected);
        }
    }

    async function load(): Promise<void> {
        const [
            vault,
            deviceKey,
            legacyIdentity,
            savedRelays,
            savedRooms,
            savedBlocklist,
            savedContacts,
            savedDmReads,
        ] = await Promise.all([
            db.getVault(),
            db.getDeviceKey(),
            db.getIdentity(),
            db.listRelays(),
            db.listRooms(),
            db.getSetting<string[]>("blocklist"),
            db.getSetting<DmContact[]>("dmContacts"),
            db.getSetting<Record<string, number>>("dmReadMarks"),
        ]);
        setRelays(savedRelays);
        setBlocked(savedBlocklist ?? []);
        setDmContacts(savedContacts ?? []);
        dmReadMarks = savedDmReads ?? {};
        if (vault) {
            if (deviceKey) {
                try {
                    const payload = await decryptVault(vault, deviceKey);
                    vaultPassphrase = deviceKey;
                    setVaultAuto(true);
                    roomKeys.clear();
                    for (const [pub, key] of Object.entries(payload.roomKeys)) {
                        roomKeys.set(pub, key);
                    }
                    setIdentity(payload.identity);
                    resetDmState();
                    for (const room of savedRooms) {
                        if (room.roomIdentity) await db.saveRoom(room);
                    }
                    await db.deleteIdentity();
                    setLocked(false);
                    setLockMode(null);
                    const active = await db.getSetting<string>("activeRoom");
                    await applyLoadedRooms(savedRooms, active || undefined);
                    await refreshDms();
                    setInitialized(true);
                    return;
                } catch {
                    // Fall through to the passphrase lock screen.
                }
            }
            for (const room of savedRooms) {
                if (room.roomIdentity) await db.saveRoom(room);
            }
            await db.deleteIdentity();
            setVaultAuto(false);
            setLockMode("unlock");
            setLocked(true);
            setInitialized(true);
            return;
        }
        if (legacyIdentity) {
            setIdentity(legacyIdentity);
            pendingRooms = savedRooms;
            for (const room of savedRooms) {
                if (room.roomIdentity) {
                    roomKeys.set(room.pub, room.roomIdentity);
                }
            }
            vaultPassphrase = await deviceVaultKey();
            setVaultAuto(true);
            await persistVault();
            await db.deleteIdentity();
            for (const room of savedRooms) await db.saveRoom(room);
            pendingRooms = [];
            setLocked(false);
            setLockMode(null);
            const active = await db.getSetting<string>("activeRoom");
            await applyLoadedRooms(savedRooms, active || undefined);
            await refreshDms();
            setInitialized(true);
            return;
        }
        vaultPassphrase = null;
        setVaultAuto(true);
        const active = await db.getSetting<string>("activeRoom");
        await applyLoadedRooms(savedRooms, active || undefined);
        await refreshDms();
        setInitialized(true);
    }

    async function unlockVault(passphrase: string): Promise<void> {
        setLockError("");
        try {
            const blob = await db.getVault();
            if (!blob) throw new Error("No local vault exists.");
            const payload = await decryptVault(blob, passphrase);
            vaultPassphrase = passphrase;
            setVaultAuto(false);
            await db.deleteDeviceKey();
            roomKeys.clear();
            for (const [pub, key] of Object.entries(payload.roomKeys)) {
                roomKeys.set(pub, key);
            }
            setIdentity(payload.identity);
            resetDmState();
            const savedRooms = await db.listRooms();
            for (const room of savedRooms) {
                if (room.roomIdentity) await db.saveRoom(room);
            }
            await db.deleteIdentity();
            setLocked(false);
            setLockMode(null);
            const active = await db.getSetting<string>("activeRoom");
            await applyLoadedRooms(savedRooms, active || undefined);
            await refreshDms();
            setInitialized(true);
        } catch (error) {
            setLockError(errorText(error));
            throw error;
        }
    }

    async function setupVault(passphrase: string): Promise<void> {
        setLockError("");
        try {
            const current = identity();
            if (!current) throw new Error("Create or restore an identity first.");
            const records = pendingRooms.length > 0 ? pendingRooms : rooms();
            for (const room of records) {
                if (room.roomIdentity) {
                    roomKeys.set(room.pub, room.roomIdentity);
                }
            }
            vaultPassphrase = passphrase;
            setVaultAuto(false);
            await persistVault();
            await db.deleteDeviceKey();
            await db.deleteIdentity();
            for (const room of records) await db.saveRoom(room);
            pendingRooms = [];
            setLocked(false);
            setLockMode(null);
            const active = await db.getSetting<string>("activeRoom");
            await applyLoadedRooms(records, active || undefined);
            await refreshDms();
            setInitialized(true);
        } catch (error) {
            setLockError(errorText(error));
            throw error;
        }
    }

    async function installIdentity(next: Identity): Promise<Identity> {
        setIdentity(next);
        resetDmState();
        if (!vaultPassphrase) {
            vaultPassphrase = await deviceVaultKey();
            setVaultAuto(true);
        }
        await persistVault();
        pendingRooms = [];
        setLocked(false);
        setLockMode(null);
        setInitialized(true);
        return next;
    }

    async function enableVaultPassphrase(passphrase: string): Promise<void> {
        if (!passphrase.trim()) throw new Error("Enter a passphrase.");
        if (!identity()) throw new Error("Create or restore an identity first.");
        vaultPassphrase = passphrase;
        setVaultAuto(false);
        try {
            await persistVault();
            await db.deleteDeviceKey();
        } catch (error) {
            setVaultAuto(true);
            vaultPassphrase = await deviceVaultKey();
            throw error;
        }
    }

    async function removeVaultPassphrase(): Promise<void> {
        if (!identity()) throw new Error("Create or restore an identity first.");
        const key = newDeviceKey();
        vaultPassphrase = key;
        setVaultAuto(true);
        await db.saveDeviceKey(key);
        await persistVault();
    }

    async function createIdentity(): Promise<Identity> {
        return installIdentity(protocol.generateIdentity());
    }

    async function restoreIdentity(
        sigSeed: string,
        encPriv: string,
    ): Promise<Identity> {
        return installIdentity(
            protocol.importIdentity(sigSeed.trim(), encPriv.trim()),
        );
    }

    async function restoreIdentityJson(raw: string): Promise<Identity> {
        let value: Record<string, unknown>;
        try {
            value = JSON.parse(raw) as Record<string, unknown>;
        } catch {
            throw new Error("Identity file is not valid JSON.");
        }
        const sig = value.sig as Record<string, unknown> | undefined;
        const enc = value.enc as Record<string, unknown> | undefined;
        const sigSeed =
            (value.sigSeed as string | undefined) ??
            (sig?.priv_key as string | undefined) ??
            (value.sig_priv as string | undefined);
        const encPriv =
            (value.encPriv as string | undefined) ??
            (enc?.priv_key as string | undefined) ??
            (value.enc_priv as string | undefined);
        if (!sigSeed || !encPriv) {
            throw new Error("Identity file is missing private keys.");
        }
        return restoreIdentity(sigSeed, encPriv);
    }

    async function addRelay(raw: string): Promise<RelayRecord> {
        const endpoint = parseEndpoint(raw);
        if (relays().some((relay) => relay.url === endpoint.url)) {
            throw new Error("That relay is already configured.");
        }
        const record: RelayRecord = {
            id: randomId(),
            url: endpoint.url,
            proto: endpoint.proto,
            createdAt: Date.now(),
        };
        await db.saveRelay(record);
        roomCursors.clear();
        setRelays((current) => [...current, record]);
        notify("Relay added.", "success");
        return record;
    }

    async function removeRelay(id: string): Promise<void> {
        closeConnection(id);
        await db.deleteRelay(id);
        roomCursors.clear();
        setRelays((current) => current.filter((relay) => relay.id !== id));
    }

    async function updateRoomRecord(room: RoomRecord): Promise<void> {
        if (
            room.roomIdentity &&
            roomKeys.get(room.pub) !== room.roomIdentity
        ) {
            roomKeys.set(room.pub, room.roomIdentity);
            await persistVault();
        }
        await db.saveRoom(room);
        setRooms((current) =>
            current.map((item) => (item.pub === room.pub ? room : item)),
        );
    }

    async function storeEnvelopeJson(envelopeJson: string): Promise<EnvelopeRecord> {
        const envelope = JSON.parse(envelopeJson) as Envelope;
        const info = protocol.info(envelope);
        const body =
            typeof info.content?.body === "string" ? info.content.body : null;
        const record: EnvelopeRecord = {
            datumId: info.datumId,
            eid: info.eid,
            envelope: JSON.stringify(envelope),
            room: info.room,
            to: info.to,
            type: info.type,
            channel: info.channel,
            ts: info.ts,
            tc: info.tc,
            depth: info.depth,
            signer: info.signer,
            body,
        };
        await db.putEnvelopes([record]);
        return record;
    }

    async function storeVerifiedResponses(raw: string[]): Promise<number> {
        if (raw.length === 0) return 0;
        const envelopes: Envelope[] = [];
        for (const item of raw) {
            try {
                const parsed = JSON.parse(item) as unknown;
                if (
                    typeof parsed === "object" &&
                    parsed !== null &&
                    !Array.isArray(parsed) &&
                    "d" in parsed &&
                    "p" in parsed
                ) {
                    envelopes.push(parsed as Envelope);
                }
            } catch {
                // Ignore malformed relay frames.
            }
        }
        if (envelopes.length === 0) return 0;

        const verdicts = protocol.verifyEnvelopes(envelopes);
        const valid = envelopes.filter((_, index) => verdicts[index]?.ok);
        if (valid.length === 0) return 0;

        const records: EnvelopeRecord[] = [];
        for (const envelope of valid) {
            const info = protocol.info(envelope);
            records.push({
                datumId: info.datumId,
                eid: info.eid,
                envelope: JSON.stringify(envelope),
                room: info.room,
                to: info.to,
                type: info.type,
                channel: info.channel,
                ts: info.ts,
                tc: info.tc,
                depth: info.depth,
                signer: info.signer,
                body:
                    typeof info.content?.body === "string"
                        ? info.content.body
                        : null,
            });
        }
        await db.putEnvelopes(records);
        advanceRoomCursors(records);
        return records.length;
    }

    function advanceRoomCursors(records: EnvelopeRecord[]): void {
        for (const record of records) {
            if (!record.room || record.tc === null) continue;
            const current = roomCursors.get(record.room) ?? 0;
            if (record.tc > current) roomCursors.set(record.room, record.tc);
        }
    }

    async function requestFromRelays(
        offers: Envelope[],
        wantRooms: string[],
        after = 0,
        limit = 500,
        types: string[] = [],
    ): Promise<number> {
        const currentIdentity = identity();
        if (!currentIdentity) throw new Error("Create an identity first.");
        const configured = relays();
        if (configured.length === 0) throw new Error("Add a relay first.");

        const request = protocol.poolExchangeRequest(currentIdentity, {
            offer: offers,
            want: { rooms: wantRooms, types, after, limit },
        });
        const results = await Promise.allSettled(
            configured.map(async (relay) => {
                const started = performance.now();
                const value = await connectionFor(relay).request(request);
                return { value, ms: performance.now() - started };
            }),
        );
        const raw: string[] = [];
        const errors: string[] = [];
        let bestLatency: number | null = null;
        for (const result of results) {
            if (result.status === "fulfilled") {
                raw.push(...result.value.value);
                const ms = Math.round(result.value.ms);
                bestLatency = bestLatency === null ? ms : Math.min(bestLatency, ms);
            } else {
                errors.push(errorText(result.reason));
            }
        }
        if (bestLatency !== null) setRelayLatency(bestLatency);
        if (raw.length === 0 && errors.length === configured.length) {
            throw new Error(errors[0] ?? "All relays are unreachable.");
        }
        return storeVerifiedResponses(raw);
    }

    async function uploadBlobPieces(
        manifest: BlobManifest,
        pieces: Uint8Array[],
    ): Promise<void> {
        const currentIdentity = identity();
        if (!currentIdentity) throw new Error("Create an identity first.");
        const configured = relays();
        if (configured.length === 0) throw new Error("Add a relay first.");
        if (pieces.length !== manifest.pieces.length) {
            throw new Error("Blob piece count mismatch.");
        }
        const total = pieces.length * configured.length;
        let done = 0;
        beginTransfer("Uploading attachment…");
        try {
            let uploaded = false;
            const errors: string[] = [];
            for (const relay of configured) {
                try {
                    for (let index = 0; index < pieces.length; index += 1) {
                        checkTransfer();
                        const envelope = protocol.makeBlobPush(
                            currentIdentity,
                            manifest,
                            index,
                        );
                        const frame = protocol.encodeBlobPushFrame(
                            envelope,
                            manifest.pieces[index],
                            pieces[index],
                        );
                        await connectionFor(relay).uploadFrame(frame);
                        done += 1;
                        progressTransfer(done, total);
                    }
                    uploaded = true;
                } catch (error) {
                    if (error instanceof Error && error.message.startsWith("Transfer cancelled")) {
                        throw error;
                    }
                    errors.push(`${relay.url}: ${errorText(error)}`);
                }
            }
            if (!uploaded) {
                throw new Error(errors[0] ?? "Blob upload failed.");
            }
        } finally {
            endTransfer();
        }
    }

    async function downloadBlobPieces(
        manifest: BlobManifest,
    ): Promise<Uint8Array[]> {
        const currentIdentity = identity();
        if (!currentIdentity) throw new Error("Create an identity first.");
        const configured = relays();
        if (configured.length === 0) throw new Error("Add a relay first.");
        const total = manifest.pieces.length;
        const pieces: Array<Uint8Array | undefined> = Array.from(
            { length: total },
            () => undefined,
        );
        const errors: string[] = [];
        let done = 0;
        beginTransfer("Downloading attachment…");
        try {
            for (const relay of configured) {
                if (pieces.every((piece) => piece !== undefined)) break;
                let relayFailed = false;
                for (let index = 0; index < total; index += 1) {
                    if (pieces[index]) continue;
                    checkTransfer();
                    try {
                        const envelope = protocol.blobFetchRequest(
                            currentIdentity,
                            manifest.pieces[index],
                        );
                        const frame = await connectionFor(relay).requestFrame(
                            JSON.stringify(envelope),
                        );
                        const decoded = protocol.decodeBlobPieceFrame(frame);
                        if (decoded.hash !== manifest.pieces[index]) {
                            throw new Error("Relay sent the wrong blob piece.");
                        }
                        pieces[index] = base64urlToBytes(decoded.data);
                        done += 1;
                        progressTransfer(done, total);
                    } catch (error) {
                        if (
                            error instanceof Error &&
                            error.message.startsWith("Transfer cancelled")
                        ) {
                            throw error;
                        }
                        errors.push(
                            `${relay.url} piece ${index}: ${errorText(error)}`,
                        );
                        relayFailed = true;
                    }
                }
                if (!relayFailed && pieces.every((piece) => piece !== undefined)) {
                    break;
                }
            }
            if (pieces.some((piece) => piece === undefined)) {
                throw new Error(errors[0] ?? "Blob download failed.");
            }
            return pieces as Uint8Array[];
        } finally {
            endTransfer();
        }
    }

    let roomGeneration = 0;

    async function refreshRoom(roomPub: string): Promise<void> {
        const generation = roomGeneration;
        const records = await db.roomEnvelopes(roomPub);
        const currentIdentity = identity();
        const isActive = activePub() === roomPub;
        const edits = latestEdits(records, blocked());

        const deleted = new Set<string>();
        const blobs = new Map<string, BlobMeta>();
        for (const record of records) {
            if (record.type === "room.delete") {
                try {
                    const content = protocol.info(record.envelope).content;
                    const target = content?.target;
                    if (typeof target === "string") deleted.add(target);
                } catch {
                    // Ignore malformed deletion records.
                }
            } else if (record.type === "room.blob") {
                try {
                    const content = protocol.info(record.envelope).content;
                    const meta = parseBlobMeta(content);
                    if (meta) blobs.set(record.eid, meta);
                } catch {
                    // Ignore malformed blob metadata.
                }
            }
        }
        const best = new Map<string, EnvelopeRecord>();
        for (const record of records) {
            if (record.type !== "room.message") continue;
            if (!record.body) continue;
            if (deleted.has(record.eid)) continue;
            if (blocked().includes(record.signer)) continue;
            const previous = best.get(record.eid);
            if (!previous || record.depth > previous.depth) {
                best.set(record.eid, record);
            }
        }
        const reactionMap = roomReactions(
            records,
            new Set(best.keys()),
            blocked(),
            currentIdentity?.sigPub,
        );
        const list: Message[] = [...best.values()]
            .map((record) => {
                const applied = edits.get(record.eid)?.get(record.signer) ?? null;
                let attachment: Attachment | null = null;
                try {
                    const content = protocol.info(record.envelope).content;
                    const blobId = Array.isArray(content?.blobs)
                        ? content.blobs[0]
                        : null;
                    if (typeof blobId === "string") {
                        const meta = blobs.get(blobId);
                        if (meta) attachment = publicAttachment(meta);
                    }
                } catch {
                    // Attachment metadata is optional.
                }
                return {
                    eid: record.eid,
                    author: record.signer,
                    body: applied?.body ?? record.body ?? "",
                    channel: record.channel,
                    ts: record.ts,
                    depth: record.depth,
                    tc: record.tc,
                    envelopeJson: record.envelope,
                    mine: record.signer === currentIdentity?.sigPub,
                    edited: applied !== null,
                    reactions: reactionMap.get(record.eid) ?? [],
                    attachment,
                };
            })
            .sort((a, b) => a.ts - b.ts || a.eid.localeCompare(b.eid));
        if (
            isActive &&
            activePub() === roomPub &&
            generation === roomGeneration
        ) {
            const previous = messages();
            if (
                document.hidden &&
                previous.length > 0 &&
                "Notification" in window &&
                Notification.permission === "granted" &&
                localStorage.getItem("toloo-notifications") !== "0"
            ) {
                const known = new Set(previous.map((message) => message.eid));
                const roomName =
                    rooms().find((room) => room.pub === roomPub)?.name ??
                    "Toloo";
                for (const message of list) {
                    if (known.has(message.eid) || message.mine) continue;
                    const title = notifySender()
                        ? `Toloo · ${roomName} · ${shortKey(message.author, 8)}`
                        : `Toloo · ${roomName}`;
                    new Notification(title, {
                        body: notifyPreview()
                            ? message.body.slice(0, 140)
                            : "New message",
                    });
                }
            }
            const reconciled = reconcileMessages(previous, list);
            if (reconciled !== previous) {
                setMessages(reconciled);
            }
            const membershipEvents = records
                .filter(
                    (record) =>
                        record.tc !== null &&
                        record.channel === -2 &&
                        [
                            "room.join",
                            "room.leave",
                            "room.ban",
                            "room.unban",
                        ].includes(record.type),
                )
                .map((record) => JSON.parse(record.envelope) as Envelope);
            try {
                const state = protocol.membership(roomPub, membershipEvents);
                setMembers(state.members);
                setBanned(state.banned);
            } catch {
                setMembers([]);
                setBanned([]);
            }
        }
        await refreshSummary(roomPub);

        const metadata = records
            .filter(
                (record) =>
                    record.channel === -1 &&
                    record.tc !== null &&
                    (record.type === "room.create" || record.type === "room.update"),
            )
            .sort((a, b) => (a.tc ?? 0) - (b.tc ?? 0));
        const latest = metadata.at(-1);
        if (latest) {
            const envelope = JSON.parse(latest.envelope) as Envelope;
            const content = protocol.info(envelope).content;
            const name = typeof content?.name === "string" ? content.name : null;
            const room = rooms().find((item) => item.pub === roomPub);
            if (name && room && room.name !== name) {
                await updateRoomRecord({ ...room, name });
            }
        }
    }

    async function selectRoom(roomPub: string): Promise<void> {
        const generation = ++roomGeneration;
        setActiveDm(null);
        setActivePub(roomPub);
        setMessages([]);
        setMembers([]);
        setBanned([]);
        await db.saveSetting("activeRoom", roomPub);
        if (generation === roomGeneration) {
            await refreshRoom(roomPub);
        }
    }

    async function markRoomRead(roomPub: string, ts: number): Promise<void> {
        const room = rooms().find((item) => item.pub === roomPub);
        if (!room || ts <= (room.lastReadAt ?? 0)) return;
        await updateRoomRecord({ ...room, lastReadAt: ts });
    }

    /**
     * The browser holding a room key acts as the room authority while online:
     * wrap uncommitted room events in commits and publish them.
     */
    async function commitPending(room: RoomRecord): Promise<number> {
        if (!room.roomIdentity) return 0;
        const records = await db.roomEnvelopes(room.pub);
        const committedEids = new Set(
            records
                .filter((record) => record.depth >= 2)
                .map((record) => record.eid),
        );
        const pending = records.filter(
            (record) =>
                record.depth === 1 &&
                record.room === room.pub &&
                !committedEids.has(record.eid) &&
                record.type !== "room.create" &&
                ["room.message", "room.join", "room.leave", "room.invite"].includes(
                    record.type,
                ),
        );
        if (pending.length === 0) return 0;

        let maxTc = records.reduce(
            (highest, record) => Math.max(highest, record.tc ?? 0),
            0,
        );
        const commits: Envelope[] = [];
        for (const record of pending) {
            const envelope = JSON.parse(record.envelope) as Envelope;
            const tc = Math.max(Date.now(), record.ts, maxTc + 1);
            maxTc = tc;
            const commit = protocol.commitEnvelope(
                envelope,
                room.roomIdentity,
                tc,
            );
            await storeEnvelopeJson(JSON.stringify(commit));
            commits.push(commit);
        }

        if (relays().length > 0) {
            const after = roomCursors.get(room.pub) ?? 0;
            await requestFromRelays(commits, [room.pub], after, 200);
        }
        return commits.length;
    }

    async function syncRoom(roomPub = activePub(), quiet = false): Promise<void> {
        if (!roomPub || !identity()) return;
        if (relays().length === 0) {
            setSyncState("offline");
            return;
        }
        if (syncing()) return;
        setSyncing(true);
        setSyncState("syncing");
        try {
            const after = roomCursors.get(roomPub) ?? 0;
            await requestFromRelays([], [roomPub], after, 500);
            await refreshRoom(roomPub);
            const room = rooms().find((item) => item.pub === roomPub);
            if (room?.roomIdentity) {
                const committed = await commitPending(room);
                if (committed > 0) await refreshRoom(roomPub);
            }
            setLastSync(Date.now());
            setSyncState("idle");
        } catch (error) {
            setSyncState("error");
            if (!quiet) notify(errorText(error), "error");
        } finally {
            setSyncing(false);
        }
    }

    async function createRoom(nameInput: string): Promise<RoomRecord> {
        const currentIdentity = identity();
        if (!currentIdentity) throw new Error("Create an identity first.");
        const name = nameInput.trim() || "Untitled room";
        const roomIdentity: RoomIdentity = protocol.generateRoomIdentity();
        const pair = protocol.roomCreate(
            currentIdentity,
            roomIdentity,
            name,
            DEFAULT_RULES,
        );
        const committedJson = JSON.stringify(pair.committed);
        const room: RoomRecord = {
            pub: roomIdentity.sigPub,
            name,
            createdAt: Date.now(),
            inviteUri: protocol.encodeInvite([pair.committed]),
            roomIdentity,
            roomCreate: committedJson,
        };
        roomKeys.set(room.pub, roomIdentity);
        await persistVault();
        await db.saveRoom(room);
        setRooms((current) => [...current, room]);
        await storeEnvelopeJson(committedJson);
        setActivePub(room.pub);
        await db.saveSetting("activeRoom", room.pub);
        await refreshRoom(room.pub);

        if (relays().length > 0) {
            try {
                await requestFromRelays([pair.committed], [], 0, 0);
                notify("Room created and published.", "success");
            } catch (error) {
                notify(
                    `Room saved locally; relay publish failed: ${errorText(error)}`,
                    "error",
                );
            }
        } else {
            notify("Room created locally. Add a relay to publish it.", "info");
        }
        return room;
    }

    async function joinRoom(input: string): Promise<RoomRecord> {
        const currentIdentity = identity();
        if (!currentIdentity) throw new Error("Create an identity first.");
        const text = input.trim();
        if (!text) throw new Error("Paste an invite or room public key.");

        let roomPub = "";
        let name = "";
        let roomCreate: string | undefined;

        if (text.startsWith("toloo:") || text.includes("\n")) {
            const envelopes = protocol.decodeInvite(text);
            for (const envelope of envelopes) {
                const info = protocol.info(envelope);
                if (info.type === "room.create" && info.room) {
                    roomPub = info.room;
                    const content = info.content;
                    name =
                        typeof content?.name === "string" ? content.name : "";
                    roomCreate = JSON.stringify(envelope);
                    break;
                }
            }
            if (!roomPub) {
                throw new Error("That invite does not contain a room.create.");
            }
        } else {
            if (!/^[A-Za-z0-9_-]{43}$/.test(text)) {
                throw new Error("A room public key must be 43 base64url characters.");
            }
            roomPub = text;
        }

        const existing = rooms().find((room) => room.pub === roomPub);
        let room: RoomRecord;
        if (existing) {
            room = existing;
        } else {
            room = {
                pub: roomPub,
                name: name || shortRoomName(roomPub),
                createdAt: Date.now(),
                roomCreate,
            };
            await db.saveRoom(room);
            setRooms((current) => [...current, room]);
        }

        const join = protocol.roomJoin(currentIdentity, roomPub);
        await storeEnvelopeJson(JSON.stringify(join));
        setActivePub(roomPub);
        await db.saveSetting("activeRoom", roomPub);
        await refreshRoom(roomPub);

        if (relays().length > 0) {
            const offers = roomCreate
                ? [(JSON.parse(roomCreate) as Envelope), join]
                : [join];
            try {
                const after = roomCursors.get(roomPub) ?? 0;
                await requestFromRelays(offers, [roomPub], after, 500);
                await refreshRoom(roomPub);
                notify("Join request sent.", "success");
            } catch (error) {
                notify(`Join saved locally: ${errorText(error)}`, "error");
            }
        } else {
            notify("Join saved locally. Add a relay to send it.", "info");
        }
        return room;
    }

    async function importDiscovery(raw: string): Promise<RoomRecord | null> {
        const text = raw.trim();
        if (!text) throw new Error("Paste a toloo:// link or .toloo file.");
        const envelopes = protocol.decodeInvite(text);
        const knownRooms = new Set(rooms().map((room) => room.pub));
        const knownRelays = new Set(relays().map((relay) => relay.url));
        const additions: RoomRecord[] = [];
        const newRelays: RelayRecord[] = [];
        for (const envelope of envelopes) {
            const info = protocol.info(envelope);
            await storeEnvelopeJson(JSON.stringify(envelope));
            if (
                info.type === "room.create" &&
                info.room &&
                !knownRooms.has(info.room)
            ) {
                const content = info.content;
                const name =
                    typeof content?.name === "string" && content.name.trim()
                        ? content.name
                        : shortRoomName(info.room);
                knownRooms.add(info.room);
                additions.push({
                    pub: info.room,
                    name,
                    createdAt: Date.now(),
                    inviteUri: protocol.encodeInvite([envelope]),
                    roomCreate: JSON.stringify(envelope),
                });
            }
            const endpoints = Array.isArray(info.content?.endpoints)
                ? (info.content?.endpoints as Array<Record<string, unknown>>)
                : [];
            for (const endpoint of endpoints) {
                const proto = typeof endpoint.proto === "string" ? endpoint.proto : "";
                const host = typeof endpoint.host === "string" ? endpoint.host : "";
                if (!proto || !host) continue;
                const port = typeof endpoint.port === "number" ? endpoint.port : null;
                const path =
                    typeof endpoint.path === "string" && endpoint.path !== "/"
                        ? endpoint.path
                        : "";
                const url = `${proto}://${host}${port ? `:${port}` : ""}${path}`;
                if (knownRelays.has(url)) continue;
                try {
                    const parsed = parseEndpoint(url);
                    knownRelays.add(parsed.url);
                    newRelays.push({
                        id: randomId(),
                        url: parsed.url,
                        proto: parsed.proto,
                        createdAt: Date.now(),
                    });
                } catch {
                    // Endpoint protocols unsupported by this browser are skipped.
                }
            }
        }
        for (const room of additions) await db.saveRoom(room);
        for (const relay of newRelays) await db.saveRelay(relay);
        if (additions.length > 0) setRooms((current) => [...current, ...additions]);
        if (newRelays.length > 0) {
            roomCursors.clear();
            setRelays((current) => [...current, ...newRelays]);
        }
        const first = additions[0];
        if (first) {
            setActivePub(first.pub);
            await db.saveSetting("activeRoom", first.pub);
            await refreshRoom(first.pub);
        }
        notify(
            `Imported ${envelopes.length} envelope(s), ${additions.length} room(s), ${newRelays.length} relay(s).`,
            "success",
        );
        return first ?? null;
    }

    async function sendMessage(bodyInput: string): Promise<void> {
        const currentIdentity = identity();
        const room = activeRoom();
        const body = bodyInput.trim();
        if (!currentIdentity) throw new Error("Create an identity first.");
        if (!room) throw new Error("Select a room first.");
        if (!body) return;

        const draft = protocol.roomMessage(
            currentIdentity,
            room.pub,
            CHAT_CHANNEL,
            body,
        );
        let outgoing = draft;
        if (room.roomIdentity) {
            const info = protocol.info(draft);
            outgoing = protocol.commitEnvelope(
                draft,
                room.roomIdentity,
                Math.max(Date.now(), info.ts),
            );
        }
        await storeEnvelopeJson(JSON.stringify(outgoing));
        await refreshRoom(room.pub);

        if (relays().length === 0) {
            notify("Message saved locally: No relay configured", "info");
            return;
        }
        const offers = room.roomCreate
            ? [(JSON.parse(room.roomCreate) as Envelope), outgoing]
            : [outgoing];
        try {
            const after = roomCursors.get(room.pub) ?? 0;
            await requestFromRelays(offers, [room.pub], after, 200);
            await refreshRoom(room.pub);
        } catch (error) {
            notify(`Could not reach a relay: ${errorText(error)}`, "error");
        }
    }

    async function attachmentBytes(file: File): Promise<Uint8Array> {
        if (file.size === 0) throw new Error("Attachment is empty.");
        if (file.size > MAX_ATTACHMENT_BYTES) {
            throw new Error("Attachment is too large (max 16 MiB).");
        }
        return new Uint8Array(await file.arrayBuffer());
    }

    async function sendRoomAttachment(file: File): Promise<void> {
        const currentIdentity = identity();
        const room = activeRoom();
        if (!currentIdentity) throw new Error("Create an identity first.");
        if (!room) throw new Error("Select a room first.");
        const bytes = await attachmentBytes(file);
        const split = protocol.splitBlob(bytes, ATTACHMENT_PIECE_SIZE);
        const pieces = split.pieces.map(base64urlToBytes);
        await uploadBlobPieces(split.manifest, pieces);

        const name = file.name.slice(0, 256) || "attachment";
        const mime = (file.type || "application/octet-stream").slice(0, 128);
        const blobDraft = protocol.roomBlob(
            currentIdentity,
            room.pub,
            CHAT_CHANNEL,
            split.manifest,
            mime,
            name,
        );
        const blobInfo = protocol.info(blobDraft);
        const blobOutgoing = room.roomIdentity
            ? protocol.commitEnvelope(
                  blobDraft,
                  room.roomIdentity,
                  Math.max(Date.now(), blobInfo.ts),
              )
            : blobDraft;
        await storeEnvelopeJson(JSON.stringify(blobOutgoing));

        const messageDraft = protocol.roomMessage(
            currentIdentity,
            room.pub,
            CHAT_CHANNEL,
            name,
            [blobInfo.eid],
        );
        const messageInfo = protocol.info(messageDraft);
        const messageOutgoing = room.roomIdentity
            ? protocol.commitEnvelope(
                  messageDraft,
                  room.roomIdentity,
                  Math.max(Date.now(), messageInfo.ts),
              )
            : messageDraft;
        await storeEnvelopeJson(JSON.stringify(messageOutgoing));
        await refreshRoom(room.pub);

        if (relays().length > 0) {
            const offers = room.roomCreate
                ? [
                      JSON.parse(room.roomCreate) as Envelope,
                      blobOutgoing,
                      messageOutgoing,
                  ]
                : [blobOutgoing, messageOutgoing];
            try {
                await requestFromRelays(
                    offers,
                    [room.pub],
                    roomCursors.get(room.pub) ?? 0,
                    200,
                );
            } catch (error) {
                notify(
                    `Attachment saved locally; relay publish failed: ${errorText(error)}`,
                    "error",
                );
            }
            await refreshRoom(room.pub);
        } else {
            notify("Attachment saved locally. Add a relay to deliver it.", "info");
        }
        notify(`Attached ${name} (${formatBytes(bytes.length)}).`, "success");
    }

    async function sendDmAttachment(peer: string, file: File): Promise<void> {
        const currentIdentity = identity();
        if (!currentIdentity) throw new Error("Create an identity first.");
        const contact = dmContacts().find((item) => item.sigPub === peer);
        if (!contact) throw new Error("Add the recipient first.");
        const bytes = await attachmentBytes(file);
        const encrypted = protocol.encryptBlob(bytes, ATTACHMENT_PIECE_SIZE);
        const pieces = encrypted.pieces.map(base64urlToBytes);
        await uploadBlobPieces(encrypted.manifest, pieces);

        const name = file.name.slice(0, 256) || "attachment";
        const mime = (file.type || "application/octet-stream").slice(0, 128);
        const blobEnvelope = JSON.parse(
            dmCache.makeBlob(
                JSON.stringify(currentIdentity),
                peer,
                contact.encPub,
                JSON.stringify(encrypted.manifest),
                encrypted.key,
                encrypted.plainSize,
                mime,
                name,
            ),
        ) as Envelope;
        const blobInfo = protocol.info(blobEnvelope);
        await storeEnvelopeJson(JSON.stringify(blobEnvelope));
        const messageEnvelope = protocol.makePrivateMessage(
            dmCache,
            currentIdentity,
            peer,
            contact.encPub,
            name,
            [blobInfo.eid],
        );
        const messageRecord = await storeEnvelopeJson(
            JSON.stringify(messageEnvelope),
        );
        dmBodyCache.set(messageRecord.eid, name);
        dmBlobRefCache.set(messageRecord.eid, blobInfo.eid);
        dmBlobCache.set(blobInfo.eid, {
            hash: encrypted.manifest.hash,
            name,
            mime,
            size: encrypted.manifest.size,
            manifest: encrypted.manifest,
            key: encrypted.key,
            plainSize: encrypted.plainSize,
        });
        setActiveDm(peer);

        if (relays().length > 0) {
            try {
                await requestFromRelays(
                    [blobEnvelope, messageEnvelope],
                    [],
                    0,
                    200,
                    ["private.message", "private.blob"],
                );
            } catch (error) {
                notify(
                    `Encrypted attachment saved locally; relay publish failed: ${errorText(error)}`,
                    "error",
                );
            }
        } else {
            notify("Encrypted attachment saved locally. Add a relay.", "info");
        }
        await refreshDms();
        notify(
            `Encrypted ${name} (${formatBytes(bytes.length)}).`,
            "success",
        );
    }

    async function findRoomBlob(hash: string): Promise<BlobMeta | null> {
        const room = activeRoom();
        if (!room) return null;
        const records = await db.roomEnvelopes(room.pub);
        for (const record of records) {
            if (record.type !== "room.blob") continue;
            try {
                const meta = parseBlobMeta(protocol.info(record.envelope).content);
                if (meta?.hash === hash) return meta;
            } catch {
                // Ignore malformed metadata.
            }
        }
        return null;
    }

    function findDmBlob(hash: string): BlobMeta | null {
        for (const meta of dmBlobCache.values()) {
            if (meta.hash === hash) return meta;
        }
        return null;
    }

    async function downloadRoomAttachment(
        attachment: Attachment,
    ): Promise<void> {
        const meta = await findRoomBlob(attachment.hash);
        if (!meta) throw new Error("Attachment metadata not found.");
        if (meta.size > MAX_ATTACHMENT_BYTES) {
            throw new Error("Attachment is too large to download.");
        }
        const pieces = await downloadBlobPieces(meta.manifest);
        const data = protocol.assembleBlob(
            meta.manifest,
            pieces.map(bytesToBase64url),
        );
        downloadBytes(data, attachment.name, attachment.mime);
    }

    async function downloadDmAttachment(
        attachment: Attachment,
    ): Promise<void> {
        if (findDmBlob(attachment.hash) === null) {
            await refreshDms();
        }
        const meta = findDmBlob(attachment.hash);
        if (!meta?.key || meta.plainSize === undefined) {
            throw new Error("Attachment metadata not found.");
        }
        if (meta.plainSize > MAX_ATTACHMENT_BYTES) {
            throw new Error("Attachment is too large to download.");
        }
        if (meta.manifest.size > MAX_ATTACHMENT_BYTES + 1024 * 1024) {
            throw new Error("Encrypted attachment is too large to download.");
        }
        const pieces = await downloadBlobPieces(meta.manifest);
        const total = pieces.reduce((sum, piece) => sum + piece.length, 0);
        if (total !== meta.manifest.size) {
            throw new Error("Encrypted attachment size mismatch.");
        }
        const encrypted = new Uint8Array(total);
        let offset = 0;
        for (const piece of pieces) {
            encrypted.set(piece, offset);
            offset += piece.length;
        }
        const data = protocol.decryptBlob(
            meta.manifest,
            encrypted,
            meta.key,
            meta.plainSize,
        );
        downloadBytes(data, attachment.name, attachment.mime);
    }

    async function renameRoom(
        nameInput: string,
        roomPub = activePub(),
    ): Promise<void> {
        const currentIdentity = identity();
        const room = rooms().find((item) => item.pub === roomPub);
        const name = nameInput.trim();
        if (!currentIdentity) throw new Error("Create an identity first.");
        if (!room) throw new Error("Select a room first.");
        if (!name) throw new Error("Room name cannot be empty.");
        if (!room.roomIdentity) {
            throw new Error("Only the room owner can rename this room.");
        }
        const update = protocol.roomUpdate(currentIdentity, room.roomIdentity, name);
        const info = protocol.info(update);
        const outgoing = protocol.commitEnvelope(
            update,
            room.roomIdentity,
            Math.max(Date.now(), info.ts),
        );
        await storeEnvelopeJson(JSON.stringify(outgoing));
        await updateRoomRecord({ ...room, name });
        await publishEnvelopes(room, [outgoing]);
        await refreshRoom(room.pub);
        notify("Room renamed.", "success");
    }

    async function leaveRoom(roomPub = activePub()): Promise<void> {
        const currentIdentity = identity();
        const room = rooms().find((item) => item.pub === roomPub);
        if (!currentIdentity) throw new Error("Create an identity first.");
        if (!room) throw new Error("Select a room first.");
        const leave = protocol.roomLeave(currentIdentity, room.pub);
        const outgoing = room.roomIdentity
            ? protocol.commitEnvelope(
                  leave,
                  room.roomIdentity,
                  Math.max(Date.now(), protocol.info(leave).ts),
              )
            : leave;
        await storeEnvelopeJson(JSON.stringify(outgoing));
        await publishEnvelopes(room, [outgoing]);
        await removeRoom(room.pub);
        notify("Left the room.", "success");
    }

    async function exportRoomMessages(roomPub = activePub()): Promise<void> {
        if (!roomPub) throw new Error("Select a room first.");
        const records = await db.roomEnvelopes(roomPub);
        if (records.length === 0) throw new Error("No messages to export yet.");
        const envelopes = records.map(
            (record) => JSON.parse(record.envelope) as Envelope,
        );
        const text = protocol.encodeFile(envelopes);
        downloadText(text, `toloo-${roomPub.slice(0, 8)}.toloo`, "text/plain");
        notify(`Exported ${records.length} envelope(s).`, "success");
    }

    async function reactMessage(
        targetEid: string,
        channel: number,
        emoji: string,
    ): Promise<void> {
        const currentIdentity = identity();
        const room = activeRoom();
        const reactionValue = emoji.trim();
        if (!currentIdentity) throw new Error("Create an identity first.");
        if (!room) throw new Error("Select a room first.");
        if (!reactionValue) return;
        const reaction = protocol.roomReact(
            currentIdentity,
            room.pub,
            channel,
            targetEid,
            reactionValue,
        );
        const outgoing = room.roomIdentity
            ? protocol.commitEnvelope(
                  reaction,
                  room.roomIdentity,
                  Math.max(Date.now(), protocol.info(reaction).ts),
              )
            : reaction;
        await storeEnvelopeJson(JSON.stringify(outgoing));
        await refreshRoom(room.pub);
        await publishEnvelopes(room, [outgoing]);
        await refreshRoom(room.pub);
    }

    async function editMessage(
        targetEid: string,
        channel: number,
        bodyInput: string,
    ): Promise<void> {
        const currentIdentity = identity();
        const room = activeRoom();
        const body = bodyInput.trim();
        if (!currentIdentity) throw new Error("Create an identity first.");
        if (!room) throw new Error("Select a room first.");
        if (!body) return;
        const edit = protocol.roomEdit(
            currentIdentity,
            room.pub,
            channel,
            targetEid,
            body,
        );
        const outgoing = room.roomIdentity
            ? protocol.commitEnvelope(
                  edit,
                  room.roomIdentity,
                  Math.max(Date.now(), protocol.info(edit).ts),
              )
            : edit;
        await storeEnvelopeJson(JSON.stringify(outgoing));
        await refreshRoom(room.pub);
        await publishEnvelopes(room, [outgoing]);
        await refreshRoom(room.pub);
        notify("Message edited.", "success");
    }

    async function deleteMessage(targetEid: string): Promise<void> {
        const currentIdentity = identity();
        const room = activeRoom();
        if (!currentIdentity) throw new Error("Create an identity first.");
        if (!room) throw new Error("Select a room first.");
        const deletion = protocol.roomDelete(
            currentIdentity,
            room.pub,
            CHAT_CHANNEL,
            targetEid,
        );
        const outgoing = room.roomIdentity
            ? protocol.commitEnvelope(
                  deletion,
                  room.roomIdentity,
                  Math.max(Date.now(), protocol.info(deletion).ts),
              )
            : deletion;
        await storeEnvelopeJson(JSON.stringify(outgoing));
        await publishEnvelopes(room, [outgoing]);
        await refreshRoom(room.pub);
        notify("Message deleted.", "success");
    }

    async function flagMessage(
        targetEid: string,
        category = "spam",
    ): Promise<void> {
        const currentIdentity = identity();
        const room = activeRoom();
        if (!currentIdentity) throw new Error("Create an identity first.");
        if (!room) throw new Error("Select a room first.");
        const flag = protocol.roomFlag(
            currentIdentity,
            room.pub,
            targetEid,
            category,
        );
        const outgoing = room.roomIdentity
            ? protocol.commitEnvelope(
                  flag,
                  room.roomIdentity,
                  Math.max(Date.now(), protocol.info(flag).ts),
              )
            : flag;
        await storeEnvelopeJson(JSON.stringify(outgoing));
        await publishEnvelopes(room, [outgoing]);
        notify(`Message flagged as ${category}.`, "success");
    }

    async function attestAuthor(
        nodePub: string,
        level: "positive" | "negative",
    ): Promise<void> {
        const currentIdentity = identity();
        if (!currentIdentity) throw new Error("Create an identity first.");
        const attestation = protocol.sideAttestation(
            currentIdentity,
            nodePub,
            level,
        );
        await storeEnvelopeJson(JSON.stringify(attestation));
        if (relays().length > 0) {
            try {
                await requestFromRelays([attestation], [], 0, 200);
            } catch (error) {
                notify(
                    `Attestation saved locally: ${errorText(error)}`,
                    "error",
                );
                return;
            }
        }
        notify(`Attestation recorded: ${level}`, "success");
    }

    async function blockAuthor(nodePub: string): Promise<void> {
        if (blocked().includes(nodePub)) return;
        const next = [...blocked(), nodePub];
        await db.saveSetting("blocklist", next);
        setBlocked(next);
        if (activePub()) await refreshRoom(activePub() as string);
        notify("Author blocked on this device.", "success");
    }

    async function unblockAuthor(nodePub: string): Promise<void> {
        const next = blocked().filter((item) => item !== nodePub);
        await db.saveSetting("blocklist", next);
        setBlocked(next);
        if (activePub()) await refreshRoom(activePub() as string);
        notify("Author unblocked.", "success");
    }

    async function publishEnvelopes(
        room: RoomRecord,
        envelopes: Envelope[],
    ): Promise<void> {
        if (relays().length === 0) return;
        const offers = room.roomCreate
            ? [(JSON.parse(room.roomCreate) as Envelope), ...envelopes]
            : envelopes;
        try {
            const after = roomCursors.get(room.pub) ?? 0;
            await requestFromRelays(offers, [room.pub], after, 200);
        } catch (error) {
            notify(`Saved locally; relay publish failed: ${errorText(error)}`, "error");
        }
    }

    async function removeRoom(roomPub: string): Promise<void> {
        roomCursors.delete(roomPub);
        if (roomKeys.delete(roomPub)) await persistVault();
        await db.deleteRoom(roomPub);
        setRoomSummaries((current) => {
            const next = { ...current };
            delete next[roomPub];
            return next;
        });
        setRooms((current) => {
            const remaining = current.filter((room) => room.pub !== roomPub);
            if (activePub() === roomPub) {
                const next = remaining[0]?.pub ?? null;
                setActivePub(next);
                if (next) {
                    void db.saveSetting("activeRoom", next);
                    void refreshRoom(next);
                } else {
                    void db.saveSetting("activeRoom", "");
                    setMessages([]);
                    setMembers([]);
                }
            }
            return remaining;
        });
    }

    function exportIdentity(): string {
        const current = identity();
        if (!current) throw new Error("No identity loaded.");
        return JSON.stringify(current, null, 2);
    }

    async function removeIdentity(): Promise<void> {
        await db.deleteVault();
        await db.deleteDeviceKey();
        await db.deleteIdentity();
        roomKeys.clear();
        roomCursors.clear();
        backgroundRoomIndex = 0;
        pendingRooms = [];
        vaultPassphrase = null;
        setVaultAuto(true);
        setIdentity(null);
        resetDmState();
        setLocked(false);
        setLockMode(null);
        setLockError("");
        notify("Identity removed from this device.", "info");
    }

    function resetDmState(): void {
        dmCache.clear();
        dmBodyCache.clear();
        dmBlobRefCache.clear();
        dmBlobCache.clear();
        setActiveDm(null);
        setDmMessages({});
        setDmSummaries({});
    }

    async function addDmContact(
        sigPubInput: string,
        encPubInput: string,
        nameInput = "",
    ): Promise<DmContact> {
        const sigPub = sigPubInput.trim();
        const encPub = encPubInput.trim();
        const keyPattern = /^[A-Za-z0-9_-]{43}$/;
        if (!keyPattern.test(sigPub)) {
            throw new Error("The signing key must be 43 base64url characters.");
        }
        if (!keyPattern.test(encPub)) {
            throw new Error("The encryption key must be 43 base64url characters.");
        }
        if (sigPub === identity()?.sigPub) {
            throw new Error("That is this device's own identity.");
        }
        const existing = dmContacts().find((contact) => contact.sigPub === sigPub);
        const contact: DmContact = {
            sigPub,
            encPub,
            name:
                nameInput.trim() ||
                existing?.name ||
                shortNodeName(sigPub),
        };
        const next = existing
            ? dmContacts().map((item) =>
                  item.sigPub === sigPub ? contact : item,
              )
            : [...dmContacts(), contact];
        setDmContacts(next);
        await db.saveSetting("dmContacts", next);
        await refreshDms();
        return contact;
    }

    async function markDmRead(peer: string): Promise<void> {
        const latest = dmMessages()[peer]?.at(-1)?.ts ?? 0;
        if (latest <= (dmReadMarks[peer] ?? 0)) return;
        dmReadMarks = { ...dmReadMarks, [peer]: latest };
        await db.saveSetting("dmReadMarks", dmReadMarks);
        setDmSummaries((current) => {
            const summary = current[peer];
            return summary
                ? { ...current, [peer]: { ...summary, unread: 0 } }
                : current;
        });
    }

    async function selectDm(peer: string): Promise<void> {
        setActiveDm(peer);
        await markDmRead(peer);
    }

    function clearActiveDm(): void {
        setActiveDm(null);
    }

    async function refreshDms(): Promise<void> {
        const currentIdentity = identity();
        if (!currentIdentity) {
            setDmMessages({});
            setDmSummaries({});
            return;
        }
        const [messageRecords, blobRecords] = await Promise.all([
            db.envelopesByType("private.message"),
            db.envelopesByType("private.blob"),
        ]);
        let contacts = [...dmContacts()];
        let contactsChanged = false;

        const noteSender = (info: protocol.EnvelopeInfo): void => {
            const mine = info.signer === currentIdentity.sigPub;
            if (mine) return;
            const peer = info.signer;
            const senderEncPub =
                typeof info.content?.from === "string" ? info.content.from : "";
            if (!peer || !senderEncPub) return;
            const existing = contacts.find((contact) => contact.sigPub === peer);
            if (existing?.encPub === senderEncPub) return;
            if (existing) {
                existing.encPub = senderEncPub;
                contacts = [...contacts];
            } else {
                contacts = [
                    ...contacts,
                    {
                        sigPub: peer,
                        encPub: senderEncPub,
                        name: shortNodeName(peer),
                    },
                ];
            }
            contactsChanged = true;
        };

        for (const record of [...messageRecords, ...blobRecords]) {
            try {
                noteSender(protocol.info(record.envelope));
            } catch {
                // Ignore malformed private events.
            }
        }

        const best = new Map<string, EnvelopeRecord>();
        for (const record of messageRecords) {
            const previous = best.get(record.eid);
            if (!previous || record.depth > previous.depth) {
                best.set(record.eid, record);
            }
        }

        dmBlobCache.clear();
        for (const record of blobRecords) {
            let envelope: Envelope;
            let info: protocol.EnvelopeInfo;
            try {
                envelope = JSON.parse(record.envelope) as Envelope;
                info = protocol.info(envelope);
            } catch {
                continue;
            }
            const mine = info.signer === currentIdentity.sigPub;
            const peer = mine ? info.to : info.signer;
            if (!peer) continue;
            const contact = contacts.find((item) => item.sigPub === peer);
            let content: PrivateBlobContent | null = null;
            try {
                const opened = mine
                    ? contact?.encPub
                        ? protocol.openSentPrivateMessage(
                              dmCache,
                              envelope,
                              currentIdentity,
                              contact.encPub,
                          )
                        : null
                    : protocol.openPrivateMessage(
                          dmCache,
                          envelope,
                          currentIdentity,
                      );
                content = opened as unknown as PrivateBlobContent | null;
            } catch {
                continue;
            }
            const meta = parseBlobMeta(
                content as unknown as Record<string, unknown> | null,
            );
            if (!meta || typeof content?.blob_key !== "string") continue;
            const plainSize =
                typeof content.plain_size === "number"
                    ? content.plain_size
                    : meta.size;
            dmBlobCache.set(record.eid, {
                ...meta,
                key: content.blob_key,
                plainSize,
            });
        }

        const acks: Envelope[] = [];
        const threads: Record<string, DmMessage[]> = {};
        for (const record of best.values()) {
            let envelope: Envelope;
            let info: protocol.EnvelopeInfo;
            try {
                envelope = JSON.parse(record.envelope) as Envelope;
                info = protocol.info(envelope);
            } catch {
                continue;
            }
            const mine = info.signer === currentIdentity.sigPub;
            const peer = mine ? info.to : info.signer;
            if (!peer) continue;

            let body = dmBodyCache.get(record.eid);
            if (body === undefined) {
                try {
                    const contact = contacts.find(
                        (item) => item.sigPub === peer,
                    );
                    const content = mine
                        ? contact?.encPub
                            ? protocol.openSentPrivateMessage(
                                  dmCache,
                                  envelope,
                                  currentIdentity,
                                  contact.encPub,
                              )
                            : null
                        : protocol.openPrivateMessage(
                              dmCache,
                              envelope,
                              currentIdentity,
                          );
                    body =
                        typeof content?.body === "string"
                            ? content.body
                            : "(empty message)";
                    const blobId = Array.isArray(content?.blobs)
                        ? content.blobs[0]
                        : null;
                    if (typeof blobId === "string") {
                        dmBlobRefCache.set(record.eid, blobId);
                    }
                } catch {
                    body = "(unable to decrypt)";
                }
                dmBodyCache.set(record.eid, body);
            }

            const blobId = dmBlobRefCache.get(record.eid);
            const blob = blobId ? dmBlobCache.get(blobId) : undefined;
            (threads[peer] ??= []).push({
                eid: record.eid,
                peer,
                body,
                ts: info.ts,
                depth: record.depth,
                mine,
                attachment: blob ? publicAttachment(blob) : null,
            });

            if (!mine && record.depth === 1) {
                try {
                    const ack = protocol.wrapPrivateAck(
                        envelope,
                        currentIdentity,
                    );
                    await storeEnvelopeJson(JSON.stringify(ack));
                    acks.push(ack);
                } catch {
                    // An ack failure must not hide the decrypted message.
                }
            }
        }

        for (const messages of Object.values(threads)) {
            messages.sort((a, b) => a.ts - b.ts || a.eid.localeCompare(b.eid));
        }

        const summaries: Record<string, RoomSummary> = {};
        let marksChanged = false;
        for (const [peer, messages] of Object.entries(threads)) {
            const latest = messages.at(-1);
            if (!latest) continue;
            let mark = dmReadMarks[peer] ?? 0;
            if (activeDm() === peer && latest.ts > mark) {
                mark = latest.ts;
                dmReadMarks = { ...dmReadMarks, [peer]: mark };
                marksChanged = true;
            }
            const unread = messages.filter(
                (message) => !message.mine && message.ts > mark,
            ).length;
            summaries[peer] = {
                preview: previewOf(latest.body),
                ts: latest.ts,
                unread,
            };
        }

        if (contactsChanged) {
            setDmContacts(contacts);
            await db.saveSetting("dmContacts", contacts);
        }
        if (marksChanged) {
            await db.saveSetting("dmReadMarks", dmReadMarks);
        }
        const reconciledThreads = reconcileDmThreads(dmMessages(), threads);
        if (reconciledThreads !== dmMessages()) {
            setDmMessages(reconciledThreads);
        }
        setDmSummaries(summaries);
        if (acks.length > 0 && relays().length > 0) {
            try {
                await requestFromRelays(
                    acks,
                    [],
                    0,
                    200,
                    ["private.message"],
                );
            } catch {
                // The ack remains stored locally if publishing fails.
            }
        }
    }

    async function syncDms(quiet = false): Promise<void> {
        const currentIdentity = identity();
        if (!currentIdentity || relays().length === 0 || dmSyncInFlight) {
            return;
        }
        dmSyncInFlight = true;
        try {
            await requestFromRelays(
                [],
                [currentIdentity.sigPub],
                0,
                500,
                ["private.message", "private.blob"],
            );
            await refreshDms();
        } catch (error) {
            if (!quiet) notify(errorText(error), "error");
        } finally {
            dmSyncInFlight = false;
        }
    }

    async function sendDm(peer: string, bodyInput: string): Promise<void> {
        const currentIdentity = identity();
        const contact = dmContacts().find((item) => item.sigPub === peer);
        const body = bodyInput.trim();
        if (!currentIdentity) throw new Error("Create an identity first.");
        if (!contact) throw new Error("Add the recipient first.");
        if (!body) return;

        const envelope = protocol.makePrivateMessage(
            dmCache,
            currentIdentity,
            peer,
            contact.encPub,
            body,
        );
        const record = await storeEnvelopeJson(JSON.stringify(envelope));
        dmBodyCache.set(record.eid, body);
        setActiveDm(peer);
        if (relays().length > 0) {
            try {
                await requestFromRelays(
                    [envelope],
                    [],
                    0,
                    200,
                    ["private.message"],
                );
            } catch (error) {
                notify(
                    `Message saved locally; relay publish failed: ${errorText(error)}`,
                    "error",
                );
            }
        } else {
            notify("Message saved locally. Add a relay to deliver it.", "info");
        }
        await refreshDms();
    }

    function startAutoSync(intervalMs = 4_000): () => void {
        const timer = window.setInterval(() => {
            if (!syncing() && activePub() && relays().length > 0) {
                void syncRoom(activePub() ?? undefined, true);
            }
            void syncDms(true);
        }, intervalMs);

        const syncBackgroundRoom = () => {
            if (syncing() || relays().length === 0) return;
            const active = activePub();
            const background = rooms().filter((room) => room.pub !== active);
            if (background.length === 0) return;
            const room = background[backgroundRoomIndex % background.length];
            backgroundRoomIndex += 1;
            void syncRoom(room.pub, true);
        };
        let backgroundTimer = 0;
        const backgroundDelay = window.setTimeout(() => {
            syncBackgroundRoom();
            backgroundTimer = window.setInterval(syncBackgroundRoom, 60_000);
        }, 25_000);

        return () => {
            window.clearInterval(timer);
            window.clearTimeout(backgroundDelay);
            if (backgroundTimer) window.clearInterval(backgroundTimer);
        };
    }

    return {
        initialized,
        locked,
        lockMode,
        lockError,
        vaultAuto,
        identity,
        relays,
        rooms,
        roomSummaries,
        activePub,
        activeRoom,
        activeDm,
        activeDmContact,
        activeDmMessages,
        dmContacts,
        dmConversations,
        messages,
        members,
        banned,
        blocked,
        feedback,
        dismissFeedback,
        blockAuthor,
        attestAuthor,
        unblockAuthor,
        syncState,
        syncing,
        lastSync,
        relayLatency,
        transfer,
        cancelTransfer,
        load,
        unlockVault,
        setupVault,
        enableVaultPassphrase,
        removeVaultPassphrase,
        createIdentity,
        restoreIdentity,
        restoreIdentityJson,
        addRelay,
        removeRelay,
        createRoom,
        joinRoom,
        importDiscovery,
        selectRoom,
        markRoomRead,
        selectDm,
        clearActiveDm,
        addDmContact,
        syncDms,
        sendDm,
        syncRoom,
        sendMessage,
        sendAttachment: sendRoomAttachment,
        sendDmAttachment,
        downloadRoomAttachment,
        downloadDmAttachment,
        reactMessage,
        editMessage,
        renameRoom,
        leaveRoom,
        exportRoomMessages,
        deleteMessage,
        flagMessage,
        removeRoom,
        exportIdentity,
        removeIdentity,
        notify,
        startAutoSync,
    };
}

export type TolooClient = ReturnType<typeof createTolooClient>;
