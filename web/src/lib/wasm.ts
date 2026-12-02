import init, {
    PairKeyCache as WasmPairKeyCache,
    RoomRules as WasmRoomRules,
    assembleBlob as wasmAssembleBlob,
    buildMembership as wasmBuildMembership,
    avatarSpec as wasmAvatarSpec,
    canonicalize as wasmCanonicalize,
    coreVersion as wasmCoreVersion,
    decodeBlobPieceFrame as wasmDecodeBlobPieceFrame,
    decodeDiscovery as wasmDecodeDiscovery,
    decryptBlob as wasmDecryptBlob,
    encodeBlobPushFrame as wasmEncodeBlobPushFrame,
    encodeFile as wasmEncodeFile,
    encodeUri as wasmEncodeUri,
    encryptBlob as wasmEncryptBlob,
    envelopeInfo as wasmEnvelopeInfo,
    generateIdentity as wasmGenerateIdentity,
    generateRoomIdentity as wasmGenerateRoomIdentity,
    importIdentity as wasmImportIdentity,
    makeBlobPush as wasmMakeBlobPush,
    makeRoomBlob as wasmMakeRoomBlob,
    makeRoomCreate as wasmMakeRoomCreate,
    makeRoomDelete as wasmMakeRoomDelete,
    makeRoomEdit as wasmMakeRoomEdit,
    makeRoomFlag as wasmMakeRoomFlag,
    makeRoomReact as wasmMakeRoomReact,
    makeRoomJoin as wasmMakeRoomJoin,
    makeRoomLeave as wasmMakeRoomLeave,
    makeRoomMessage as wasmMakeRoomMessage,
    makeRoomUpdate as wasmMakeRoomUpdate,
    makeSideAttestation as wasmMakeSideAttestation,
    requestBlobFetch as wasmRequestBlobFetch,
    requestPoolExchange as wasmRequestPoolExchange,
    splitBlob as wasmSplitBlob,
    verifyChain as wasmVerifyChain,
    verifyChains as wasmVerifyChains,
    wrapCommit as wasmWrapCommit,
    wrapPrivateAck as wasmWrapPrivateAck,
} from "../generated/toloo-wasm/toloo_wasm.js";
import wasmUrl from "../generated/toloo-wasm/toloo_wasm_bg.wasm?url";

export interface Identity {
    sigPub: string;
    sigSeed: string;
    encPub: string;
    encPriv: string;
}

export interface RoomIdentity {
    sigPub: string;
    sigSeed: string;
}

export interface Envelope {
    d: Record<string, unknown>;
    p: string;
}

export interface EnvelopeInfo {
    eid: string;
    datumId: string;
    depth: number;
    type: string;
    channel: number | null;
    ts: number;
    signer: string;
    room: string | null;
    to: string | null;
    tc: number | null;
    content: Record<string, unknown> | null;
}

export interface Verdict {
    ok: boolean;
    error?: string;
}

export interface AvatarSpec {
    cells: number;
    shape: number;
    palette: number;
    grid: boolean[];
    svgPath: string;
}

export interface PrivateMessageContent {
    body?: string;
    blobs?: string[];
}

export interface BlobManifest {
    hash: string;
    size: number;
    piece_size: number;
    pieces: string[];
}

export interface BlobSplit {
    manifest: BlobManifest;
    pieces: string[];
}

export interface EncryptedBlob extends BlobSplit {
    key: string;
    plainSize: number;
}

export interface PrivateBlobContent extends BlobManifest {
    blob_key: string;
    plain_size: number;
    mime?: string;
    name?: string;
}

export interface RoomCreatePair {
    created: Envelope;
    committed: Envelope;
}

export interface PoolExchangePayload {
    offer: Envelope[];
    want: {
        rooms: string[];
        types?: string[];
        after?: number;
        limit?: number;
    };
}

let ready: Promise<void> | null = null;

export function initWasm(): Promise<void> {
    if (ready) return ready;
    const pending = init({ module_or_path: wasmUrl }).then(() => undefined);
    ready = pending;
    return pending;
}

export function coreVersion(): string {
    return wasmCoreVersion();
}

export function avatarSpec(publicKey: string): AvatarSpec {
    return JSON.parse(wasmAvatarSpec(publicKey)) as AvatarSpec;
}

export function generateIdentity(): Identity {
    return JSON.parse(wasmGenerateIdentity()) as Identity;
}

export function importIdentity(sigSeed: string, encPriv: string): Identity {
    return JSON.parse(wasmImportIdentity(sigSeed, encPriv)) as Identity;
}

export function generateRoomIdentity(): RoomIdentity {
    return JSON.parse(wasmGenerateRoomIdentity()) as RoomIdentity;
}

export function roomCreate(
    identity: Identity,
    room: RoomIdentity,
    name: string | null,
    rules: unknown[],
): RoomCreatePair {
    return JSON.parse(
        wasmMakeRoomCreate(
            JSON.stringify(identity),
            JSON.stringify(room),
            name,
            JSON.stringify(rules),
        ),
    ) as RoomCreatePair;
}

export function roomJoin(identity: Identity, roomPub: string): Envelope {
    return JSON.parse(
        wasmMakeRoomJoin(JSON.stringify(identity), roomPub, null),
    ) as Envelope;
}

export function roomMessage(
    identity: Identity,
    roomPub: string,
    channel: number,
    body: string,
    blobs: string[] = [],
): Envelope {
    return JSON.parse(
        wasmMakeRoomMessage(
            JSON.stringify(identity),
            roomPub,
            channel,
            body,
            blobs.length > 0 ? JSON.stringify(blobs) : null,
        ),
    ) as Envelope;
}

export function commitEnvelope(
    envelope: Envelope,
    room: RoomIdentity,
    tc: number,
): Envelope {
    return JSON.parse(
        wasmWrapCommit(JSON.stringify(envelope), JSON.stringify(room), tc),
    ) as Envelope;
}

export function wrapPrivateAck(
    envelope: Envelope,
    identity: Identity,
): Envelope {
    return JSON.parse(
        wasmWrapPrivateAck(JSON.stringify(envelope), JSON.stringify(identity)),
    ) as Envelope;
}

export function info(envelope: Envelope | string): EnvelopeInfo {
    return JSON.parse(
        wasmEnvelopeInfo(
            typeof envelope === "string" ? envelope : JSON.stringify(envelope),
        ),
    ) as EnvelopeInfo;
}

export function verifyEnvelope(envelope: Envelope | string): Verdict {
    return JSON.parse(
        wasmVerifyChain(
            typeof envelope === "string" ? envelope : JSON.stringify(envelope),
        ),
    ) as Verdict;
}

export function verifyEnvelopes(envelopes: Envelope[]): Verdict[] {
    return JSON.parse(wasmVerifyChains(JSON.stringify(envelopes))) as Verdict[];
}

export function poolExchangeRequest(
    identity: Identity,
    payload: PoolExchangePayload,
): string {
    return wasmRequestPoolExchange(
        JSON.stringify(identity),
        JSON.stringify(payload),
    );
}

export function encodeInvite(envelopes: Envelope[]): string {
    return wasmEncodeUri(JSON.stringify(envelopes));
}

export function encodeFile(envelopes: Envelope[]): string {
    return wasmEncodeFile(JSON.stringify(envelopes));
}

export function decodeInvite(input: string): Envelope[] {
    return JSON.parse(wasmDecodeDiscovery(input)) as Envelope[];
}

export function roomLeave(identity: Identity, roomPub: string): Envelope {
    return JSON.parse(
        wasmMakeRoomLeave(JSON.stringify(identity), roomPub),
    ) as Envelope;
}

export function roomUpdate(
    identity: Identity,
    room: RoomIdentity,
    name: string,
): Envelope {
    return JSON.parse(
        wasmMakeRoomUpdate(
            JSON.stringify(identity),
            JSON.stringify({ sigPub: room.sigPub, sigSeed: room.sigSeed }),
            name,
            null,
        ),
    ) as Envelope;
}

export function roomDelete(
    identity: Identity,
    roomPub: string,
    channel: number,
    targetEid: string,
): Envelope {
    return JSON.parse(
        wasmMakeRoomDelete(JSON.stringify(identity), roomPub, channel, targetEid),
    ) as Envelope;
}

export function roomReact(
    identity: Identity,
    roomPub: string,
    channel: number,
    targetEid: string,
    emoji: string,
): Envelope {
    return JSON.parse(
        wasmMakeRoomReact(
            JSON.stringify(identity),
            roomPub,
            channel,
            targetEid,
            emoji,
        ),
    ) as Envelope;
}

export function roomEdit(
    identity: Identity,
    roomPub: string,
    channel: number,
    targetEid: string,
    body: string,
): Envelope {
    return JSON.parse(
        wasmMakeRoomEdit(
            JSON.stringify(identity),
            roomPub,
            channel,
            targetEid,
            body,
        ),
    ) as Envelope;
}

export function roomFlag(
    identity: Identity,
    roomPub: string,
    targetEid: string,
    category: string,
): Envelope {
    return JSON.parse(
        wasmMakeRoomFlag(
            JSON.stringify(identity),
            roomPub,
            targetEid,
            category,
            null,
        ),
    ) as Envelope;
}

export function sideAttestation(
    identity: Identity,
    target: string,
    level: "positive" | "negative" | "neutral",
): Envelope {
    return JSON.parse(
        wasmMakeSideAttestation(JSON.stringify(identity), target, level, null),
    ) as Envelope;
}

export function membership(
    roomPub: string,
    envelopes: Envelope[],
): { members: string[]; banned: string[] } {
    return JSON.parse(
        wasmBuildMembership(roomPub, JSON.stringify(envelopes)),
    ) as { members: string[]; banned: string[] };
}

export function canonicalize(value: unknown): string {
    return wasmCanonicalize(JSON.stringify(value));
}

export function makePrivateMessage(
    cache: WasmPairKeyCache,
    identity: Identity,
    to: string,
    toEncPub: string,
    body: string,
    blobs: string[] = [],
): Envelope {
    return JSON.parse(
        cache.makeMessage(
            JSON.stringify(identity),
            to,
            toEncPub,
            body,
            blobs.length > 0 ? JSON.stringify(blobs) : null,
        ),
    ) as Envelope;
}

export function openPrivateMessage(
    cache: WasmPairKeyCache,
    envelope: Envelope | string,
    identity: Identity,
): PrivateMessageContent {
    return JSON.parse(
        cache.openMessage(
            typeof envelope === "string" ? envelope : JSON.stringify(envelope),
            JSON.stringify(identity),
        ),
    ) as PrivateMessageContent;
}

export function openSentPrivateMessage(
    cache: WasmPairKeyCache,
    envelope: Envelope | string,
    identity: Identity,
    recipientEncPub: string,
): PrivateMessageContent {
    return JSON.parse(
        cache.openSentMessage(
            typeof envelope === "string" ? envelope : JSON.stringify(envelope),
            JSON.stringify(identity),
            recipientEncPub,
        ),
    ) as PrivateMessageContent;
}

export function roomBlob(
    identity: Identity,
    roomPub: string,
    channel: number,
    manifest: BlobManifest,
    mime: string | null,
    name: string | null,
): Envelope {
    return JSON.parse(
        wasmMakeRoomBlob(
            JSON.stringify(identity),
            roomPub,
            channel,
            JSON.stringify(manifest),
            mime,
            name,
        ),
    ) as Envelope;
}

export function splitBlob(data: Uint8Array, pieceSize: number): BlobSplit {
    return JSON.parse(wasmSplitBlob(data, pieceSize)) as BlobSplit;
}

export function encryptBlob(data: Uint8Array, pieceSize: number): EncryptedBlob {
    return JSON.parse(wasmEncryptBlob(data, pieceSize)) as EncryptedBlob;
}

export function assembleBlob(
    manifest: BlobManifest,
    pieces: string[],
): Uint8Array {
    return wasmAssembleBlob(JSON.stringify(manifest), JSON.stringify(pieces));
}

export function decryptBlob(
    manifest: BlobManifest,
    encrypted: Uint8Array,
    key: string,
    plainSize: number,
): Uint8Array {
    return wasmDecryptBlob(
        JSON.stringify(manifest),
        encrypted,
        key,
        plainSize,
    );
}

export function makeBlobPush(
    identity: Identity,
    manifest: BlobManifest,
    pieceIndex: number,
): Envelope {
    return JSON.parse(
        wasmMakeBlobPush(
            JSON.stringify(identity),
            JSON.stringify(manifest),
            pieceIndex,
        ),
    ) as Envelope;
}

export function encodeBlobPushFrame(
    envelope: Envelope | string,
    pieceHash: string,
    data: Uint8Array,
): Uint8Array {
    return wasmEncodeBlobPushFrame(
        typeof envelope === "string" ? envelope : JSON.stringify(envelope),
        pieceHash,
        data,
    );
}

export function decodeBlobPieceFrame(frame: Uint8Array): {
    hash: string;
    data: string;
} {
    return JSON.parse(wasmDecodeBlobPieceFrame(frame)) as {
        hash: string;
        data: string;
    };
}

export function blobFetchRequest(identity: Identity, hash: string): Envelope {
    return JSON.parse(
        wasmRequestBlobFetch(JSON.stringify(identity), hash),
    ) as Envelope;
}

export { WasmPairKeyCache as PairKeyCache, WasmRoomRules as RoomRules };
