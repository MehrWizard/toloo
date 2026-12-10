use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use toloo_lib::base64url;
use toloo_lib::blob;
use toloo_lib::crypto::{
    ed25519_generate, ed25519_pub_from_seed, x25519_generate, x25519_pub_from_seed,
};
use toloo_lib::discovery;
use toloo_lib::envelope::{depth, innermost, wrap_commit, wrap_private_ack};
use toloo_lib::events::{
    make_private_blob_with_pair_key, make_private_message_with_pair_key, make_room_blob,
    make_room_create, make_room_delete, make_room_edit, make_room_flag, make_room_join,
    make_room_leave, make_room_message, make_room_react, make_room_update, make_side_attestation,
    BlobManifest,
};
use toloo_lib::ids::eid;
use toloo_lib::keystore::{self, EncryptedKey};
use toloo_lib::pool::{Pool, PoolConfig, RoomClass};
use toloo_lib::private::{decrypt_private_v2_with_key, PairKeyCache, PrivateCiphertextV2};
use toloo_lib::transport::client::{
    blob_download_many, blob_upload_many, pool_exchange, BlobTransferControl, PoolExchangeConfig,
    Socks5Proxy, TlsVerify, WantRoom,
};
use toloo_lib::transport::server::{run_relay, EndpointConfig, RelayConfig, RelayMetrics};
use toloo_lib::types::{Envelope, Keypair, LocalNode, LocalRoom};

use crate::platform;
use crate::pool_lock::PoolLock;
use crate::relay_host::RelayHostConfig;

const SYNC_INTERVAL: Duration = Duration::from_secs(3);
const BACKGROUND_SYNC_INTERVAL: Duration = Duration::from_secs(60);
const RETENTION_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
const MAX_VISIBLE_MESSAGES: usize = 300;
const ROOM_WINDOW_LIMIT: usize = 8;
const ATTACHMENT_PIECE_SIZE: usize = 256 * 1024;

#[derive(Clone, Default)]
pub struct TransferSnapshot {
    pub active: bool,
    pub label: String,
    pub done: usize,
    pub total: usize,
}

static TRANSFER_STATE: Mutex<TransferSnapshot> = Mutex::new(TransferSnapshot {
    active: false,
    label: String::new(),
    done: 0,
    total: 0,
});
static TRANSFER_CANCEL: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);

pub fn transfer_snapshot() -> TransferSnapshot {
    TRANSFER_STATE
        .lock()
        .map(|state| state.clone())
        .unwrap_or_default()
}

pub fn cancel_transfer() {
    if let Ok(slot) = TRANSFER_CANCEL.lock() {
        if let Some(cancel) = slot.as_ref() {
            cancel.store(true, Ordering::Relaxed);
        }
    }
    if let Ok(mut state) = TRANSFER_STATE.lock() {
        if state.active {
            state.label = "Cancelling transfer…".to_owned();
        }
    }
}

fn begin_transfer(label: &str) -> Arc<AtomicBool> {
    let cancel = Arc::new(AtomicBool::new(false));
    if let Ok(mut slot) = TRANSFER_CANCEL.lock() {
        *slot = Some(Arc::clone(&cancel));
    }
    if let Ok(mut state) = TRANSFER_STATE.lock() {
        state.active = true;
        state.label = label.to_owned();
        state.done = 0;
        state.total = 0;
    }
    cancel
}

fn update_transfer(done: usize, total: usize) {
    if let Ok(mut state) = TRANSFER_STATE.lock() {
        state.done = done;
        state.total = total;
    }
}

fn end_transfer() {
    if let Ok(mut slot) = TRANSFER_CANCEL.lock() {
        *slot = None;
    }
    if let Ok(mut state) = TRANSFER_STATE.lock() {
        state.active = false;
        state.done = 0;
        state.total = 0;
    }
}

fn transfer_cancelled(error: &anyhow::Error) -> bool {
    error.to_string().contains("transfer cancelled")
}

#[cfg(target_os = "android")]
pub(crate) fn native_pool_config() -> PoolConfig {
    // Keep the Galaxy J5-class client bounded; tune with device RSS tests.
    PoolConfig {
        max_resident_blocks: 8_000,
        tail_blocks_to_keep: 500,
        ..PoolConfig::default()
    }
}

#[cfg(not(target_os = "android"))]
pub(crate) fn native_pool_config() -> PoolConfig {
    PoolConfig::default()
}

fn room_class_for(room: &RoomConfig) -> RoomClass {
    if room.room_identity.is_some() {
        return RoomClass::Personal;
    }
    let public_join = room.room_create.as_ref().is_some_and(|envelope| {
        let inner = innermost(envelope);
        inner
            .d
            .c
            .as_ref()
            .and_then(|content| content.get("rules"))
            .and_then(|rules| rules.as_array())
            .is_some_and(|rules| {
                rules.iter().any(|rule| {
                    rule.get("t").and_then(|value| value.as_str()) == Some("join")
                        && rule.get("allow").and_then(|value| value.as_str()) == Some("*")
                })
            })
    });
    if public_join {
        RoomClass::Public
    } else {
        RoomClass::Private
    }
}

#[derive(Debug)]
pub enum Command {
    CreateIdentity,
    RestoreIdentity {
        sig_seed: String,
        enc_priv: String,
    },
    LoadIdentityJson(String),
    ExportIdentity,
    ExportEncryptedIdentity(String),
    LoadEncryptedIdentity {
        blob: String,
        passphrase: String,
    },
    UnlockConfig(String),
    SetupConfig(String),
    SetVaultPassphrase(String),
    RemoveVaultPassphrase,
    RemoveIdentity,
    AddRelay(String),
    RemoveRelay(String),
    SetSocks5(String),
    CreateRoom(String),
    JoinRoom(String),
    SelectRoom(String),
    RenameRoom {
        room_id: String,
        name: String,
    },
    LeaveRoom(String),
    RemoveRoom(String),
    ImportDiscovery(String),
    ExportInvite(String),
    ExportMessages(String),
    DeleteMessage {
        room_id: String,
        target: String,
    },
    ReactMessage {
        room_id: String,
        target: String,
        emoji: String,
    },
    EditMessage {
        room_id: String,
        target: String,
        body: String,
    },
    FlagMessage {
        room_id: String,
        target: String,
        category: String,
    },
    AttestNode {
        target: String,
        level: String,
    },
    BlockNode {
        node_pub: String,
        kind: String,
        reason: String,
    },
    UnblockNode(String),
    SetRtl(bool),
    SetNotifications(bool),
    SetNotifySender(bool),
    SetNotifyPreview(bool),
    SetTheme(String),
    SetChatPattern(String),
    SetAnimations(bool),
    SetSearch(String),
    StartHost {
        port: u16,
        proto: String,
    },
    SetHostAutoStart {
        enabled: bool,
        port: String,
        proto: String,
    },
    StopHost,
    Sync,
    SyncRoom(String),
    SendMessage(String),
    SendAttachment {
        name: String,
        mime: String,
        path: PathBuf,
        temporary: bool,
    },
    DownloadAttachment {
        hash: String,
        name: String,
    },
    AddDmContact {
        sig_pub: String,
        enc_pub: String,
        name: String,
    },
    SelectDm(String),
    ClearActiveDm,
    SyncDms,
    SendDm(String),
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub revision: u64,
    pub active_key: String,
    pub has_identity: bool,
    pub identity_label: String,
    pub identity_initial: String,
    pub identity_sig_pub: String,
    pub identity_enc_pub: String,
    pub status: String,
    pub network_label: String,
    pub active_room: String,
    pub active_room_id: String,
    pub room_key: String,
    pub room_initial: String,
    pub room_has_key: bool,
    pub members_label: String,
    pub rtl: bool,
    pub notifications_enabled: bool,
    pub notify_sender: bool,
    pub notify_preview: bool,
    pub latency_ms: i32,
    pub theme: String,
    pub chat_pattern: String,
    pub animations: bool,
    pub warming: bool,
    pub export_text: String,
    pub export_kind: String,
    pub relays: Vec<RelayView>,
    pub blocked: Vec<BlockedView>,
    pub socks5: String,
    pub dm_rows: Vec<DmRowView>,
    pub active_dm: String,
    pub active_dm_name: String,
    pub active_dm_initial: String,
    pub active_dm_key: String,
    pub host_running: bool,
    pub host_auto_start: bool,
    pub host_address: String,
    pub host_connections: i32,
    pub host_port: String,
    pub locked: bool,
    pub lock_mode: String,
    pub lock_error: String,
    pub vault_auto: bool,
    pub rooms: Vec<RoomView>,
    pub messages: Vec<MessageView>,
}

#[derive(Debug, Clone)]
pub struct RelayView {
    pub url: String,
}

#[derive(Debug, Clone)]
pub struct BlockedView {
    pub node_pub: String,
    pub short: String,
    pub kind: String,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub struct DmRowView {
    pub peer_id: String,
    pub display_name: String,
    pub initial: String,
    pub preview: String,
    pub time_label: String,
    pub latest_ts: u64,
    pub unread: i32,
    pub selected: bool,
}

#[derive(Debug, Clone)]
pub struct RoomView {
    pub room_id: String,
    pub display_name: String,
    pub initial: String,
    pub selected: bool,
    pub has_key: bool,
    pub preview: String,
    pub time_label: String,
    pub latest_ts: u64,
    pub unread: i32,
    pub member_count: i32,
}

#[derive(Debug, Clone)]
pub struct MessageView {
    pub eid: String,
    pub author: String,
    pub author_id: String,
    pub author_initial: String,
    pub body: String,
    pub clock: String,
    pub mine: bool,
    pub committed: bool,
    pub status: String,
    pub day_label: String,
    pub new_day: bool,
    pub grouped: bool,
    pub edited: bool,
    pub reactions: Vec<ReactionView>,
    pub attachment_hash: String,
    pub attachment_name: String,
    pub attachment_mime: String,
    pub attachment_size: String,
}

#[derive(Debug)]
enum PublishKind {
    RoomCreated,
    Join,
    Rename,
    Leave,
    Message { eid: String },
    Reaction,
    Edit,
    Delete,
    Flag { category: String },
    Commit { count: usize },
    Other,
}

#[derive(Debug)]
enum NetScope {
    RoomSync { room_id: String, announce: bool },
    PrivateSync { announce: bool },
    PrivatePublish,
    Publish { room_id: String, kind: PublishKind },
}

struct NetJob {
    scope: NetScope,
    offers: Vec<Envelope>,
    want_rooms: Vec<WantRoom>,
    types: Vec<String>,
    relays: Vec<String>,
    node: LocalNode,
    socks5: Option<String>,
    timeout: Duration,
}

struct NetRelayResult {
    relay: String,
    latency_ms: u64,
    result: std::result::Result<Vec<Envelope>, String>,
}

struct NetResult {
    scope: NetScope,
    results: Vec<NetRelayResult>,
}

enum EngineEvent {
    Command(Command),
    Net(NetResult),
    Shutdown,
}

fn run_net_worker(jobs: Receiver<NetJob>, events: Sender<EngineEvent>) {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    while let Ok(job) = jobs.recv() {
        let proxy = job
            .socks5
            .as_deref()
            .and_then(|value| Socks5Proxy::parse(value).ok());
        let mut results = Vec::new();
        for relay in job.relays {
            let config = PoolExchangeConfig {
                offer: job.offers.clone(),
                want_rooms: job.want_rooms.clone(),
                types: job.types.clone(),
                proxy: proxy.clone(),
                timeout: Some(job.timeout),
            };
            let started = std::time::Instant::now();
            let result = runtime.block_on(pool_exchange(
                &relay,
                &job.node,
                config,
                TlsVerify::AcceptAny,
            ));
            results.push(NetRelayResult {
                relay,
                latency_ms: started.elapsed().as_millis().min(u128::from(u32::MAX)) as u64,
                result: result.map_err(|error| format!("{error:#}")),
            });
        }
        if events
            .send(EngineEvent::Net(NetResult {
                scope: job.scope,
                results,
            }))
            .is_err()
        {
            break;
        }
    }
}

enum ExchangeDispatch {
    Queued,
    Synced,
}

#[derive(Debug, Clone)]
pub struct ReactionView {
    pub emoji: String,
    pub count: i32,
    pub mine: bool,
}

#[derive(Clone)]
struct CachedRoomSummary {
    version: u64,
    preview: String,
    time_label: String,
    latest_ts: u64,
    unread: i32,
}

struct CachedRoomWindow {
    version: u64,
    messages: Vec<MessageView>,
    last_used: u64,
}

#[derive(Clone)]
struct DmMessageView {
    eid: String,
    peer: String,
    body: String,
    ts: u64,
    depth: u8,
    mine: bool,
    attachment_hash: String,
    attachment_name: String,
    attachment_mime: String,
    attachment_size: String,
}

#[derive(Clone)]
struct DmBlobMeta {
    hash: String,
    name: String,
    mime: String,
    plain_size: u64,
    manifest: BlobManifest,
    key: [u8; 32],
}

#[derive(Default)]
struct DmThread {
    messages: Vec<DmMessageView>,
    preview: String,
    time_label: String,
    latest_ts: u64,
    unread: i32,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            revision: 0,
            active_key: String::new(),
            has_identity: false,
            identity_label: "No identity".to_owned(),
            identity_initial: "?".to_owned(),
            identity_sig_pub: String::new(),
            identity_enc_pub: String::new(),
            status: String::new(),
            network_label: "No relays".to_owned(),
            active_room: String::new(),
            active_room_id: String::new(),
            room_key: String::new(),
            room_initial: "?".to_owned(),
            room_has_key: false,
            members_label: String::new(),
            rtl: false,
            notifications_enabled: false,
            notify_sender: true,
            notify_preview: true,
            latency_ms: -1,
            theme: default_theme(),
            chat_pattern: default_chat_pattern(),
            animations: true,
            warming: false,
            export_text: String::new(),
            export_kind: String::new(),
            relays: Vec::new(),
            blocked: Vec::new(),
            socks5: String::new(),
            dm_rows: Vec::new(),
            active_dm: String::new(),
            active_dm_name: String::new(),
            active_dm_initial: String::new(),
            active_dm_key: String::new(),
            host_running: false,
            host_auto_start: false,
            host_address: String::new(),
            host_connections: 0,
            host_port: "17701".to_owned(),
            locked: false,
            lock_mode: "none".to_owned(),
            lock_error: String::new(),
            vault_auto: true,
            rooms: Vec::new(),
            messages: Vec::new(),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct EncryptedConfigFile {
    version: u8,
    blob: String,
}

const AUTO_KEY_FILE: &str = "config.key";

fn auto_key_path(data_dir: &Path) -> PathBuf {
    data_dir.join(AUTO_KEY_FILE)
}

fn read_auto_key(data_dir: &Path) -> Option<String> {
    std::fs::read_to_string(auto_key_path(data_dir))
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn write_secret(path: &Path, data: &[u8]) -> Result<()> {
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, data)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(&temp, path)?;
    Ok(())
}

fn ensure_auto_key(data_dir: &Path) -> Result<String> {
    if let Some(key) = read_auto_key(data_dir) {
        return Ok(key);
    }
    let key = keystore::generate_device_key();
    write_secret(&auto_key_path(data_dir), key.as_bytes())?;
    Ok(key)
}

fn decrypt_config_vault(path: &Path, passphrase: &str) -> Result<Config> {
    let wrapper: EncryptedConfigFile = serde_json::from_slice(&std::fs::read(path)?)
        .with_context(|| format!("parsing {}", path.display()))?;
    if wrapper.version != 1 {
        bail!("Unsupported local vault version");
    }
    let plaintext = keystore::decrypt_key(&EncryptedKey { blob: wrapper.blob }, passphrase)
        .context("Wrong passphrase or corrupted local vault")?;
    serde_json::from_slice(&plaintext).context("Local vault is corrupted")
}

fn default_true() -> bool {
    true
}

fn default_theme() -> String {
    "ember".to_owned()
}

fn default_chat_pattern() -> String {
    "dots".to_owned()
}

#[derive(Debug, Serialize, Deserialize)]
struct Config {
    identity: Option<LocalNode>,
    relays: Vec<String>,
    #[serde(default)]
    socks5: Option<String>,
    rooms: Vec<RoomConfig>,
    active: Option<String>,
    #[serde(default)]
    rtl: bool,
    #[serde(default)]
    notifications: bool,
    #[serde(default = "default_true")]
    notify_sender: bool,
    #[serde(default = "default_true")]
    notify_preview: bool,
    #[serde(default = "default_theme")]
    theme: String,
    #[serde(default = "default_chat_pattern")]
    chat_pattern: String,
    #[serde(default = "default_true")]
    animations: bool,
    #[serde(default)]
    read_marks: HashMap<String, u64>,
    #[serde(default)]
    dm_contacts: Vec<DmContactConfig>,
    #[serde(default)]
    dm_read_marks: HashMap<String, u64>,
    #[serde(default)]
    host: Option<HostConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DmContactConfig {
    sig_pub: String,
    enc_pub: String,
    name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct HostConfig {
    port: u16,
    proto: String,
    #[serde(default)]
    auto_start: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RoomConfig {
    pub_key: String,
    name: String,
    room_identity: Option<LocalRoom>,
    room_create: Option<Envelope>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            identity: None,
            relays: Vec::new(),
            socks5: None,
            rooms: Vec::new(),
            active: None,
            rtl: false,
            notifications: false,
            notify_sender: true,
            notify_preview: true,
            theme: default_theme(),
            chat_pattern: default_chat_pattern(),
            animations: true,
            read_marks: HashMap::new(),
            dm_contacts: Vec::new(),
            dm_read_marks: HashMap::new(),
            host: None,
        }
    }
}

impl Config {
    fn has_secrets(&self) -> bool {
        self.identity.is_some() || self.rooms.iter().any(|room| room.room_identity.is_some())
    }
}

struct HostHandle {
    stop: tokio::sync::oneshot::Sender<()>,
    metrics: Arc<RelayMetrics>,
    port: u16,
    proto: String,
}

struct Engine {
    data_dir: PathBuf,
    config: Config,
    pool: Arc<Pool>,
    _pool_lock: Option<PoolLock>,
    runtime: tokio::runtime::Runtime,
    status: String,
    export_text: String,
    export_kind: String,
    search: String,
    last_outgoing_ts: u64,
    failed_messages: HashSet<String>,
    sync_cursors: HashMap<String, u64>,
    background_sync_index: usize,
    last_background_sync: Instant,
    last_prune: Instant,
    room_summaries: HashMap<String, CachedRoomSummary>,
    room_windows: HashMap<String, CachedRoomWindow>,
    cache_clock: u64,
    dm_cache: PairKeyCache,
    dm_bodies: HashMap<String, String>,
    dm_blob_refs: HashMap<String, String>,
    dm_blobs: HashMap<String, DmBlobMeta>,
    dm_threads: HashMap<String, DmThread>,
    active_dm: Option<String>,
    revision: u64,
    latency_ms: i32,
    host: Option<HostHandle>,
    updates: Option<Sender<Snapshot>>,
    net_tx: Option<Sender<NetJob>>,
    room_syncs_inflight: HashSet<String>,
    private_sync_inflight: bool,
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    relay_service_config: Option<String>,
    passphrase: Option<String>,
    vault_auto: bool,
    locked: bool,
    lock_mode: String,
    lock_error: String,
}

fn config_snapshot(
    config: &Config,
    status: &str,
    locked: bool,
    lock_mode: &str,
    lock_error: &str,
    vault_auto: bool,
) -> Snapshot {
    let node_pub = config
        .identity
        .as_ref()
        .map(|node| node.sig.pub_key.clone());
    let active = config
        .active
        .as_deref()
        .and_then(|active| config.rooms.iter().find(|room| room.pub_key == active));
    let rooms = config
        .rooms
        .iter()
        .map(|room| RoomView {
            room_id: room.pub_key.clone(),
            display_name: room.name.clone(),
            initial: initial(&room.name),
            selected: active
                .map(|active| active.pub_key == room.pub_key)
                .unwrap_or(false),
            has_key: room.room_identity.is_some(),
            preview: String::new(),
            time_label: String::new(),
            latest_ts: 0,
            unread: 0,
            member_count: 0,
        })
        .collect();
    let network_label = match config.relays.len() {
        0 => "No relays".to_owned(),
        1 => "1 relay".to_owned(),
        count => format!("{count} relays"),
    };
    Snapshot {
        revision: 0,
        active_key: config.active.clone().unwrap_or_default(),
        has_identity: config.identity.is_some(),
        identity_label: node_pub
            .as_deref()
            .map(short_key)
            .unwrap_or_else(|| "No identity".to_owned()),
        identity_initial: node_pub
            .as_deref()
            .map(initial)
            .unwrap_or_else(|| "?".to_owned()),
        identity_sig_pub: node_pub.clone().unwrap_or_default(),
        identity_enc_pub: config
            .identity
            .as_ref()
            .map(|node| node.enc.pub_key.clone())
            .unwrap_or_default(),
        status: status.to_owned(),
        network_label,
        active_room: active.map(|room| room.name.clone()).unwrap_or_default(),
        active_room_id: active.map(|room| room.pub_key.clone()).unwrap_or_default(),
        room_key: active
            .map(|room| short_key(&room.pub_key))
            .unwrap_or_default(),
        room_initial: active
            .map(|room| initial(&room.name))
            .unwrap_or_else(|| "?".to_owned()),
        room_has_key: active
            .map(|room| room.room_identity.is_some())
            .unwrap_or(false),
        members_label: String::new(),
        rtl: config.rtl,
        notifications_enabled: config.notifications,
        notify_sender: config.notify_sender,
        notify_preview: config.notify_preview,
        latency_ms: -1,
        theme: config.theme.clone(),
        chat_pattern: config.chat_pattern.clone(),
        animations: config.animations,
        warming: true,
        export_text: String::new(),
        export_kind: String::new(),
        relays: config
            .relays
            .iter()
            .map(|url| RelayView { url: url.clone() })
            .collect(),
        blocked: Vec::new(),
        socks5: config.socks5.clone().unwrap_or_default(),
        dm_rows: Vec::new(),
        active_dm: String::new(),
        active_dm_name: String::new(),
        active_dm_initial: String::new(),
        active_dm_key: String::new(),
        host_running: false,
        host_auto_start: config
            .host
            .as_ref()
            .map(|host| host.auto_start)
            .unwrap_or(false),
        host_address: config
            .host
            .as_ref()
            .map(|host| format!("{}://0.0.0.0:{}", host.proto, host.port))
            .unwrap_or_default(),
        host_connections: 0,
        host_port: config
            .host
            .as_ref()
            .map(|host| host.port.to_string())
            .unwrap_or_else(|| "17701".to_owned()),
        locked,
        lock_mode: lock_mode.to_owned(),
        lock_error: lock_error.to_owned(),
        vault_auto,
        rooms,
        messages: Vec::new(),
    }
}

impl Engine {
    fn load(data_dir: PathBuf, updates: Option<&Sender<Snapshot>>) -> Result<Self> {
        #[cfg(target_os = "android")]
        let load_started = std::time::Instant::now();
        std::fs::create_dir_all(&data_dir)
            .with_context(|| format!("creating {}", data_dir.display()))?;
        let config_path = data_dir.join("config.json");
        let vault_path = data_dir.join("config.vault.json");
        let (config, locked, lock_mode, vault_auto, passphrase) = if vault_path.exists() {
            if let Some(key) = read_auto_key(&data_dir) {
                match decrypt_config_vault(&vault_path, &key) {
                    Ok(config) => (config, false, "none".to_owned(), true, Some(key)),
                    Err(_) => (Config::default(), true, "unlock".to_owned(), false, None),
                }
            } else {
                (Config::default(), true, "unlock".to_owned(), false, None)
            }
        } else if config_path.exists() {
            let config: Config = serde_json::from_slice(&std::fs::read(&config_path)?)
                .with_context(|| format!("parsing {}", config_path.display()))?;
            (config, false, "none".to_owned(), true, None)
        } else {
            (Config::default(), false, "none".to_owned(), true, None)
        };
        #[cfg(target_os = "android")]
        eprintln!(
            "toloo: config loaded at {}ms",
            load_started.elapsed().as_millis()
        );
        if let Some(updates) = updates {
            let _ = updates.send(config_snapshot(
                &config,
                "Loading history…",
                locked,
                &lock_mode,
                "",
                vault_auto,
            ));
        }
        #[cfg(target_os = "android")]
        let pool_lock = {
            crate::platform::reclaim_relay_host();
            Some(
                PoolLock::acquire(&data_dir, Duration::from_secs(10))
                    .context("waiting for the background relay host to release storage")?,
            )
        };
        #[cfg(not(target_os = "android"))]
        let pool_lock = None;
        let pool_base = data_dir.join("pool");
        let pool = Arc::new(Pool::open(
            pool_base
                .to_str()
                .context("Toloo storage path is not valid UTF-8")?,
            native_pool_config(),
        )?);
        #[cfg(target_os = "android")]
        eprintln!(
            "toloo: pool opened at {}ms",
            load_started.elapsed().as_millis()
        );
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let mut engine = Self {
            data_dir,
            config,
            pool,
            _pool_lock: pool_lock,
            runtime,
            status: "Ready".to_owned(),
            export_text: String::new(),
            export_kind: String::new(),
            search: String::new(),
            last_outgoing_ts: 0,
            failed_messages: HashSet::new(),
            sync_cursors: HashMap::new(),
            background_sync_index: 0,
            last_background_sync: Instant::now(),
            last_prune: Instant::now(),
            room_summaries: HashMap::new(),
            room_windows: HashMap::new(),
            cache_clock: 0,
            dm_cache: PairKeyCache::new(64),
            dm_bodies: HashMap::new(),
            dm_blob_refs: HashMap::new(),
            dm_blobs: HashMap::new(),
            dm_threads: HashMap::new(),
            active_dm: None,
            revision: 0,
            latency_ms: -1,
            host: None,
            updates: None,
            net_tx: None,
            room_syncs_inflight: HashSet::new(),
            private_sync_inflight: false,
            relay_service_config: None,
            passphrase,
            vault_auto,
            locked,
            lock_mode,
            lock_error: String::new(),
        };
        if engine.config.active.is_none() {
            engine.config.active = engine.config.rooms.first().map(|room| room.pub_key.clone());
        }
        if !engine.locked {
            // Auto-unlocked vaults skip `unlock_config`, so populate DM
            // previews and unread counts during startup as well. Retention
            // stays on its scheduled timer so old fixture dates are not
            // pruned before the UI fixture is captured.
            engine.refresh_dms().ok();
        }
        if !engine.locked && engine.config.has_secrets() && config_path.exists() {
            engine.save_config()?;
        }
        engine.maybe_auto_start_host();
        Ok(engine)
    }

    fn save_config(&self) -> Result<()> {
        let config_path = self.data_dir.join("config.json");
        let vault_path = self.data_dir.join("config.vault.json");
        let temp = self.data_dir.join("config.tmp");
        if self.config.has_secrets() {
            let passphrase = if self.vault_auto {
                ensure_auto_key(&self.data_dir)?
            } else {
                self.passphrase
                    .clone()
                    .ok_or_else(|| anyhow!("Unlock the local vault first"))?
            };
            let encrypted =
                keystore::encrypt_key(&serde_json::to_vec(&self.config)?, &passphrase)?;
            let wrapper = EncryptedConfigFile {
                version: 1,
                blob: encrypted.blob,
            };
            write_secret(&vault_path, &serde_json::to_vec_pretty(&wrapper)?)?;
            if config_path.exists() {
                std::fs::remove_file(&config_path)?;
            }
            if !self.vault_auto {
                let key_path = auto_key_path(&self.data_dir);
                if key_path.exists() {
                    std::fs::remove_file(key_path)?;
                }
            }
        } else {
            std::fs::write(&temp, serde_json::to_vec_pretty(&self.config)?)?;
            std::fs::rename(&temp, &config_path)?;
            if vault_path.exists() {
                std::fs::remove_file(&vault_path)?;
            }
            let key_path = auto_key_path(&self.data_dir);
            if key_path.exists() {
                std::fs::remove_file(key_path)?;
            }
        }
        Ok(())
    }

    fn unlock_config(&mut self, passphrase: &str) -> Result<()> {
        let result = (|| -> Result<()> {
            let path = self.data_dir.join("config.vault.json");
            let wrapper: EncryptedConfigFile = serde_json::from_slice(&std::fs::read(&path)?)
                .with_context(|| format!("parsing {}", path.display()))?;
            if wrapper.version != 1 {
                bail!("Unsupported local vault version");
            }
            let plaintext = keystore::decrypt_key(&EncryptedKey { blob: wrapper.blob }, passphrase)
                .context("Wrong passphrase or corrupted local vault")?;
            let config: Config =
                serde_json::from_slice(&plaintext).context("Local vault is corrupted")?;
            self.config = config;
            self.clear_all_room_caches();
            self.clear_dm_state();
            self.passphrase = Some(passphrase.to_owned());
            self.vault_auto = false;
            self.locked = false;
            self.lock_mode = "none".to_owned();
            self.lock_error.clear();
            let key_path = auto_key_path(&self.data_dir);
            if key_path.exists() {
                let _ = std::fs::remove_file(key_path);
            }
            let plain = self.data_dir.join("config.json");
            if plain.exists() {
                let _ = std::fs::remove_file(plain);
            }
            if self.config.active.is_none() {
                self.config.active = self.config.rooms.first().map(|room| room.pub_key.clone());
            }
            self.configure_room_retention();
            self.refresh_dms().ok();
            self.status = "Unlocked".to_owned();
            self.maybe_auto_start_host();
            Ok(())
        })();
        if let Err(error) = &result {
            self.lock_error = format!("{error:#}");
            self.lock_mode = "unlock".to_owned();
        }
        result
    }

    fn set_vault_passphrase(&mut self, passphrase: &str) -> Result<()> {
        if passphrase.trim().is_empty() {
            bail!("Enter a passphrase");
        }
        if !self.config.has_secrets() {
            bail!("Create an identity first");
        }
        let old_passphrase = self.passphrase.clone();
        let old_auto = self.vault_auto;
        self.passphrase = Some(passphrase.to_owned());
        self.vault_auto = false;
        if let Err(error) = self.save_config() {
            self.passphrase = old_passphrase;
            self.vault_auto = old_auto;
            return Err(error);
        }
        self.lock_error.clear();
        self.status = "Local vault protected by passphrase".to_owned();
        Ok(())
    }

    fn remove_vault_passphrase(&mut self) -> Result<()> {
        if !self.config.has_secrets() {
            bail!("Create an identity first");
        }
        let old_passphrase = self.passphrase.clone();
        let old_auto = self.vault_auto;
        self.passphrase = None;
        self.vault_auto = true;
        if let Err(error) = self.save_config() {
            self.passphrase = old_passphrase;
            self.vault_auto = old_auto;
            return Err(error);
        }
        self.lock_error.clear();
        self.status = "Passphrase removed; using the device key".to_owned();
        Ok(())
    }

    fn setup_config(&mut self, passphrase: &str) -> Result<()> {
        if passphrase.is_empty() {
            self.lock_error = "Enter a passphrase".to_owned();
            bail!("Enter a passphrase");
        }
        self.passphrase = Some(passphrase.to_owned());
        self.vault_auto = false;
        let result = self.save_config();
        match result {
            Ok(()) => {
                self.locked = false;
                self.lock_mode = "none".to_owned();
                self.lock_error.clear();
                self.configure_room_retention();
                self.status = "Local vault protected".to_owned();
                self.maybe_auto_start_host();
                Ok(())
            }
            Err(error) => {
                self.passphrase = None;
                self.lock_error = format!("{error:#}");
                self.lock_mode = "setup".to_owned();
                Err(error)
            }
        }
    }

    fn node(&self) -> Result<&LocalNode> {
        self.config
            .identity
            .as_ref()
            .ok_or_else(|| anyhow!("Create an identity first"))
    }

    fn active_room(&self) -> Option<&RoomConfig> {
        let active = self.config.active.as_deref()?;
        self.config.rooms.iter().find(|room| room.pub_key == active)
    }

    fn room_summary(
        &mut self,
        room_id: &str,
        blocked: &HashSet<String>,
        node_pub: Option<&str>,
        mark: u64,
    ) -> CachedRoomSummary {
        let version = self.pool.room_version(room_id);
        if let Some(cached) = self.room_summaries.get(room_id) {
            if cached.version == version {
                return cached.clone();
            }
        }
        let summary = self.build_room_summary(room_id, blocked, node_pub, mark, version);
        self.room_summaries
            .insert(room_id.to_owned(), summary.clone());
        summary
    }

    fn build_room_summary(
        &self,
        room_id: &str,
        blocked: &HashSet<String>,
        node_pub: Option<&str>,
        mark: u64,
        version: u64,
    ) -> CachedRoomSummary {
        let mut preview = String::new();
        let mut time_label = String::new();
        let mut latest_ts = 0u64;
        let mut unread_ids = HashSet::new();
        if let Ok(entries) = self.pool.get_room_channel(room_id, 1) {
            for entry in entries {
                let inner = innermost(&entry.env);
                if inner.d.t != "room.message" {
                    continue;
                }
                let body = message_body(inner);
                let from_self = node_pub == Some(inner.d.n.as_str());
                if !from_self && !blocked.contains(&inner.d.n) && inner.d.ts > mark {
                    unread_ids.insert(message_key(&inner.d.n, inner.d.ts, &body));
                }
                if inner.d.ts > latest_ts {
                    latest_ts = inner.d.ts;
                    preview = preview_text(&body);
                    time_label = clock_short(inner.d.ts);
                }
            }
        }
        CachedRoomSummary {
            version,
            preview,
            time_label,
            latest_ts,
            unread: unread_ids.len() as i32,
        }
    }

    fn room_messages(
        &mut self,
        room_id: &str,
        blocked: &HashSet<String>,
        node_pub: Option<&str>,
    ) -> Vec<MessageView> {
        let version = self.pool.room_version(room_id);
        self.cache_clock = self.cache_clock.wrapping_add(1);
        let clock = self.cache_clock;
        if let Some(cached) = self.room_windows.get_mut(room_id) {
            if cached.version == version {
                cached.last_used = clock;
                return cached.messages.clone();
            }
        }

        let messages = self.build_room_messages(room_id, blocked, node_pub);
        if !self.room_windows.contains_key(room_id) && self.room_windows.len() >= ROOM_WINDOW_LIMIT
        {
            if let Some(oldest) = self
                .room_windows
                .iter()
                .min_by_key(|(_, window)| window.last_used)
                .map(|(id, _)| id.clone())
            {
                self.room_windows.remove(&oldest);
            }
        }
        self.room_windows.insert(
            room_id.to_owned(),
            CachedRoomWindow {
                version,
                messages: messages.clone(),
                last_used: clock,
            },
        );
        messages
    }

    fn build_room_messages(
        &self,
        room_id: &str,
        blocked: &HashSet<String>,
        node_pub: Option<&str>,
    ) -> Vec<MessageView> {
        let Ok(entries) = self.pool.get_room_channel(room_id, 1) else {
            return Vec::new();
        };
        let deleted: HashSet<String> = entries
            .iter()
            .filter_map(|entry| {
                let inner = innermost(&entry.env);
                if inner.d.t != "room.delete" {
                    return None;
                }
                inner
                    .d
                    .c
                    .as_ref()
                    .and_then(|content| content.get("target"))
                    .and_then(|value| value.as_str())
                    .map(str::to_owned)
            })
            .collect();
        let mut blobs: HashMap<String, (String, String, String, u64)> = HashMap::new();
        for entry in &entries {
            let inner = innermost(&entry.env);
            if inner.d.t == "room.blob" {
                if let Some((hash, name, mime, size)) = room_blob_meta(&inner) {
                    blobs.insert(eid(&entry.env), (hash, name, mime, size));
                }
            }
        }
        let mut edits: HashMap<String, HashMap<String, (u8, u64, String, String)>> = HashMap::new();
        let mut reaction_data: HashMap<String, HashMap<String, (HashSet<String>, u64)>> =
            HashMap::new();
        for entry in &entries {
            let inner = innermost(&entry.env);
            if blocked.contains(&inner.d.n) {
                continue;
            }
            let Some(content) = inner.d.c.as_ref() else {
                continue;
            };
            match inner.d.t.as_str() {
                "room.edit" => {
                    let Some(target) = content.get("target").and_then(|value| value.as_str())
                    else {
                        continue;
                    };
                    let Some(body) = content.get("body").and_then(|value| value.as_str()) else {
                        continue;
                    };
                    let candidate = (
                        depth(&entry.env),
                        inner.d.ts,
                        eid(&entry.env),
                        body.to_owned(),
                    );
                    let by_signer = edits.entry(target.to_owned()).or_default();
                    let replace = by_signer
                        .get(&inner.d.n)
                        .map(|current| {
                            (candidate.0, candidate.1, &candidate.2)
                                > (current.0, current.1, &current.2)
                        })
                        .unwrap_or(true);
                    if replace {
                        by_signer.insert(inner.d.n.clone(), candidate);
                    }
                }
                "room.react" => {
                    let Some(target) = content.get("target").and_then(|value| value.as_str())
                    else {
                        continue;
                    };
                    let Some(emoji) = content.get("emoji").and_then(|value| value.as_str()) else {
                        continue;
                    };
                    let by_emoji = reaction_data.entry(target.to_owned()).or_default();
                    let reaction = by_emoji
                        .entry(emoji.to_owned())
                        .or_insert_with(|| (HashSet::new(), inner.d.ts));
                    reaction.0.insert(inner.d.n.clone());
                }
                _ => {}
            }
        }
        let mut best: HashMap<String, (u8, MessageView, u64)> = HashMap::new();
        for entry in entries {
            let inner = innermost(&entry.env);
            if inner.d.t != "room.message" || blocked.contains(&inner.d.n) {
                continue;
            }
            let event_id = eid(&entry.env);
            if deleted.contains(&event_id) {
                continue;
            }
            let applied_edit = edits
                .get(&event_id)
                .and_then(|by_signer| by_signer.get(&inner.d.n));
            let body = applied_edit
                .map(|(_, _, _, body)| body.clone())
                .unwrap_or_else(|| message_body(&inner));
            let layer = depth(&entry.env);
            let key = message_key(&inner.d.n, inner.d.ts, &body);
            let attachment = inner
                .d
                .c
                .as_ref()
                .and_then(|content| content.get("blobs"))
                .and_then(|value| value.as_array())
                .and_then(|ids| ids.first())
                .and_then(|id| id.as_str())
                .and_then(|id| blobs.get(id));
            let failed = self.failed_messages.contains(&event_id);
            let view = MessageView {
                eid: event_id,
                author: short_key(&inner.d.n),
                author_id: inner.d.n.clone(),
                author_initial: initial(&inner.d.n),
                body,
                clock: clock(inner.d.ts),
                mine: node_pub == Some(inner.d.n.as_str()),
                committed: layer >= 2,
                status: if failed {
                    "failed".to_owned()
                } else if layer >= 2 {
                    "sent".to_owned()
                } else {
                    "sending".to_owned()
                },
                day_label: day_label(inner.d.ts),
                new_day: false,
                grouped: false,
                edited: applied_edit.is_some(),
                reactions: Vec::new(),
                attachment_hash: attachment.map(|value| value.0.clone()).unwrap_or_default(),
                attachment_name: attachment.map(|value| value.1.clone()).unwrap_or_default(),
                attachment_mime: attachment.map(|value| value.2.clone()).unwrap_or_default(),
                attachment_size: attachment
                    .map(|value| attachment_size_label(value.3))
                    .unwrap_or_default(),
            };
            let replace = best
                .get(&key)
                .map(|(existing_depth, _, existing_ts)| {
                    (layer, inner.d.ts) > (*existing_depth, *existing_ts)
                })
                .unwrap_or(true);
            if replace {
                best.insert(key, (layer, view, inner.d.ts));
            }
        }
        let mut ordered: Vec<(u64, MessageView)> =
            best.into_values().map(|(_, view, ts)| (ts, view)).collect();
        ordered.sort_by_key(|(ts, _)| *ts);
        for (_, view) in &mut ordered {
            let Some(by_emoji) = reaction_data.get(&view.eid) else {
                continue;
            };
            let mut reactions: Vec<(String, i32, bool, u64)> = by_emoji
                .iter()
                .map(|(emoji, (authors, first_ts))| {
                    (
                        emoji.clone(),
                        authors.len() as i32,
                        node_pub.is_some_and(|node| authors.contains(node)),
                        *first_ts,
                    )
                })
                .collect();
            reactions.sort_by(|a, b| b.1.cmp(&a.1).then(a.3.cmp(&b.3)).then(a.0.cmp(&b.0)));
            view.reactions = reactions
                .into_iter()
                .map(|(emoji, count, mine, _)| ReactionView { emoji, count, mine })
                .collect();
        }
        let skip = ordered.len().saturating_sub(MAX_VISIBLE_MESSAGES);
        let mut previous_day = String::new();
        let mut previous_author = String::new();
        ordered
            .into_iter()
            .skip(skip)
            .map(|(_, mut view)| {
                view.new_day = view.day_label != previous_day;
                view.grouped = !view.new_day && previous_author == view.author_id;
                previous_day = view.day_label.clone();
                previous_author = view.author_id.clone();
                view
            })
            .collect()
    }

    fn clear_room_cache(&mut self, room_id: &str) {
        self.room_summaries.remove(room_id);
        self.room_windows.remove(room_id);
    }

    fn clear_all_room_caches(&mut self) {
        self.room_summaries.clear();
        self.room_windows.clear();
    }

    fn assign_room_class(&mut self, room: &RoomConfig) {
        if self.pool.has_room_class(&room.pub_key) {
            return;
        }
        if let Err(error) = self
            .pool
            .set_room_class(&room.pub_key, room_class_for(room))
        {
            eprintln!("[toloo] failed to assign room class: {error:#}");
        }
    }

    fn assign_all_room_classes(&mut self) {
        for room in self.config.rooms.clone() {
            self.assign_room_class(&room);
        }
    }

    fn configure_room_retention(&mut self) {
        self.assign_all_room_classes();
        if let Err(error) = self.pool.prune_all_rooms_retention() {
            eprintln!("[toloo] retention cleanup failed: {error:#}");
        }
        self.last_prune = Instant::now();
    }

    fn handle(&mut self, command: Command) -> Result<()> {
        let result = self.handle_inner(command);
        if result.is_ok() {
            self.refresh_relay_service_config();
        }
        result
    }

    fn handle_inner(&mut self, command: Command) -> Result<()> {
        if self.locked {
            return match command {
                Command::UnlockConfig(passphrase) => self.unlock_config(&passphrase),
                Command::SetupConfig(passphrase) => self.setup_config(&passphrase),
                _ => {
                    self.lock_error = "Unlock the local vault first".to_owned();
                    bail!("Unlock the local vault first")
                }
            };
        }
        match command {
            Command::UnlockConfig(_) => bail!("The local vault is already unlocked"),
            Command::SetupConfig(_) => bail!("The local vault is already protected"),
            Command::SetVaultPassphrase(passphrase) => self.set_vault_passphrase(&passphrase),
            Command::RemoveVaultPassphrase => self.remove_vault_passphrase(),
            Command::CreateIdentity => self.create_identity(),
            Command::RestoreIdentity { sig_seed, enc_priv } => {
                self.restore_identity(&sig_seed, &enc_priv)
            }
            Command::LoadIdentityJson(json) => self.load_identity_json(&json),
            Command::ExportIdentity => self.export_identity(),
            Command::ExportEncryptedIdentity(passphrase) => {
                self.export_encrypted_identity(&passphrase)
            }
            Command::LoadEncryptedIdentity { blob, passphrase } => {
                self.load_encrypted_identity(&blob, &passphrase)
            }
            Command::RemoveIdentity => self.remove_identity(),
            Command::AddRelay(url) => self.add_relay(&url),
            Command::RemoveRelay(url) => self.remove_relay(&url),
            Command::SetSocks5(value) => self.set_socks5(&value),
            Command::CreateRoom(name) => self.create_room(&name),
            Command::JoinRoom(input) => self.join_room(&input),
            Command::SelectRoom(room_id) => self.select_room(&room_id),
            Command::RenameRoom { room_id, name } => self.rename_room(&room_id, &name),
            Command::LeaveRoom(room_id) => self.leave_room(&room_id),
            Command::RemoveRoom(room_id) => self.remove_room(&room_id),
            Command::ImportDiscovery(input) => self.import_discovery(&input),
            Command::ExportInvite(room_id) => self.export_invite(&room_id),
            Command::ExportMessages(room_id) => self.export_messages(&room_id),
            Command::DeleteMessage { room_id, target } => self.delete_message(&room_id, &target),
            Command::ReactMessage {
                room_id,
                target,
                emoji,
            } => self.react_message(&room_id, &target, &emoji),
            Command::EditMessage {
                room_id,
                target,
                body,
            } => self.edit_message(&room_id, &target, &body),
            Command::FlagMessage {
                room_id,
                target,
                category,
            } => self.flag_message(&room_id, &target, &category),
            Command::AttestNode { target, level } => self.attest_node(&target, &level),
            Command::BlockNode {
                node_pub,
                kind,
                reason,
            } => self.block_node(&node_pub, &kind, &reason),
            Command::UnblockNode(node_pub) => self.unblock_node(&node_pub),
            Command::SetRtl(enabled) => self.set_rtl(enabled),
            Command::SetNotifications(enabled) => self.set_notifications(enabled),
            Command::SetNotifySender(enabled) => self.set_notify_sender(enabled),
            Command::SetNotifyPreview(enabled) => self.set_notify_preview(enabled),
            Command::SetTheme(theme) => self.set_theme(&theme),
            Command::SetChatPattern(pattern) => self.set_chat_pattern(&pattern),
            Command::SetAnimations(enabled) => self.set_animations(enabled),
            Command::SetSearch(query) => {
                self.search = query.trim().to_lowercase();
                Ok(())
            }
            Command::StartHost { port, proto } => self.start_host(port, &proto),
            Command::SetHostAutoStart {
                enabled,
                port,
                proto,
            } => self.set_host_auto_start(enabled, &port, &proto),
            Command::StopHost => self.stop_host(),
            Command::Sync => self.sync_active(),
            Command::SyncRoom(room_id) => self.sync_room(&room_id),
            Command::SendMessage(body) => self.send_message(&body),
            Command::SendAttachment {
                name,
                mime,
                path,
                temporary,
            } => self.send_attachment(&name, &mime, &path, temporary),
            Command::DownloadAttachment { hash, name } => self.download_attachment(&hash, &name),
            Command::AddDmContact {
                sig_pub,
                enc_pub,
                name,
            } => self.add_dm_contact(&sig_pub, &enc_pub, &name),
            Command::SelectDm(peer) => self.select_dm(&peer),
            Command::ClearActiveDm => {
                self.active_dm = None;
                Ok(())
            }
            Command::SyncDms => self.sync_dms(),
            Command::SendDm(body) => self.send_dm(&body),
        }
    }

    fn create_identity(&mut self) -> Result<()> {
        if self.config.identity.is_some() {
            bail!("An identity is already loaded");
        }
        let (sig_pub, sig_seed) = ed25519_generate();
        let (enc_pub, enc_priv) = x25519_generate();
        self.install_identity(LocalNode {
            sig: Keypair {
                pub_key: base64url::encode(&sig_pub),
                priv_key: base64url::encode(&sig_seed),
            },
            enc: Keypair {
                pub_key: base64url::encode(&enc_pub),
                priv_key: base64url::encode(&enc_priv),
            },
        })?;
        self.status = "Identity created".to_owned();
        Ok(())
    }

    fn restore_identity(&mut self, sig_seed: &str, enc_priv: &str) -> Result<()> {
        let sig_seed_bytes = base64url::decode(sig_seed.trim())?;
        let sig_pub = ed25519_pub_from_seed(&sig_seed_bytes)?;
        let enc_seed: [u8; 32] = base64url::decode(enc_priv.trim())?
            .as_slice()
            .try_into()
            .map_err(|_| anyhow!("Encryption key must be 32 bytes"))?;
        let enc_pub = x25519_pub_from_seed(&enc_seed);
        self.install_identity(LocalNode {
            sig: Keypair {
                pub_key: base64url::encode(&sig_pub),
                priv_key: sig_seed.trim().to_owned(),
            },
            enc: Keypair {
                pub_key: base64url::encode(&enc_pub),
                priv_key: enc_priv.trim().to_owned(),
            },
        })?;
        self.status = "Identity restored".to_owned();
        Ok(())
    }

    fn install_identity(&mut self, node: LocalNode) -> Result<()> {
        if self.host.is_some() {
            self.stop_host()?;
        }
        let sig_seed = base64url::decode(node.sig.priv_key.trim())?;
        let sig_pub = base64url::encode(&ed25519_pub_from_seed(&sig_seed)?);
        if sig_pub != node.sig.pub_key {
            bail!("Signing public key does not match the private seed");
        }
        let enc_seed: [u8; 32] = base64url::decode(node.enc.priv_key.trim())?
            .as_slice()
            .try_into()
            .map_err(|_| anyhow!("Encryption key must be 32 bytes"))?;
        if base64url::encode(&x25519_pub_from_seed(&enc_seed)) != node.enc.pub_key {
            bail!("Encryption public key does not match the private key");
        }
        self.config.identity = Some(node);
        self.clear_all_room_caches();
        self.clear_dm_state();
        self.save_config()?;
        Ok(())
    }

    fn load_identity_json(&mut self, json: &str) -> Result<()> {
        let node: LocalNode = serde_json::from_str(json.trim())
            .context("Identity file is not a valid Toloo identity")?;
        self.install_identity(node)?;
        self.status = "Identity imported".to_owned();
        Ok(())
    }

    fn export_identity(&mut self) -> Result<()> {
        let node = self.node()?.clone();
        self.export_text = serde_json::to_string_pretty(&node)?;
        self.export_kind = "identity".to_owned();
        self.status = "Identity exported — keep this file secret".to_owned();
        Ok(())
    }

    fn export_encrypted_identity(&mut self, passphrase: &str) -> Result<()> {
        if passphrase.trim().is_empty() {
            bail!("Enter a passphrase");
        }
        let node = self.node()?.clone();
        let plaintext = serde_json::to_vec(&node)?;
        let encrypted = keystore::encrypt_key(&plaintext, passphrase)?;
        self.export_text = encrypted.blob;
        self.export_kind = "encrypted-identity".to_owned();
        self.status = "Encrypted identity exported".to_owned();
        Ok(())
    }

    fn load_encrypted_identity(&mut self, blob: &str, passphrase: &str) -> Result<()> {
        let encrypted = EncryptedKey {
            blob: blob.trim().to_owned(),
        };
        let plaintext = keystore::decrypt_key(&encrypted, passphrase)
            .context("Wrong passphrase or corrupted identity file")?;
        let node: LocalNode =
            serde_json::from_slice(&plaintext).context("Decrypted data is not a Toloo identity")?;
        self.install_identity(node)?;
        self.status = "Identity unlocked".to_owned();
        Ok(())
    }

    fn remove_identity(&mut self) -> Result<()> {
        if self.host.is_some() {
            self.stop_host()?;
        }
        self.config.identity = None;
        self.sync_cursors.clear();
        self.background_sync_index = 0;
        self.clear_all_room_caches();
        self.clear_dm_state();
        if !self.config.has_secrets() {
            self.passphrase = None;
            self.vault_auto = true;
        }
        self.save_config()?;
        self.status = "Identity removed".to_owned();
        Ok(())
    }

    fn add_relay(&mut self, url: &str) -> Result<()> {
        let url = url.trim();
        if !["ws://", "wss://", "http://", "https://"]
            .iter()
            .any(|prefix| url.starts_with(prefix))
        {
            bail!("Relay URL must start with ws://, wss://, http://, or https://");
        }
        if !self.config.relays.iter().any(|relay| relay == url) {
            self.config.relays.push(url.to_owned());
            self.sync_cursors.clear();
            self.save_config()?;
        }
        self.status = "Relay added".to_owned();
        Ok(())
    }

    fn remove_relay(&mut self, url: &str) -> Result<()> {
        let before = self.config.relays.len();
        self.config.relays.retain(|relay| relay != url);
        if self.config.relays.len() == before {
            bail!("Unknown relay");
        }
        self.sync_cursors.clear();
        self.save_config()?;
        self.status = "Relay removed".to_owned();
        Ok(())
    }

    fn set_socks5(&mut self, value: &str) -> Result<()> {
        let value = value.trim();
        if value.is_empty() {
            self.config.socks5 = None;
            self.save_config()?;
            self.status = "SOCKS5 proxy cleared".to_owned();
            return Ok(());
        }
        let proxy = Socks5Proxy::parse(value)?;
        self.config.socks5 = Some(proxy.to_string());
        self.save_config()?;
        self.status = format!("SOCKS5 proxy set to {proxy}");
        Ok(())
    }

    fn proxy(&self) -> Option<Socks5Proxy> {
        self.config
            .socks5
            .as_deref()
            .and_then(|value| Socks5Proxy::parse(value).ok())
    }

    fn enqueue_net_job(
        &self,
        scope: NetScope,
        offers: Vec<Envelope>,
        want_rooms: Vec<WantRoom>,
        types: Vec<String>,
    ) -> Result<()> {
        let sender = self
            .net_tx
            .as_ref()
            .ok_or_else(|| anyhow!("network worker is unavailable"))?;
        let node = self.node()?.clone();
        sender
            .send(NetJob {
                scope,
                offers,
                want_rooms,
                types,
                relays: self.config.relays.clone(),
                node,
                socks5: self.config.socks5.clone(),
                timeout: Duration::from_secs(20),
            })
            .map_err(|_| anyhow!("network worker stopped"))
    }

    fn create_room(&mut self, name: &str) -> Result<()> {
        let node = self.node()?.clone();
        let (room_pub, room_seed) = ed25519_generate();
        let room = LocalRoom {
            sig: Keypair {
                pub_key: base64url::encode(&room_pub),
                priv_key: base64url::encode(&room_seed),
            },
        };
        let rules = json!([
            {"t": "join", "allow": "*"},
            {"t": "post", "allow": "*"}
        ]);
        let (_, committed) = make_room_create(
            &node,
            &room,
            Some(if name.trim().is_empty() {
                "Untitled room"
            } else {
                name.trim()
            }),
            Some(rules),
        )?;
        self.pool.put(&committed)?;
        let room_config = RoomConfig {
            pub_key: room.sig.pub_key.clone(),
            name: if name.trim().is_empty() {
                "Untitled room".to_owned()
            } else {
                name.trim().to_owned()
            },
            room_identity: Some(room.clone()),
            room_create: Some(committed.clone()),
        };
        let class = room_class_for(&room_config);
        self.config.rooms.push(room_config);
        self.config.active = Some(room.sig.pub_key.clone());
        self.pool.set_room_class(&room.sig.pub_key, class)?;
        self.save_config()?;

        match self.exchange(vec![committed], &room.sig.pub_key, PublishKind::RoomCreated) {
            Ok(ExchangeDispatch::Queued) => self.status = "Room created; publishing…".to_owned(),
            Ok(ExchangeDispatch::Synced) => self.status = "Room created and published".to_owned(),
            Err(error) => self.status = format!("Room saved locally; publish failed: {error:#}"),
        }
        Ok(())
    }

    fn join_room(&mut self, input: &str) -> Result<()> {
        let node = self.node()?.clone();
        let text = input.trim();
        if text.is_empty() {
            bail!("Paste an invite or room public key");
        }
        let mut room_pub = None;
        let mut name = None;
        let mut room_create = None;
        if text.starts_with("toloo:") || text.contains('\n') {
            let envelopes = discovery::decode(text)?;
            for envelope in envelopes {
                let inner = innermost(&envelope);
                if inner.d.t == "room.create" {
                    room_pub = inner.d.r.clone();
                    name = inner
                        .d
                        .c
                        .as_ref()
                        .and_then(|content| content.get("name"))
                        .and_then(|value| value.as_str())
                        .map(str::to_owned);
                    room_create = Some(envelope);
                    break;
                }
            }
            let Some(room_pub) = room_pub else {
                bail!("Invite does not contain a room.create");
            };
            let room_pub = room_pub;
            self.add_room_if_missing(&room_pub, name, room_create);
        } else {
            let valid_key = text.len() == 43
                && base64url::decode(text)
                    .map(|bytes| bytes.len() == 32)
                    .unwrap_or(false);
            if !valid_key {
                bail!("Room public key must be 43 base64url characters");
            }
            self.add_room_if_missing(text, None, None);
        }
        let active = self
            .config
            .active
            .clone()
            .ok_or_else(|| anyhow!("Room was not selected"))?;
        let join = make_room_join(&node, &active, None)?;
        self.pool.put(&join)?;
        self.save_config()?;
        let room = self
            .active_room()
            .cloned()
            .ok_or_else(|| anyhow!("Room was not selected"))?;
        let offers = room
            .room_create
            .clone()
            .map(|create| vec![create, join.clone()])
            .unwrap_or_else(|| vec![join]);
        self.assign_all_room_classes();
        match self.exchange(offers, &active, PublishKind::Join) {
            Ok(ExchangeDispatch::Queued) => self.status = "Join request queued".to_owned(),
            Ok(ExchangeDispatch::Synced) => self.status = "Join request sent".to_owned(),
            Err(error) => self.status = format!("Join saved locally: {error:#}"),
        }
        Ok(())
    }

    fn add_room_if_missing(
        &mut self,
        room_pub: &str,
        name: Option<String>,
        room_create: Option<Envelope>,
    ) {
        if let Some(existing) = self
            .config
            .rooms
            .iter_mut()
            .find(|room| room.pub_key == room_pub)
        {
            if existing.room_create.is_none() {
                existing.room_create = room_create;
            }
            if let Some(name) = name {
                existing.name = name;
            }
            self.config.active = Some(room_pub.to_owned());
            return;
        }
        self.config.rooms.push(RoomConfig {
            pub_key: room_pub.to_owned(),
            name: name.unwrap_or_else(|| short_key(room_pub)),
            room_identity: None,
            room_create,
        });
        self.config.active = Some(room_pub.to_owned());
    }

    fn select_room(&mut self, room_id: &str) -> Result<()> {
        if !self.config.rooms.iter().any(|room| room.pub_key == room_id) {
            bail!("Unknown room");
        }
        self.active_dm = None;
        self.config.active = Some(room_id.to_owned());
        self.config.read_marks.insert(room_id.to_owned(), now_ms());
        self.room_summaries.remove(room_id);
        self.save_config()?;
        Ok(())
    }

    fn rename_room(&mut self, room_id: &str, name: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() {
            bail!("Room name cannot be empty");
        }
        let node = self.node()?.clone();
        let room = self
            .config
            .rooms
            .iter()
            .find(|room| room.pub_key == room_id)
            .cloned()
            .ok_or_else(|| anyhow!("Unknown room"))?;
        let room_identity = room
            .room_identity
            .clone()
            .ok_or_else(|| anyhow!("Only the room owner can rename this room"))?;
        let update = make_room_update(&node, &room_identity, Some(name), None)?;
        let committed = wrap_commit(update, &room_identity, now_ms())?;
        self.pool.put(&committed)?;
        if let Some(room) = self
            .config
            .rooms
            .iter_mut()
            .find(|room| room.pub_key == room_id)
        {
            room.name = name.to_owned();
        }
        self.save_config()?;
        if self.config.relays.is_empty() {
            self.status = "Room renamed locally".to_owned();
        } else {
            match self.exchange(vec![committed], room_id, PublishKind::Rename) {
                Ok(ExchangeDispatch::Queued) => self.status = "Room rename queued".to_owned(),
                Ok(ExchangeDispatch::Synced) => self.status = "Room renamed".to_owned(),
                Err(error) => self.status = format!("Room renamed locally: {error:#}"),
            }
        }
        Ok(())
    }

    fn leave_room(&mut self, room_id: &str) -> Result<()> {
        let node = self.node()?.clone();
        let room = self
            .config
            .rooms
            .iter()
            .find(|room| room.pub_key == room_id)
            .cloned()
            .ok_or_else(|| anyhow!("Unknown room"))?;
        let leave = make_room_leave(&node, &room.pub_key)?;
        let outgoing = if let Some(room_identity) = &room.room_identity {
            wrap_commit(leave, room_identity, now_ms())?
        } else {
            leave
        };
        self.pool.put(&outgoing)?;
        self.config.rooms.retain(|room| room.pub_key != room_id);
        self.config.read_marks.remove(room_id);
        self.clear_room_cache(room_id);
        if self.config.active.as_deref() == Some(room_id) {
            self.config.active = self.config.rooms.first().map(|room| room.pub_key.clone());
        }
        self.save_config()?;
        if self.config.relays.is_empty() {
            self.sync_cursors.remove(room_id);
            self.status = "Left room".to_owned();
            return Ok(());
        }
        let offers = room
            .room_create
            .clone()
            .map(|create| vec![create, outgoing.clone()])
            .unwrap_or_else(|| vec![outgoing]);
        match self.exchange(offers, room_id, PublishKind::Leave) {
            Ok(ExchangeDispatch::Queued) => self.status = "Leave request queued".to_owned(),
            Ok(ExchangeDispatch::Synced) => self.status = "Left room".to_owned(),
            Err(error) => self.status = format!("Left room locally: {error:#}"),
        }
        self.sync_cursors.remove(room_id);
        Ok(())
    }

    fn remove_room(&mut self, room_id: &str) -> Result<()> {
        let before = self.config.rooms.len();
        self.config.rooms.retain(|room| room.pub_key != room_id);
        if self.config.rooms.len() == before {
            bail!("Unknown room");
        }
        self.config.read_marks.remove(room_id);
        self.sync_cursors.remove(room_id);
        self.clear_room_cache(room_id);
        if self.config.active.as_deref() == Some(room_id) {
            self.config.active = self.config.rooms.first().map(|room| room.pub_key.clone());
        }
        self.save_config()?;
        self.status = "Room removed from this device".to_owned();
        Ok(())
    }

    fn import_discovery(&mut self, input: &str) -> Result<()> {
        let envelopes = discovery::decode(input)?;
        let mut imported = 0usize;
        let mut rooms_added = 0usize;
        let mut relays_added = 0usize;
        for envelope in &envelopes {
            if self.pool.put(envelope).is_ok() {
                imported += 1;
            }
            let inner = innermost(envelope);
            match inner.d.t.as_str() {
                "room.create" => {
                    let room_pub = if envelope.d.t == "commit" {
                        envelope.d.n.clone()
                    } else {
                        inner.d.r.clone().unwrap_or_default()
                    };
                    if room_pub.is_empty() {
                        continue;
                    }
                    let name = inner
                        .d
                        .c
                        .as_ref()
                        .and_then(|content| content.get("name"))
                        .and_then(|value| value.as_str())
                        .map(str::to_owned);
                    let before = self.config.rooms.len();
                    self.add_room_if_missing(&room_pub, name, Some(envelope.clone()));
                    if self.config.rooms.len() > before {
                        rooms_added += 1;
                    }
                }
                "room.update" => {
                    let Some(room_pub) = inner.d.r.as_deref() else {
                        continue;
                    };
                    let Some(name) = inner
                        .d
                        .c
                        .as_ref()
                        .and_then(|content| content.get("name"))
                        .and_then(|value| value.as_str())
                    else {
                        continue;
                    };
                    if let Some(room) = self
                        .config
                        .rooms
                        .iter_mut()
                        .find(|room| room.pub_key == room_pub)
                    {
                        room.name = name.to_owned();
                    }
                }
                "node.meta" => {
                    let endpoints = inner
                        .d
                        .c
                        .as_ref()
                        .and_then(|content| content.get("endpoints"))
                        .and_then(|value| value.as_array())
                        .cloned()
                        .unwrap_or_default();
                    for endpoint in endpoints {
                        let Some(proto) = endpoint.get("proto").and_then(|value| value.as_str())
                        else {
                            continue;
                        };
                        if !matches!(proto, "ws" | "wss" | "http" | "https") {
                            continue;
                        }
                        let Some(host) = endpoint.get("host").and_then(|value| value.as_str())
                        else {
                            continue;
                        };
                        let port = endpoint
                            .get("port")
                            .and_then(|value| value.as_u64())
                            .unwrap_or(match proto {
                                "wss" | "https" => 443,
                                _ => 80,
                            });
                        let path = endpoint
                            .get("path")
                            .and_then(|value| value.as_str())
                            .filter(|path| *path != "/")
                            .unwrap_or("");
                        let url = format!("{proto}://{host}:{port}{path}");
                        if !self.config.relays.iter().any(|relay| relay == &url) {
                            self.config.relays.push(url);
                            relays_added += 1;
                        }
                    }
                }
                _ => {}
            }
        }
        if relays_added > 0 {
            self.sync_cursors.clear();
        }
        self.save_config()?;
        self.assign_all_room_classes();
        self.status = format!(
            "Imported {imported} envelope(s), {rooms_added} room(s), {relays_added} relay(s)"
        );
        Ok(())
    }

    fn export_invite(&mut self, room_id: &str) -> Result<()> {
        let room = self
            .config
            .rooms
            .iter()
            .find(|room| room.pub_key == room_id)
            .ok_or_else(|| anyhow!("Unknown room"))?;
        let create = room
            .room_create
            .as_ref()
            .ok_or_else(|| anyhow!("No invite data is available for this room yet; sync first"))?;
        self.export_text = discovery::encode_uri(std::slice::from_ref(create))?;
        self.export_kind = "invite".to_owned();
        self.status = "Room invite exported".to_owned();
        Ok(())
    }

    fn export_messages(&mut self, room_id: &str) -> Result<()> {
        let envelopes = self.pool.export_room(room_id)?;
        if envelopes.is_empty() {
            bail!("No messages to export yet");
        }
        self.export_text = discovery::encode_file(&envelopes)?;
        self.export_kind = "messages".to_owned();
        self.status = format!("Exported {} envelope(s)", envelopes.len());
        Ok(())
    }

    fn delete_message(&mut self, room_id: &str, target: &str) -> Result<()> {
        if target.trim().is_empty() {
            bail!("No message selected");
        }
        let node = self.node()?.clone();
        let room = self
            .config
            .rooms
            .iter()
            .find(|room| room.pub_key == room_id)
            .cloned()
            .ok_or_else(|| anyhow!("Unknown room"))?;
        let delete = make_room_delete(&node, &room.pub_key, 1, target.trim())?;
        let outgoing = if let Some(room_identity) = &room.room_identity {
            wrap_commit(delete, room_identity, now_ms())?
        } else {
            delete
        };
        self.pool.put(&outgoing)?;
        self.emit_snapshot();
        if self.config.relays.is_empty() {
            self.status = "Message deleted locally".to_owned();
            return Ok(());
        }
        match self.exchange(vec![outgoing], &room.pub_key, PublishKind::Delete) {
            Ok(ExchangeDispatch::Queued) => self.status = "Delete queued".to_owned(),
            Ok(ExchangeDispatch::Synced) => self.status = "Message deleted".to_owned(),
            Err(error) => self.status = format!("Message deleted locally: {error:#}"),
        }
        Ok(())
    }

    fn react_message(&mut self, room_id: &str, target: &str, emoji: &str) -> Result<()> {
        if target.trim().is_empty() || emoji.trim().is_empty() {
            bail!("No reaction selected");
        }
        let node = self.node()?.clone();
        let room = self
            .config
            .rooms
            .iter()
            .find(|room| room.pub_key == room_id)
            .cloned()
            .ok_or_else(|| anyhow!("Unknown room"))?;
        self.wait_for_outgoing_slot();
        let draft = make_room_react(&node, &room.pub_key, 1, target.trim(), emoji.trim())?;
        self.last_outgoing_ts = innermost(&draft).d.ts;
        let outgoing = if let Some(room_identity) = &room.room_identity {
            let timestamp = now_ms().max(innermost(&draft).d.ts);
            wrap_commit(draft, room_identity, timestamp)?
        } else {
            draft
        };
        self.pool.put(&outgoing)?;
        self.emit_snapshot();
        if self.config.relays.is_empty() {
            self.status = "Reaction saved locally".to_owned();
            return Ok(());
        }
        match self.exchange(vec![outgoing], &room.pub_key, PublishKind::Reaction) {
            Ok(ExchangeDispatch::Queued) => self.status = "Reaction queued".to_owned(),
            Ok(ExchangeDispatch::Synced) => self.status = "Reaction added".to_owned(),
            Err(error) => self.status = format!("Reaction saved locally: {error:#}"),
        }
        Ok(())
    }

    fn edit_message(&mut self, room_id: &str, target: &str, body: &str) -> Result<()> {
        let body = body.trim();
        if target.trim().is_empty() || body.is_empty() {
            bail!("No edit text");
        }
        let node = self.node()?.clone();
        let room = self
            .config
            .rooms
            .iter()
            .find(|room| room.pub_key == room_id)
            .cloned()
            .ok_or_else(|| anyhow!("Unknown room"))?;
        self.wait_for_outgoing_slot();
        let draft = make_room_edit(&node, &room.pub_key, 1, target.trim(), body)?;
        self.last_outgoing_ts = innermost(&draft).d.ts;
        let outgoing = if let Some(room_identity) = &room.room_identity {
            let timestamp = now_ms().max(innermost(&draft).d.ts);
            wrap_commit(draft, room_identity, timestamp)?
        } else {
            draft
        };
        self.pool.put(&outgoing)?;
        self.emit_snapshot();
        if self.config.relays.is_empty() {
            self.status = "Message edited locally".to_owned();
            return Ok(());
        }
        match self.exchange(vec![outgoing], &room.pub_key, PublishKind::Edit) {
            Ok(ExchangeDispatch::Queued) => self.status = "Edit queued".to_owned(),
            Ok(ExchangeDispatch::Synced) => self.status = "Message edited".to_owned(),
            Err(error) => self.status = format!("Message edited locally: {error:#}"),
        }
        Ok(())
    }

    fn flag_message(&mut self, room_id: &str, target: &str, category: &str) -> Result<()> {
        if target.trim().is_empty() {
            bail!("No message selected");
        }
        let node = self.node()?.clone();
        let room = self
            .config
            .rooms
            .iter()
            .find(|room| room.pub_key == room_id)
            .cloned()
            .ok_or_else(|| anyhow!("Unknown room"))?;
        let category = if category.trim().is_empty() {
            "spam"
        } else {
            category.trim()
        };
        let flag = make_room_flag(&node, &room.pub_key, target.trim(), category, None)?;
        let outgoing = if let Some(room_identity) = &room.room_identity {
            wrap_commit(flag, room_identity, now_ms())?
        } else {
            flag
        };
        self.pool.put(&outgoing)?;
        if self.config.relays.is_empty() {
            self.status = "Message flagged locally".to_owned();
            return Ok(());
        }
        match self.exchange(
            vec![outgoing],
            &room.pub_key,
            PublishKind::Flag {
                category: category.to_owned(),
            },
        ) {
            Ok(ExchangeDispatch::Queued) => self.status = "Flag queued".to_owned(),
            Ok(ExchangeDispatch::Synced) => self.status = format!("Message flagged as {category}"),
            Err(error) => self.status = format!("Message flagged locally: {error:#}"),
        }
        Ok(())
    }

    fn attest_node(&mut self, target: &str, level: &str) -> Result<()> {
        if target.trim().is_empty() {
            bail!("No node selected");
        }
        let node = self.node()?.clone();
        let attestation = make_side_attestation(&node, target.trim(), level, None)?;
        self.pool.put_attestation(&attestation)?;
        if let Some(room) = self.active_room().map(|room| room.pub_key.clone()) {
            let _ = self.exchange(vec![attestation], &room, PublishKind::Other);
        }
        self.status = format!("Attestation recorded: {level}");
        Ok(())
    }

    fn block_node(&mut self, node_pub: &str, kind: &str, reason: &str) -> Result<()> {
        if node_pub.trim().is_empty() {
            bail!("No node selected");
        }
        let kind = if kind == "spam" { "spam" } else { "block" };
        let reason = reason.trim();
        self.pool.block_node(
            node_pub.trim(),
            kind,
            if reason.is_empty() {
                None
            } else {
                Some(reason)
            },
            now_ms(),
        )?;
        self.clear_all_room_caches();
        self.status = if kind == "spam" {
            "Node marked as spam".to_owned()
        } else {
            "Node blocked".to_owned()
        };
        Ok(())
    }

    fn unblock_node(&mut self, node_pub: &str) -> Result<()> {
        if !self.pool.unblock_node(node_pub)? {
            bail!("Node is not blocked");
        }
        self.clear_all_room_caches();
        self.status = "Node unblocked".to_owned();
        Ok(())
    }

    fn set_rtl(&mut self, enabled: bool) -> Result<()> {
        self.config.rtl = enabled;
        self.save_config()?;
        self.status = if enabled {
            "Right-to-left layout enabled".to_owned()
        } else {
            "Left-to-right layout enabled".to_owned()
        };
        Ok(())
    }

    fn set_notifications(&mut self, enabled: bool) -> Result<()> {
        self.config.notifications = enabled;
        self.save_config()?;
        self.status = if enabled {
            "Notifications enabled".to_owned()
        } else {
            "Notifications disabled".to_owned()
        };
        Ok(())
    }

    fn set_notify_sender(&mut self, enabled: bool) -> Result<()> {
        self.config.notify_sender = enabled;
        self.save_config()?;
        self.status = if enabled {
            "Notification sender names shown".to_owned()
        } else {
            "Notification sender names hidden".to_owned()
        };
        Ok(())
    }

    fn set_notify_preview(&mut self, enabled: bool) -> Result<()> {
        self.config.notify_preview = enabled;
        self.save_config()?;
        self.status = if enabled {
            "Notification previews shown".to_owned()
        } else {
            "Notification previews hidden".to_owned()
        };
        Ok(())
    }

    fn set_theme(&mut self, theme: &str) -> Result<()> {
        let theme = theme.trim();
        let theme = if theme.is_empty() { default_theme() } else { theme.to_owned() };
        if !matches!(
            theme.as_str(),
            "ember" | "midnight" | "daylight" | "forest" | "plum" | "rose"
        ) {
            bail!("Unknown theme: {theme}");
        }
        self.config.theme = theme;
        self.save_config()?;
        self.status = format!("Theme set to {}", self.config.theme);
        Ok(())
    }

    fn set_chat_pattern(&mut self, pattern: &str) -> Result<()> {
        let pattern = pattern.trim();
        let pattern = if pattern.is_empty() {
            default_chat_pattern()
        } else {
            pattern.to_owned()
        };
        if !matches!(pattern.as_str(), "none" | "dots" | "grid" | "waves") {
            bail!("Unknown chat background: {pattern}");
        }
        self.config.chat_pattern = pattern;
        self.save_config()?;
        self.status = format!("Chat background set to {}", self.config.chat_pattern);
        Ok(())
    }

    fn set_animations(&mut self, enabled: bool) -> Result<()> {
        self.config.animations = enabled;
        self.save_config()?;
        self.status = if enabled {
            "Motion enabled".to_owned()
        } else {
            "Motion reduced".to_owned()
        };
        Ok(())
    }

    fn refresh_relay_service_config(&mut self) {
        #[cfg(target_os = "android")]
        {
            let (Some(host), Some(node)) = (&self.host, &self.config.identity) else {
                self.relay_service_config = None;
                return;
            };
            let port = host.port;
            let proto = host.proto.clone();
            let node = node.clone();
            let rooms: HashMap<String, LocalRoom> = self
                .config
                .rooms
                .iter()
                .filter_map(|room| {
                    room.room_identity
                        .clone()
                        .map(|identity| (room.pub_key.clone(), identity))
                })
                .collect();
            let Ok(json) = serde_json::to_string(&RelayHostConfig {
                data_dir: self.data_dir.to_string_lossy().into_owned(),
                node,
                rooms,
                port,
                proto: proto.clone(),
            }) else {
                return;
            };
            if self.relay_service_config.as_deref() == Some(json.as_str()) {
                return;
            }
            crate::platform::host_started(&format!("{proto}://0.0.0.0:{port}"), &json);
            self.relay_service_config = Some(json);
        }
    }

    fn start_host(&mut self, port: u16, proto: &str) -> Result<()> {
        if self.host.is_some() {
            bail!("The relay host is already running");
        }
        if port == 0 {
            bail!("Port must be between 1 and 65535");
        }
        let proto = match proto {
            "http" => "http",
            "ws" | "" => "ws",
            other => bail!("Unsupported relay protocol: {other}"),
        };
        let addr: SocketAddr = format!("0.0.0.0:{port}")
            .parse()
            .context("Invalid relay port")?;
        std::net::TcpListener::bind(addr)
            .with_context(|| format!("Port {port} is already in use"))?;
        let node = self.node()?.clone();
        let rooms: HashMap<String, LocalRoom> = self
            .config
            .rooms
            .iter()
            .filter_map(|room| {
                room.room_identity
                    .clone()
                    .map(|identity| (room.pub_key.clone(), identity))
            })
            .collect();
        let metrics = Arc::new(RelayMetrics::new());
        let service_config = serde_json::to_string(&RelayHostConfig {
            data_dir: self.data_dir.to_string_lossy().into_owned(),
            node: node.clone(),
            rooms: rooms.clone(),
            port,
            proto: proto.to_owned(),
        })?;
        let relay_config = Arc::new(RelayConfig {
            node,
            endpoints: vec![EndpointConfig {
                addr,
                proto: proto.to_owned(),
                path: Some("/".to_owned()),
                tls: None,
            }],
            pool: Arc::clone(&self.pool),
            rooms,
            metrics: Some(Arc::clone(&metrics)),
            batch_processor: None,
        });
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        std::thread::Builder::new()
            .name("toloo-relay-host".to_owned())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                let Ok(runtime) = runtime else {
                    return;
                };
                let result: Result<()> = runtime.block_on(async move {
                    tokio::select! {
                        result = run_relay(relay_config) => result,
                        _ = stop_rx => Ok(()),
                    }
                });
                if let Err(error) = result {
                    eprintln!("relay host stopped: {error:#}");
                }
            })?;
        let auto_start = self
            .config
            .host
            .as_ref()
            .map(|host| host.auto_start)
            .unwrap_or(false);
        self.config.host = Some(HostConfig {
            port,
            proto: proto.to_owned(),
            auto_start,
        });
        self.save_config()?;
        self.host = Some(HostHandle {
            stop: stop_tx,
            metrics,
            port,
            proto: proto.to_owned(),
        });
        crate::platform::host_started(&format!("{proto}://0.0.0.0:{port}"), &service_config);
        self.relay_service_config = Some(service_config);
        self.status = format!("Relay host listening on {proto}://0.0.0.0:{port}");
        Ok(())
    }

    fn stop_host(&mut self) -> Result<()> {
        let Some(host) = self.host.take() else {
            bail!("The relay host is not running");
        };
        let _ = host.stop.send(());
        crate::platform::host_stopped();
        self.relay_service_config = None;
        self.status = "Relay host stopped".to_owned();
        Ok(())
    }

    fn set_host_auto_start(&mut self, enabled: bool, port: &str, proto: &str) -> Result<()> {
        let port = port
            .trim()
            .parse::<u16>()
            .context("Relay port must be a number between 1 and 65535")?;
        if port == 0 {
            bail!("Port must be between 1 and 65535");
        }
        let proto = match proto {
            "http" => "http",
            "ws" | "" => "ws",
            other => bail!("Unsupported relay protocol: {other}"),
        };
        let (port, proto) = if let Some(host) = &self.host {
            (host.port, host.proto.clone())
        } else {
            (port, proto.to_owned())
        };
        self.config.host = Some(HostConfig {
            port,
            proto: proto.clone(),
            auto_start: enabled,
        });
        self.save_config()?;
        if enabled && self.host.is_none() && self.config.identity.is_some() {
            self.start_host(port, &proto)?;
        } else {
            self.status = if enabled {
                "Relay host will start automatically".to_owned()
            } else {
                "Relay host auto-start disabled".to_owned()
            };
        }
        Ok(())
    }

    fn maybe_auto_start_host(&mut self) {
        if self.locked || self.host.is_some() {
            return;
        }
        let Some(host) = self.config.host.clone() else {
            return;
        };
        if !host.auto_start || self.config.identity.is_none() {
            return;
        }
        if let Err(error) = self.start_host(host.port, &host.proto) {
            self.status = format!("Auto-start relay failed: {error:#}");
        }
    }

    fn add_dm_contact(&mut self, sig_pub: &str, enc_pub: &str, name: &str) -> Result<()> {
        let node = self.node()?.clone();
        let sig_pub = sig_pub.trim();
        let enc_pub = enc_pub.trim();
        if sig_pub == node.sig.pub_key {
            bail!("That is this device's own identity");
        }
        for (value, label) in [(sig_pub, "signing"), (enc_pub, "encryption")] {
            if value.len() != 43
                || base64url::decode(value)
                    .map(|bytes| bytes.len() != 32)
                    .unwrap_or(true)
            {
                bail!("The {label} key must be 43 base64url characters");
            }
        }
        let existing = self
            .config
            .dm_contacts
            .iter()
            .position(|contact| contact.sig_pub == sig_pub);
        let display_name = if name.trim().is_empty() {
            existing
                .and_then(|index| self.config.dm_contacts.get(index))
                .map(|contact| contact.name.clone())
                .unwrap_or_else(|| short_key(sig_pub))
        } else {
            name.trim().to_owned()
        };
        if let Some(index) = existing {
            let contact = &mut self.config.dm_contacts[index];
            if contact.enc_pub != enc_pub {
                self.dm_bodies.clear();
                self.dm_blob_refs.clear();
            }
            contact.enc_pub = enc_pub.to_owned();
            contact.name = display_name;
        } else {
            self.config.dm_contacts.push(DmContactConfig {
                sig_pub: sig_pub.to_owned(),
                enc_pub: enc_pub.to_owned(),
                name: display_name,
            });
        }
        self.active_dm = Some(sig_pub.to_owned());
        self.mark_dm_read(sig_pub);
        self.save_config()?;
        self.refresh_dms()?;
        self.status = "Direct message ready".to_owned();
        Ok(())
    }

    fn select_dm(&mut self, peer: &str) -> Result<()> {
        if !self
            .config
            .dm_contacts
            .iter()
            .any(|contact| contact.sig_pub == peer)
        {
            bail!("Unknown contact");
        }
        self.active_dm = Some(peer.to_owned());
        self.mark_dm_read(peer);
        self.save_config()?;
        Ok(())
    }

    fn clear_dm_state(&mut self) {
        self.dm_cache.clear();
        self.dm_bodies.clear();
        self.dm_blob_refs.clear();
        self.dm_blobs.clear();
        self.dm_threads.clear();
        self.active_dm = None;
    }

    fn mark_dm_read(&mut self, peer: &str) {
        let latest = self
            .dm_threads
            .get(peer)
            .map(|thread| thread.latest_ts)
            .unwrap_or(0);
        if latest <= self.config.dm_read_marks.get(peer).copied().unwrap_or(0) {
            return;
        }
        self.config.dm_read_marks.insert(peer.to_owned(), latest);
        if let Some(thread) = self.dm_threads.get_mut(peer) {
            thread.unread = 0;
        }
    }

    fn send_dm(&mut self, body: &str) -> Result<()> {
        let body = body.trim();
        if body.is_empty() {
            return Ok(());
        }
        let node = self.node()?.clone();
        let peer = self
            .active_dm
            .clone()
            .ok_or_else(|| anyhow!("Select a direct message first"))?;
        let contact = self
            .config
            .dm_contacts
            .iter()
            .find(|contact| contact.sig_pub == peer)
            .cloned()
            .ok_or_else(|| anyhow!("Add the recipient first"))?;
        let pair_key = self
            .dm_cache
            .pair_key(&node.enc.priv_key, &contact.enc_pub)?;
        let envelope = make_private_message_with_pair_key(
            &node,
            &peer,
            &contact.enc_pub,
            &pair_key,
            body,
            Vec::new(),
        )?;
        let event_id = eid(&envelope);
        self.pool.put(&envelope)?;
        self.dm_bodies.insert(event_id, body.to_owned());
        if !self.config.relays.is_empty() && self.net_tx.is_some() {
            self.enqueue_net_job(
                NetScope::PrivatePublish,
                vec![envelope],
                vec![WantRoom {
                    room_pub: node.sig.pub_key.clone(),
                    after: 0,
                    limit: 500,
                }],
                vec!["private.message".to_owned(), "private.blob".to_owned()],
            )?;
            self.refresh_dms()?;
            self.status = "Sending private message…".to_owned();
            return Ok(());
        }
        let published = if self.config.relays.is_empty() {
            Ok(0)
        } else {
            self.request_private(vec![envelope])
        };
        self.refresh_dms()?;
        self.status = match published {
            Ok(_) => "Private message sent".to_owned(),
            Err(error) => format!("Private message saved locally: {error:#}"),
        };
        Ok(())
    }

    fn sync_dms(&mut self) -> Result<()> {
        self.sync_dms_with(true)
    }

    fn sync_dms_with(&mut self, announce: bool) -> Result<()> {
        self.node()?;
        if self.config.relays.is_empty() {
            self.refresh_dms()?;
            if announce {
                self.status = "No relay configured".to_owned();
            }
            return Ok(());
        }
        if self.net_tx.is_some() {
            if self.private_sync_inflight {
                return Ok(());
            }
            self.private_sync_inflight = true;
            let node = self.node()?.clone();
            let result = self.enqueue_net_job(
                NetScope::PrivateSync { announce },
                Vec::new(),
                vec![WantRoom {
                    room_pub: node.sig.pub_key.clone(),
                    after: 0,
                    limit: 500,
                }],
                vec!["private.message".to_owned(), "private.blob".to_owned()],
            );
            if let Err(error) = result {
                self.private_sync_inflight = false;
                bail!("Could not queue DM sync: {error:#}");
            }
            self.refresh_dms()?;
            if announce {
                self.status = "Syncing private messages…".to_owned();
            }
            return Ok(());
        }
        let fetched = self.request_private(Vec::new())?;
        self.refresh_dms()?;
        if announce {
            self.status = format!("Synced {fetched} private event(s)");
        }
        Ok(())
    }

    fn request_private(&mut self, offers: Vec<Envelope>) -> Result<usize> {
        let node = self.node()?.clone();
        if self.config.relays.is_empty() {
            return Ok(0);
        }
        let want_rooms = vec![WantRoom {
            room_pub: node.sig.pub_key.clone(),
            after: 0,
            limit: 500,
        }];
        let proxy = self.proxy();
        let mut total = 0usize;
        let mut reached = 0usize;
        let mut errors = Vec::new();
        for relay in self.config.relays.clone() {
            let config = PoolExchangeConfig {
                offer: offers.clone(),
                want_rooms: want_rooms.clone(),
                types: vec!["private.message".to_owned(), "private.blob".to_owned()],
                proxy: proxy.clone(),
                timeout: Some(Duration::from_secs(30)),
            };
            match self
                .runtime
                .block_on(pool_exchange(&relay, &node, config, TlsVerify::AcceptAny))
            {
                Ok(envelopes) => {
                    reached += 1;
                    total += envelopes.len();
                    self.ingest_envelopes(&envelopes)?;
                }
                Err(error) => errors.push(format!("{relay}: {error}")),
            }
        }
        if reached == 0 {
            bail!("{}", errors.join("; "));
        }
        Ok(total)
    }

    fn decrypt_dm_content(
        &mut self,
        node: &LocalNode,
        cipher: &PrivateCiphertextV2,
        mine: bool,
        peer_enc: &str,
    ) -> Option<serde_json::Value> {
        if mine {
            if peer_enc.is_empty() {
                return None;
            }
            self.dm_cache
                .pair_key(&node.enc.priv_key, peer_enc)
                .and_then(|pair_key| decrypt_private_v2_with_key(cipher, peer_enc, &pair_key))
                .ok()
        } else {
            self.dm_cache
                .pair_key(&node.enc.priv_key, &cipher.from)
                .and_then(|pair_key| {
                    decrypt_private_v2_with_key(cipher, &node.enc.pub_key, &pair_key)
                })
                .ok()
        }
    }

    fn refresh_dms(&mut self) -> Result<()> {
        let node = self.node()?.clone();
        let entries = self.pool.get_private(&node.sig.pub_key)?;
        self.dm_blobs.clear();
        let mut best: HashMap<String, (u8, Envelope)> = HashMap::new();
        let mut acknowledged: HashSet<String> = HashSet::new();
        for entry in entries {
            let inner = innermost(&entry.env);
            if inner.d.t != "private.message" && inner.d.t != "private.blob" {
                continue;
            }
            let event_id = eid(&entry.env);
            let layer = depth(&entry.env);
            if layer >= 2 && inner.d.t == "private.message" {
                acknowledged.insert(event_id.clone());
            }
            let replace = best
                .get(&event_id)
                .map(|(existing_depth, _)| layer > *existing_depth)
                .unwrap_or(true);
            if replace {
                best.insert(event_id, (layer, (*entry.env).clone()));
            }
        }

        let mut contacts_changed = false;
        let mut marks_changed = false;
        let mut threads: HashMap<String, Vec<DmMessageView>> = HashMap::new();
        let mut pending_acks = Vec::new();
        for (event_id, (layer, envelope)) in &best {
            let inner = innermost(envelope);
            let Some(content) = inner.d.c.as_ref() else {
                continue;
            };
            let Ok(cipher) = private_cipher_from_value(content) else {
                continue;
            };
            let mine = inner.d.n == node.sig.pub_key;
            let peer = if mine {
                inner.d.to.clone().unwrap_or_default()
            } else {
                inner.d.n.clone()
            };
            if peer.is_empty() {
                continue;
            }

            let contact_index = self
                .config
                .dm_contacts
                .iter()
                .position(|contact| contact.sig_pub == peer);
            let mut peer_enc = contact_index
                .and_then(|index| self.config.dm_contacts.get(index))
                .map(|contact| contact.enc_pub.clone())
                .unwrap_or_default();
            if !mine && peer_enc != cipher.from {
                if let Some(index) = contact_index {
                    self.config.dm_contacts[index].enc_pub = cipher.from.clone();
                } else {
                    self.config.dm_contacts.push(DmContactConfig {
                        sig_pub: peer.clone(),
                        enc_pub: cipher.from.clone(),
                        name: short_key(&peer),
                    });
                }
                contacts_changed = true;
                self.dm_bodies.clear();
                self.dm_blob_refs.clear();
                peer_enc = cipher.from.clone();
            }

            if inner.d.t == "private.blob" {
                if let Some(content) = self.decrypt_dm_content(&node, &cipher, mine, &peer_enc) {
                    if let Some(meta) = dm_blob_meta(&content) {
                        self.dm_blobs.insert(event_id.clone(), meta);
                    }
                }
                continue;
            }

            let body = if let Some(cached) = self.dm_bodies.get(event_id).cloned() {
                cached
            } else {
                let decrypted = self.decrypt_dm_content(&node, &cipher, mine, &peer_enc);
                let body = decrypted
                    .as_ref()
                    .and_then(|content| content.get("body"))
                    .and_then(|value| value.as_str())
                    .map(str::to_owned)
                    .unwrap_or_else(|| "(unable to decrypt)".to_owned());
                if let Some(id) = decrypted
                    .as_ref()
                    .and_then(|content| content.get("blobs"))
                    .and_then(|value| value.as_array())
                    .and_then(|ids| ids.first())
                    .and_then(|id| id.as_str())
                {
                    self.dm_blob_refs.insert(event_id.clone(), id.to_owned());
                }
                self.dm_bodies.insert(event_id.clone(), body.clone());
                body
            };

            threads
                .entry(peer.clone())
                .or_default()
                .push(DmMessageView {
                    eid: event_id.clone(),
                    peer: peer.clone(),
                    body,
                    ts: inner.d.ts,
                    depth: *layer,
                    mine,
                    attachment_hash: String::new(),
                    attachment_name: String::new(),
                    attachment_mime: String::new(),
                    attachment_size: String::new(),
                });

            if !mine && *layer == 1 && !acknowledged.contains(event_id) {
                if let Ok(ack) = wrap_private_ack(envelope.clone(), &node) {
                    pending_acks.push(ack);
                }
            }
        }

        for messages in threads.values_mut() {
            for message in messages {
                let Some(blob_id) = self.dm_blob_refs.get(&message.eid) else {
                    continue;
                };
                let Some(blob) = self.dm_blobs.get(blob_id) else {
                    continue;
                };
                message.attachment_hash = blob.hash.clone();
                message.attachment_name = blob.name.clone();
                message.attachment_mime = blob.mime.clone();
                message.attachment_size = attachment_size_label(blob.plain_size);
            }
        }

        let mut refreshed = HashMap::new();
        for (peer, mut messages) in threads {
            messages.sort_by(|a, b| a.ts.cmp(&b.ts).then_with(|| a.eid.cmp(&b.eid)));
            let Some(latest) = messages.last() else {
                continue;
            };
            let mut mark = self.config.dm_read_marks.get(&peer).copied().unwrap_or(0);
            if self.active_dm.as_deref() == Some(peer.as_str()) && latest.ts > mark {
                mark = latest.ts;
                self.config.dm_read_marks.insert(peer.clone(), mark);
                marks_changed = true;
            }
            let unread = messages
                .iter()
                .filter(|message| !message.mine && message.ts > mark)
                .count() as i32;
            refreshed.insert(
                peer,
                DmThread {
                    preview: preview_text(&latest.body),
                    time_label: clock_short(latest.ts),
                    latest_ts: latest.ts,
                    unread,
                    messages,
                },
            );
        }
        self.dm_threads = refreshed;
        if contacts_changed || marks_changed {
            self.save_config()?;
        }

        if !pending_acks.is_empty() {
            let refs: Vec<&Envelope> = pending_acks.iter().collect();
            self.pool.put_batch(&refs)?;
            if !self.config.relays.is_empty() {
                if let Err(error) = self.request_private(pending_acks) {
                    eprintln!("[toloo] private ack publish failed: {error:#}");
                }
            }
        }
        Ok(())
    }

    fn dm_message_views(
        &self,
        peer: &str,
        own_sig: Option<&str>,
        contact_name: &str,
    ) -> Vec<MessageView> {
        let Some(thread) = self.dm_threads.get(peer) else {
            return Vec::new();
        };
        let mut previous_day = String::new();
        let mut previous_author = String::new();
        thread
            .messages
            .iter()
            .map(|message| {
                let author_id = if message.mine {
                    own_sig.unwrap_or("").to_owned()
                } else {
                    message.peer.clone()
                };
                let author = if message.mine {
                    "You".to_owned()
                } else {
                    contact_name.to_owned()
                };
                let day = day_label(message.ts);
                let new_day = day != previous_day;
                let grouped = !new_day && previous_author == author_id;
                previous_day = day.clone();
                previous_author = author_id.clone();
                MessageView {
                    eid: message.eid.clone(),
                    author: author.clone(),
                    author_id,
                    author_initial: initial(&author),
                    body: message.body.clone(),
                    clock: clock(message.ts),
                    mine: message.mine,
                    committed: message.depth >= 2,
                    status: if message.depth >= 2 {
                        "delivered".to_owned()
                    } else {
                        "sending".to_owned()
                    },
                    day_label: day,
                    new_day,
                    grouped,
                    edited: false,
                    reactions: Vec::new(),
                    attachment_hash: message.attachment_hash.clone(),
                    attachment_name: message.attachment_name.clone(),
                    attachment_mime: message.attachment_mime.clone(),
                    attachment_size: message.attachment_size.clone(),
                }
            })
            .collect()
    }

    fn send_message(&mut self, body: &str) -> Result<()> {
        let body = body.trim();
        if body.is_empty() {
            return Ok(());
        }
        let node = self.node()?.clone();
        let room = self
            .active_room()
            .cloned()
            .ok_or_else(|| anyhow!("Select a room first"))?;
        let now = now_ms();
        if now <= self.last_outgoing_ts {
            std::thread::sleep(Duration::from_millis(self.last_outgoing_ts - now + 1));
        }
        let draft = make_room_message(&node, &room.pub_key, 1, body, vec![])?;
        self.last_outgoing_ts = innermost(&draft).d.ts;
        let outgoing = if let Some(room_identity) = &room.room_identity {
            let timestamp = now_ms().max(innermost(&draft).d.ts);
            wrap_commit(draft, room_identity, timestamp)?
        } else {
            draft
        };
        self.pool.put(&outgoing)?;
        self.status = "Sending message…".to_owned();
        let outgoing_id = eid(&outgoing);
        self.emit_snapshot();

        let offers = room
            .room_create
            .clone()
            .map(|create| vec![create, outgoing.clone()])
            .unwrap_or_else(|| vec![outgoing]);
        match self.exchange(
            offers,
            &room.pub_key,
            PublishKind::Message {
                eid: outgoing_id.clone(),
            },
        ) {
            Ok(ExchangeDispatch::Queued) => {
                self.status = "Sending message…".to_owned();
            }
            Ok(ExchangeDispatch::Synced) => {
                self.failed_messages.remove(&outgoing_id);
                if room.room_identity.is_some() {
                    let committed = self.commit_pending(&room)?;
                    self.status = format!("Sent and committed {committed} pending event(s)");
                } else {
                    self.status = "Message sent".to_owned();
                }
            }
            Err(error) => {
                self.failed_messages.insert(outgoing_id);
                self.status = format!("Message saved locally: {error:#}");
            }
        }
        Ok(())
    }

    fn wait_for_outgoing_slot(&mut self) {
        let now = now_ms();
        if now <= self.last_outgoing_ts {
            std::thread::sleep(Duration::from_millis(self.last_outgoing_ts - now + 1));
        }
    }

    fn upload_blob_pieces(&self, manifest: &BlobManifest, pieces: &[Vec<u8>]) -> Result<()> {
        if self.config.relays.is_empty() {
            bail!("Add a relay before sending attachments");
        }
        let node = self.node()?.clone();
        let proxy = self.proxy();
        let urls = self.config.relays.clone();
        let cancel = begin_transfer("Uploading attachment…");
        let mut control = BlobTransferControl::new(cancel)
            .with_progress(|done, total| update_transfer(done, total));
        let result = self.runtime.block_on(blob_upload_many(
            &urls,
            &node,
            manifest,
            pieces,
            TlsVerify::AcceptAny,
            proxy.as_ref(),
            &mut control,
        ));
        end_transfer();
        result
    }

    fn download_blob_bytes(&self, manifest: &BlobManifest) -> Result<Vec<u8>> {
        if self.config.relays.is_empty() {
            bail!("Add a relay before downloading attachments");
        }
        let node = self.node()?.clone();
        let proxy = self.proxy();
        let urls = self.config.relays.clone();
        let cancel = begin_transfer("Downloading attachment…");
        let mut control = BlobTransferControl::new(cancel)
            .with_progress(|done, total| update_transfer(done, total));
        let result = self.runtime.block_on(blob_download_many(
            &urls,
            &node,
            manifest,
            TlsVerify::AcceptAny,
            proxy.as_ref(),
            &mut control,
        ));
        end_transfer();
        result
    }

    fn upload_attachment_blob(
        &mut self,
        manifest: &BlobManifest,
        pieces: &[Vec<u8>],
    ) -> Result<bool> {
        match self.upload_blob_pieces(manifest, pieces) {
            Ok(()) => Ok(true),
            Err(error) if transfer_cancelled(&error) => {
                self.status = "Attachment upload cancelled".to_owned();
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    fn download_attachment_blob(&mut self, manifest: &BlobManifest) -> Result<Option<Vec<u8>>> {
        match self.download_blob_bytes(manifest) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if transfer_cancelled(&error) => {
                self.status = "Attachment download cancelled".to_owned();
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    fn find_room_blob_manifest(&self, room_id: &str, hash: &str) -> Option<BlobManifest> {
        let entries = self.pool.get_room_channel(room_id, 1).ok()?;
        for entry in entries {
            let inner = innermost(&entry.env);
            if inner.d.t != "room.blob" {
                continue;
            }
            let Some(manifest) = room_blob_manifest(&inner) else {
                continue;
            };
            if manifest.hash.eq_ignore_ascii_case(hash) {
                return Some(manifest);
            }
        }
        None
    }

    fn send_attachment(
        &mut self,
        name: &str,
        mime: &str,
        path: &std::path::Path,
        temporary: bool,
    ) -> Result<()> {
        if self.active_dm.is_some() {
            self.send_dm_attachment(name, mime, path, temporary)
        } else {
            self.send_room_attachment(name, mime, path, temporary)
        }
    }

    fn send_dm_attachment(
        &mut self,
        name: &str,
        mime: &str,
        path: &std::path::Path,
        temporary: bool,
    ) -> Result<()> {
        let (name, mime, bytes) = read_attachment_file(name, mime, path, temporary)?;
        let node = self.node()?.clone();
        let peer = self
            .active_dm
            .clone()
            .ok_or_else(|| anyhow!("Select a direct message first"))?;
        let contact = self
            .config
            .dm_contacts
            .iter()
            .find(|contact| contact.sig_pub == peer)
            .cloned()
            .ok_or_else(|| anyhow!("Add the recipient first"))?;
        let pair_key = self
            .dm_cache
            .pair_key(&node.enc.priv_key, &contact.enc_pub)?;

        let blob_key = blob::generate_blob_key();
        let (manifest, pieces) = blob::encrypt_blob(&bytes, &blob_key, ATTACHMENT_PIECE_SIZE)?;
        self.status = format!("Uploading encrypted {name}…");
        if !self.upload_attachment_blob(&manifest, &pieces)? {
            return Ok(());
        }

        let blob = make_private_blob_with_pair_key(
            &node,
            &peer,
            &contact.enc_pub,
            &pair_key,
            &manifest,
            &blob_key,
            bytes.len() as u64,
            Some(&mime),
            Some(&name),
        )?;
        let blob_id = eid(&blob);
        wait_until_after(innermost(&blob).d.ts);
        let message = make_private_message_with_pair_key(
            &node,
            &peer,
            &contact.enc_pub,
            &pair_key,
            &name,
            vec![blob_id.clone()],
        )?;
        let message_id = eid(&message);
        self.pool.put_batch(&[&blob, &message])?;
        self.dm_bodies.insert(message_id.clone(), name.clone());
        self.dm_blob_refs.insert(message_id, blob_id.clone());
        self.dm_blobs.insert(
            blob_id,
            DmBlobMeta {
                hash: manifest.hash.clone(),
                name: name.clone(),
                mime: mime.clone(),
                plain_size: bytes.len() as u64,
                manifest,
                key: blob_key,
            },
        );
        let published = if self.config.relays.is_empty() {
            Ok(0)
        } else {
            self.request_private(vec![blob, message])
        };
        self.refresh_dms()?;
        self.status = match published {
            Ok(_) => format!(
                "Encrypted attachment sent ({})",
                attachment_size_label(bytes.len() as u64)
            ),
            Err(error) => format!("Encrypted attachment saved locally: {error:#}"),
        };
        Ok(())
    }

    fn send_room_attachment(
        &mut self,
        name: &str,
        mime: &str,
        path: &std::path::Path,
        temporary: bool,
    ) -> Result<()> {
        let (name, mime, bytes) = read_attachment_file(name, mime, path, temporary)?;
        let room = self
            .active_room()
            .cloned()
            .ok_or_else(|| anyhow!("Select a room first"))?;
        let size = bytes.len() as u64;

        let (manifest, pieces) = blob::split_blob(&bytes, ATTACHMENT_PIECE_SIZE)?;
        self.status = format!("Uploading {name}…");
        if !self.upload_attachment_blob(&manifest, &pieces)? {
            return Ok(());
        }

        let node = self.node()?.clone();
        self.wait_for_outgoing_slot();
        let metadata =
            make_room_blob(&node, &room.pub_key, 1, &manifest, Some(&mime), Some(&name))?;
        self.last_outgoing_ts = innermost(&metadata).d.ts;
        let metadata_id = eid(&metadata);
        self.wait_for_outgoing_slot();
        let message = make_room_message(&node, &room.pub_key, 1, &name, vec![metadata_id])?;
        self.last_outgoing_ts = innermost(&message).d.ts;

        let mut outgoing = Vec::with_capacity(2);
        if let Some(room_identity) = &room.room_identity {
            let mut timestamp = now_ms();
            for event in [metadata, message] {
                timestamp = timestamp
                    .max(innermost(&event).d.ts)
                    .max(timestamp.saturating_add(1));
                outgoing.push(wrap_commit(event, room_identity, timestamp)?);
            }
        } else {
            outgoing.push(metadata);
            outgoing.push(message);
        }
        let refs: Vec<&Envelope> = outgoing.iter().collect();
        self.pool.put_batch(&refs)?;

        let mut offers = room
            .room_create
            .clone()
            .map(|create| vec![create])
            .unwrap_or_default();
        offers.extend(outgoing);
        match self.exchange(offers, &room.pub_key, PublishKind::Other) {
            Ok(ExchangeDispatch::Queued) => {
                self.status = format!("Sending attachment ({})…", attachment_size_label(size));
            }
            Ok(ExchangeDispatch::Synced) => {
                if room.room_identity.is_some() {
                    let committed = self.commit_pending(&room)?;
                    self.status = format!(
                        "Attachment sent ({}); committed {committed} pending event(s)",
                        attachment_size_label(size)
                    );
                } else {
                    self.status = format!("Attachment sent ({})", attachment_size_label(size));
                }
            }
            Err(error) => {
                self.status = format!("Attachment saved locally: {error:#}");
            }
        }
        Ok(())
    }

    fn download_attachment(&mut self, hash: &str, name: &str) -> Result<()> {
        if self.active_dm.is_some() {
            return self.download_dm_attachment(hash, name);
        }
        let room = self
            .active_room()
            .ok_or_else(|| anyhow!("Select a room first"))?
            .clone();
        let manifest = self
            .find_room_blob_manifest(&room.pub_key, hash)
            .ok_or_else(|| anyhow!("Attachment metadata not found"))?;
        if manifest.size > platform::MAX_ATTACHMENT_BYTES {
            bail!("Attachment is too large to download (max 16 MiB)");
        }
        self.status = "Downloading attachment…".to_owned();
        let Some(bytes) = self.download_attachment_blob(&manifest)? else {
            return Ok(());
        };
        self.stage_downloaded_attachment(hash, name, &bytes)
    }

    fn download_dm_attachment(&mut self, hash: &str, name: &str) -> Result<()> {
        let meta = self
            .dm_blobs
            .values()
            .find(|blob| blob.hash.eq_ignore_ascii_case(hash))
            .cloned()
            .ok_or_else(|| anyhow!("Attachment metadata not found"))?;
        if meta.plain_size > platform::MAX_ATTACHMENT_BYTES {
            bail!("Attachment is too large to download (max 16 MiB)");
        }
        let max_encrypted = platform::MAX_ATTACHMENT_BYTES
            + ((platform::MAX_ATTACHMENT_BYTES / ATTACHMENT_PIECE_SIZE as u64) + 1) * 16;
        if meta.manifest.size > max_encrypted {
            bail!("Encrypted attachment is too large to download");
        }
        self.status = "Downloading encrypted attachment…".to_owned();
        let Some(encrypted) = self.download_attachment_blob(&meta.manifest)? else {
            return Ok(());
        };
        let plain_size = usize::try_from(meta.plain_size).context("attachment too large")?;
        let bytes = blob::decrypt_blob_bytes(&meta.manifest, &encrypted, &meta.key, plain_size)?;
        let name = if name.trim().is_empty() {
            meta.name.as_str()
        } else {
            name
        };
        self.stage_downloaded_attachment(hash, name, &bytes)
    }

    fn stage_downloaded_attachment(&mut self, hash: &str, name: &str, bytes: &[u8]) -> Result<()> {
        let hash = blob::normalize_hash_hex(hash, "attachment hash")?;
        let directory = self.data_dir.join("attachments");
        std::fs::create_dir_all(&directory)?;
        let path = directory.join(format!("{hash}.bin"));
        std::fs::write(&path, bytes)?;
        let name = if name.trim().is_empty() {
            "attachment".to_owned()
        } else {
            name.trim().to_owned()
        };
        platform::set_pending_attachment_save(name, path);
        self.status = format!(
            "Attachment downloaded ({}); choose a destination",
            attachment_size_label(bytes.len() as u64)
        );
        Ok(())
    }

    fn sync_active(&mut self) -> Result<()> {
        let room_id = self
            .active_room()
            .map(|room| room.pub_key.clone())
            .ok_or_else(|| anyhow!("Select a room first"))?;
        self.sync_room(&room_id)
    }

    fn sync_room(&mut self, room_id: &str) -> Result<()> {
        self.sync_room_with(room_id, 500, true)
    }

    fn sync_room_quiet(&mut self, room_id: &str, limit: usize) -> Result<()> {
        self.sync_room_with(room_id, limit, false)
    }

    fn sync_room_with(&mut self, room_id: &str, limit: usize, announce: bool) -> Result<()> {
        let node = self.node()?.clone();
        let room = self
            .config
            .rooms
            .iter()
            .find(|room| room.pub_key == room_id)
            .cloned()
            .ok_or_else(|| anyhow!("Unknown room"))?;
        if self.config.relays.is_empty() {
            if announce {
                self.status = "No relay configured".to_owned();
            }
            return Ok(());
        }
        if self.net_tx.is_some() {
            if !self.room_syncs_inflight.insert(room_id.to_owned()) {
                if announce {
                    self.status = "Sync already in progress".to_owned();
                }
                return Ok(());
            }
            let after = self.sync_cursors.get(room_id).copied().unwrap_or(0);
            let result = self.enqueue_net_job(
                NetScope::RoomSync {
                    room_id: room_id.to_owned(),
                    announce,
                },
                Vec::new(),
                vec![WantRoom {
                    room_pub: room.pub_key.clone(),
                    after,
                    limit,
                }],
                Vec::new(),
            );
            if let Err(error) = result {
                self.room_syncs_inflight.remove(room_id);
                bail!("Could not queue sync: {error:#}");
            }
            if announce {
                self.status = "Syncing…".to_owned();
            }
            return Ok(());
        }

        let after = self.sync_cursors.get(room_id).copied().unwrap_or(0);
        let proxy = self.proxy();
        let mut synced = 0usize;
        let mut reached = 0usize;
        let mut errors = Vec::new();
        let mut best_latency: Option<u64> = None;
        for relay in self.config.relays.clone() {
            let config = PoolExchangeConfig {
                offer: Vec::new(),
                want_rooms: vec![WantRoom {
                    room_pub: room.pub_key.clone(),
                    after,
                    limit,
                }],
                types: Vec::new(),
                proxy: proxy.clone(),
                timeout: Some(Duration::from_secs(30)),
            };
            let started = std::time::Instant::now();
            match self
                .runtime
                .block_on(pool_exchange(&relay, &node, config, TlsVerify::AcceptAny))
            {
                Ok(envelopes) => {
                    reached += 1;
                    synced += envelopes.len();
                    let ms = started.elapsed().as_millis() as u64;
                    best_latency = Some(best_latency.map_or(ms, |best| best.min(ms)));
                    match self.ingest_envelopes(&envelopes) {
                        Ok(()) => self.advance_sync_cursor(room_id, &envelopes),
                        Err(error) => errors.push(format!("apply failed: {error}")),
                    }
                }
                Err(error) => errors.push(format!("{relay}: {error}")),
            }
        }

        if let Some(ms) = best_latency {
            self.latency_ms = ms.min(i32::MAX as u64) as i32;
        }
        let mut committed = 0;
        if room.room_identity.is_some() {
            committed = self.commit_pending(&room)?;
            self.pool.build_membership(&room.pub_key).ok();
        }
        if reached == 0 {
            bail!("{}", errors.join("; "));
        }
        if announce {
            self.status = if errors.is_empty() {
                format!("Synced {synced} envelope(s); committed {committed}")
            } else {
                format!(
                    "Synced {synced} envelope(s); {reached} relay(s) reached; {} failed",
                    errors.len()
                )
            };
        }
        Ok(())
    }

    fn advance_sync_cursor(&mut self, room_id: &str, envelopes: &[Envelope]) {
        let mut highest = self.sync_cursors.get(room_id).copied().unwrap_or(0);
        for envelope in envelopes {
            if innermost(envelope).d.r.as_deref() != Some(room_id) {
                continue;
            }
            if let Some(tc) = envelope.d.tc {
                highest = highest.max(tc);
            }
        }
        if highest > 0 {
            self.sync_cursors.insert(room_id.to_owned(), highest);
        }
    }

    fn ingest_envelopes(&mut self, envelopes: &[Envelope]) -> Result<()> {
        if envelopes.is_empty() {
            return Ok(());
        }
        let refs: Vec<&Envelope> = envelopes.iter().collect();
        self.pool.put_batch(&refs)?;
        for envelope in envelopes {
            self.failed_messages.remove(&eid(envelope));
        }
        Ok(())
    }

    fn exchange(
        &mut self,
        offers: Vec<Envelope>,
        room_pub: &str,
        kind: PublishKind,
    ) -> Result<ExchangeDispatch> {
        let node = self.node()?.clone();
        if self.config.relays.is_empty() {
            bail!("No relay configured");
        }
        let after = self.sync_cursors.get(room_pub).copied().unwrap_or(0);
        self.advance_sync_cursor(room_pub, &offers);
        if self.net_tx.is_some() {
            self.enqueue_net_job(
                NetScope::Publish {
                    room_id: room_pub.to_owned(),
                    kind,
                },
                offers,
                vec![WantRoom {
                    room_pub: room_pub.to_owned(),
                    after,
                    limit: 500,
                }],
                Vec::new(),
            )?;
            return Ok(ExchangeDispatch::Queued);
        }
        let proxy = self.proxy();
        let mut reached = 0usize;
        let mut errors = Vec::new();
        for relay in self.config.relays.clone() {
            let config = PoolExchangeConfig {
                offer: offers.clone(),
                want_rooms: vec![WantRoom {
                    room_pub: room_pub.to_owned(),
                    after,
                    limit: 500,
                }],
                types: Vec::new(),
                proxy: proxy.clone(),
                timeout: Some(Duration::from_secs(30)),
            };
            match self
                .runtime
                .block_on(pool_exchange(&relay, &node, config, TlsVerify::AcceptAny))
            {
                Ok(envelopes) => {
                    reached += 1;
                    self.ingest_envelopes(&envelopes)?;
                    self.advance_sync_cursor(room_pub, &envelopes);
                }
                Err(error) => errors.push(format!("{relay}: {error}")),
            }
        }
        if reached == 0 {
            bail!("{}", errors.join("; "));
        }
        Ok(ExchangeDispatch::Synced)
    }

    fn committed_eids(&self, room_pub: &str) -> HashSet<String> {
        let mut ids = HashSet::new();
        for channel in [-2, -1, 0, 1] {
            if let Ok(entries) = self.pool.get_room_channel(room_pub, channel) {
                for entry in entries {
                    if depth(&entry.env) >= 2 {
                        ids.insert(eid(&entry.env));
                    }
                }
            }
        }
        ids
    }

    fn commit_pending(&mut self, room: &RoomConfig) -> Result<usize> {
        let Some(room_key) = room.room_identity.clone() else {
            return Ok(0);
        };
        let committed = self.committed_eids(&room.pub_key);
        let pending = self.pool.get_pending(
            &room.pub_key,
            &[
                "room.message",
                "room.blob",
                "room.join",
                "room.leave",
                "room.invite",
            ],
            100,
        )?;
        let mut seen = HashSet::new();
        let mut offers = Vec::new();
        let mut timestamp = now_ms();
        for entry in pending {
            let event_id = eid(&entry.env);
            if committed.contains(&event_id) || !seen.insert(event_id) {
                continue;
            }
            let inner_ts = innermost(&entry.env).d.ts;
            timestamp = timestamp.max(inner_ts).max(timestamp.saturating_add(1));
            let commit = wrap_commit((*entry.env).clone(), &room_key, timestamp)?;
            offers.push(commit);
        }
        if offers.is_empty() {
            return Ok(0);
        }
        let refs: Vec<&Envelope> = offers.iter().collect();
        self.pool.put_batch(&refs)?;
        let count = offers.len();
        self.exchange(offers, &room.pub_key, PublishKind::Commit { count })?;
        Ok(count)
    }

    fn handle_net_result(&mut self, result: NetResult) -> bool {
        let NetResult { scope, results } = result;
        if let Some(ms) = results
            .iter()
            .filter(|item| item.result.is_ok())
            .map(|item| item.latency_ms)
            .min()
        {
            self.latency_ms = ms.min(i32::MAX as u64) as i32;
        }
        let cursor_room = match &scope {
            NetScope::RoomSync { room_id, .. } | NetScope::Publish { room_id, .. } => {
                Some(room_id.clone())
            }
            NetScope::PrivateSync { .. } | NetScope::PrivatePublish => None,
        };
        let mut reached = 0usize;
        let mut fetched = 0usize;
        let mut errors = Vec::new();
        for relay_result in results {
            match relay_result.result {
                Ok(envelopes) => {
                    reached += 1;
                    fetched += envelopes.len();
                    if let Err(error) = self.ingest_envelopes(&envelopes) {
                        errors.push(format!("{}: apply failed: {error}", relay_result.relay));
                    } else if let Some(room_id) = &cursor_room {
                        self.advance_sync_cursor(room_id, &envelopes);
                    }
                }
                Err(error) => errors.push(format!("{}: {error}", relay_result.relay)),
            }
        }
        let succeeded = reached > 0;
        let error_text = errors.join("; ");
        match scope {
            NetScope::RoomSync { room_id, announce } => {
                self.room_syncs_inflight.remove(&room_id);
                if let Some(room) = self
                    .config
                    .rooms
                    .iter()
                    .find(|room| room.pub_key == room_id)
                    .cloned()
                {
                    if room.room_identity.is_some() {
                        if let Err(error) = self.commit_pending(&room) {
                            errors.push(format!("commit failed: {error:#}"));
                        }
                        self.pool.build_membership(&room.pub_key).ok();
                    }
                }
                if announce {
                    self.status = if succeeded {
                        format!("Synced {fetched} envelope(s)")
                    } else {
                        format!("Sync failed: {error_text}")
                    };
                }
            }
            NetScope::PrivatePublish => {
                if let Err(error) = self.refresh_dms() {
                    errors.push(format!("DM refresh failed: {error:#}"));
                }
                self.status = if succeeded {
                    "Private message sent".to_owned()
                } else {
                    format!("Private message saved locally: {error_text}")
                };
            }
            NetScope::PrivateSync { announce } => {
                self.private_sync_inflight = false;
                if let Err(error) = self.refresh_dms() {
                    errors.push(format!("DM refresh failed: {error:#}"));
                }
                if announce {
                    self.status = if succeeded {
                        format!("Synced {fetched} private event(s)")
                    } else {
                        format!("Private sync failed: {error_text}")
                    };
                }
            }
            NetScope::Publish { room_id, kind } => {
                let room = self
                    .config
                    .rooms
                    .iter()
                    .find(|room| room.pub_key == room_id)
                    .cloned();
                match kind {
                    PublishKind::Message { eid } => {
                        if succeeded {
                            self.failed_messages.remove(&eid);
                            self.status = "Message sent".to_owned();
                            if let Some(room) = &room {
                                if room.room_identity.is_some() {
                                    let _ = self.commit_pending(room);
                                }
                            }
                        } else {
                            self.failed_messages.insert(eid);
                            self.status = format!("Message saved locally: {error_text}");
                        }
                    }
                    PublishKind::RoomCreated => {
                        self.status = if succeeded {
                            "Room created and published".to_owned()
                        } else {
                            format!("Room saved locally; publish failed: {error_text}")
                        };
                    }
                    PublishKind::Join => {
                        self.status = if succeeded {
                            "Join request sent".to_owned()
                        } else {
                            format!("Join saved locally: {error_text}")
                        };
                    }
                    PublishKind::Rename => {
                        self.status = if succeeded {
                            "Room renamed".to_owned()
                        } else {
                            format!("Room renamed locally: {error_text}")
                        };
                    }
                    PublishKind::Leave => {
                        self.status = if succeeded {
                            "Left room".to_owned()
                        } else {
                            format!("Left room locally: {error_text}")
                        };
                    }
                    PublishKind::Reaction => {
                        self.status = if succeeded {
                            "Reaction added".to_owned()
                        } else {
                            format!("Reaction saved locally: {error_text}")
                        };
                    }
                    PublishKind::Edit => {
                        self.status = if succeeded {
                            "Message edited".to_owned()
                        } else {
                            format!("Message edited locally: {error_text}")
                        };
                    }
                    PublishKind::Delete => {
                        self.status = if succeeded {
                            "Message deleted".to_owned()
                        } else {
                            format!("Message deleted locally: {error_text}")
                        };
                    }
                    PublishKind::Flag { category } => {
                        self.status = if succeeded {
                            format!("Message flagged as {category}")
                        } else {
                            format!("Message flagged locally: {error_text}")
                        };
                    }
                    PublishKind::Commit { count } => {
                        if succeeded {
                            self.status = format!("Committed {count} pending event(s)");
                        } else {
                            self.status = format!("Commit failed: {error_text}");
                        }
                        if succeeded {
                            if let Some(room) = &room {
                                self.pool.build_membership(&room.pub_key).ok();
                            }
                        }
                    }
                    PublishKind::Other => {
                        if !succeeded && !error_text.is_empty() {
                            self.status = format!("Publish failed: {error_text}");
                        }
                    }
                }
            }
        }
        true
    }

    fn emit_snapshot(&mut self) {
        let Some(updates) = self.updates.clone() else {
            return;
        };
        let snapshot = self.snapshot();
        let _ = updates.send(snapshot);
    }

    fn snapshot(&mut self) -> Snapshot {
        self.revision = self.revision.wrapping_add(1);
        let revision = self.revision;
        let node_pub = self
            .config
            .identity
            .as_ref()
            .map(|node| node.sig.pub_key.clone());
        let active = self.active_room().cloned();
        let blocked: HashSet<String> = self
            .pool
            .get_blocklist()
            .map(|entries| entries.into_iter().map(|entry| entry.0).collect())
            .unwrap_or_default();
        let search = self.search.clone();
        let read_marks = self.config.read_marks.clone();
        let room_configs = self.config.rooms.clone();
        let active_id = active.as_ref().map(|room| room.pub_key.as_str());
        let active_dm = self.active_dm.clone();
        let active_key = active_dm.clone().unwrap_or_else(|| {
            active
                .as_ref()
                .map(|room| room.pub_key.clone())
                .unwrap_or_default()
        });

        let rooms = room_configs
            .iter()
            .filter(|room| search.is_empty() || room.name.to_lowercase().contains(&search))
            .map(|room| {
                let is_active = active_id == Some(room.pub_key.as_str());
                let mark = read_marks.get(&room.pub_key).copied().unwrap_or(0);
                let summary = self.room_summary(&room.pub_key, &blocked, node_pub.as_deref(), mark);
                RoomView {
                    room_id: room.pub_key.clone(),
                    display_name: room.name.clone(),
                    initial: initial(&room.name),
                    selected: is_active && active_dm.is_none(),
                    has_key: room.room_identity.is_some(),
                    preview: summary.preview,
                    time_label: summary.time_label,
                    latest_ts: summary.latest_ts,
                    unread: if is_active { 0 } else { summary.unread },
                    member_count: 0,
                }
            })
            .collect();

        let mut dm_rows: Vec<DmRowView> = self
            .config
            .dm_contacts
            .iter()
            .map(|contact| {
                let thread = self.dm_threads.get(&contact.sig_pub);
                let selected = active_dm.as_deref() == Some(contact.sig_pub.as_str());
                DmRowView {
                    peer_id: contact.sig_pub.clone(),
                    display_name: contact.name.clone(),
                    initial: initial(&contact.name),
                    preview: thread
                        .map(|thread| thread.preview.clone())
                        .unwrap_or_default(),
                    time_label: thread
                        .map(|thread| thread.time_label.clone())
                        .unwrap_or_default(),
                    latest_ts: thread.map(|thread| thread.latest_ts).unwrap_or(0),
                    unread: if selected {
                        0
                    } else {
                        thread.map(|thread| thread.unread).unwrap_or(0)
                    },
                    selected,
                }
            })
            .collect();
        dm_rows.sort_by(|a, b| {
            let a_ts = self
                .dm_threads
                .get(&a.peer_id)
                .map(|thread| thread.latest_ts)
                .unwrap_or(0);
            let b_ts = self
                .dm_threads
                .get(&b.peer_id)
                .map(|thread| thread.latest_ts)
                .unwrap_or(0);
            b_ts.cmp(&a_ts)
                .then_with(|| a.display_name.cmp(&b.display_name))
        });
        let (active_dm_name, active_dm_initial, active_dm_key) = active_dm
            .as_deref()
            .map(|peer| {
                let name = self
                    .config
                    .dm_contacts
                    .iter()
                    .find(|contact| contact.sig_pub == peer)
                    .map(|contact| contact.name.clone())
                    .unwrap_or_else(|| short_key(peer));
                (name.clone(), initial(&name), short_key(peer))
            })
            .unwrap_or_default();

        let mut messages: Vec<MessageView> = Vec::new();
        let mut members_label = String::new();
        let mut active_room = String::new();
        let mut active_room_id = String::new();
        let mut room_key = String::new();
        let mut room_initial = "?".to_owned();
        let mut room_has_key = false;
        if let Some(room) = active {
            active_room = room.name.clone();
            active_room_id = room.pub_key.clone();
            room_key = short_key(&room.pub_key);
            room_initial = initial(&room.name);
            room_has_key = room.room_identity.is_some();
            if let Ok(membership) = self.pool.build_membership(&room.pub_key) {
                members_label = format!(
                    "{} member{}",
                    membership.members.len(),
                    if membership.members.len() == 1 {
                        ""
                    } else {
                        "s"
                    }
                );
            }
            if active_dm.is_none() {
                messages = self.room_messages(&room.pub_key, &blocked, node_pub.as_deref());
            }
        }
        if let Some(peer) = active_dm.as_deref() {
            messages = self.dm_message_views(peer, node_pub.as_deref(), &active_dm_name);
        }

        let identity_initial = node_pub
            .as_deref()
            .map(initial)
            .unwrap_or_else(|| "?".to_owned());
        let network_label = match self.config.relays.len() {
            0 => "No relays".to_owned(),
            1 => "1 relay".to_owned(),
            count => format!("{count} relays"),
        };
        let (host_running, host_address, host_connections) = if let Some(host) = &self.host {
            (
                true,
                format!("{}://0.0.0.0:{}", host.proto, host.port),
                host.metrics
                    .active
                    .load(std::sync::atomic::Ordering::Relaxed) as i32,
            )
        } else {
            (
                false,
                self.config
                    .host
                    .as_ref()
                    .map(|host| format!("{}://0.0.0.0:{}", host.proto, host.port))
                    .unwrap_or_default(),
                0,
            )
        };
        let blocked_views = self
            .pool
            .get_blocklist()
            .map(|entries| {
                entries
                    .into_iter()
                    .map(|(node_pub, kind, reason, _)| BlockedView {
                        short: short_key(&node_pub),
                        node_pub,
                        kind,
                        reason: reason.unwrap_or_default(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        Snapshot {
            revision,
            active_key,
            has_identity: self.config.identity.is_some(),
            identity_label: node_pub
                .as_deref()
                .map(|value| short_key(value))
                .unwrap_or_else(|| "No identity".to_owned()),
            identity_initial,
            identity_sig_pub: self
                .config
                .identity
                .as_ref()
                .map(|node| node.sig.pub_key.clone())
                .unwrap_or_default(),
            identity_enc_pub: self
                .config
                .identity
                .as_ref()
                .map(|node| node.enc.pub_key.clone())
                .unwrap_or_default(),
            status: if self.status == "Ready" {
                String::new()
            } else {
                self.status.clone()
            },
            network_label,
            active_room,
            active_room_id,
            room_key,
            room_initial,
            room_has_key,
            members_label,
            rtl: self.config.rtl,
            notifications_enabled: self.config.notifications,
            notify_sender: self.config.notify_sender,
            notify_preview: self.config.notify_preview,
            latency_ms: self.latency_ms,
            theme: self.config.theme.clone(),
            chat_pattern: self.config.chat_pattern.clone(),
            animations: self.config.animations,
            warming: false,
            export_text: self.export_text.clone(),
            export_kind: self.export_kind.clone(),
            relays: self
                .config
                .relays
                .iter()
                .map(|url| RelayView { url: url.clone() })
                .collect(),
            blocked: blocked_views,
            socks5: self.config.socks5.clone().unwrap_or_default(),
            dm_rows,
            active_dm: active_dm.unwrap_or_default(),
            active_dm_name,
            active_dm_initial,
            active_dm_key,
            host_running,
            host_auto_start: self
                .config
                .host
                .as_ref()
                .map(|host| host.auto_start)
                .unwrap_or(false),
            host_address,
            host_connections,
            host_port: self
                .host
                .as_ref()
                .map(|host| host.port.to_string())
                .or_else(|| self.config.host.as_ref().map(|host| host.port.to_string()))
                .unwrap_or_else(|| "17701".to_owned()),
            locked: self.locked,
            lock_mode: self.lock_mode.clone(),
            lock_error: self.lock_error.clone(),
            vault_auto: self.vault_auto,
            rooms,
            messages,
        }
    }
}

pub fn run(data_dir: PathBuf, commands: Receiver<Command>, updates: Sender<Snapshot>) {
    let mut engine = match Engine::load(data_dir, Some(&updates)) {
        Ok(engine) => engine,
        Err(error) => {
            let mut snapshot = Snapshot::default();
            snapshot.status = format!("Startup failed: {error:#}");
            let _ = updates.send(snapshot);
            return;
        }
    };
    engine.updates = Some(updates.clone());

    let (events_tx, events_rx) = mpsc::channel::<EngineEvent>();
    let command_events = events_tx.clone();
    let _ = std::thread::Builder::new()
        .name("toloo-command-forward".to_owned())
        .spawn(move || {
            while let Ok(command) = commands.recv() {
                if command_events.send(EngineEvent::Command(command)).is_err() {
                    return;
                }
            }
            let _ = command_events.send(EngineEvent::Shutdown);
        });
    let (net_tx, net_rx) = mpsc::channel::<NetJob>();
    let net_events = events_tx.clone();
    let _ = std::thread::Builder::new()
        .name("toloo-net-worker".to_owned())
        .spawn(move || run_net_worker(net_rx, net_events));
    drop(events_tx);
    engine.net_tx = Some(net_tx);
    let _ = updates.send(engine.snapshot());

    loop {
        match events_rx.recv_timeout(SYNC_INTERVAL) {
            Ok(EngineEvent::Command(command)) => {
                if let Err(error) = engine.handle(command) {
                    if !engine.locked {
                        engine.status = format!("Error: {error:#}");
                    }
                }
                let _ = updates.send(engine.snapshot());
            }
            Ok(EngineEvent::Net(result)) => {
                engine.handle_net_result(result);
                let _ = updates.send(engine.snapshot());
            }
            Ok(EngineEvent::Shutdown) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                let mut changed = false;
                if !engine.locked
                    && engine.config.identity.is_some()
                    && !engine.config.relays.is_empty()
                {
                    if let Some(room_id) = engine.active_room().map(|room| room.pub_key.clone()) {
                        if let Err(error) = engine.sync_room_quiet(&room_id, 500) {
                            engine.status = format!("Sync error: {error:#}");
                        }
                    }
                }
                if !engine.locked
                    && engine.config.identity.is_some()
                    && engine.active_dm.is_some()
                    && !engine.config.relays.is_empty()
                {
                    if let Err(error) = engine.sync_dms_with(false) {
                        eprintln!("[toloo] direct-message sync failed: {error:#}");
                    }
                    changed = true;
                }
                if !engine.locked
                    && engine.config.identity.is_some()
                    && !engine.config.relays.is_empty()
                    && engine.last_background_sync.elapsed() >= BACKGROUND_SYNC_INTERVAL
                {
                    let background: Vec<String> = engine
                        .config
                        .rooms
                        .iter()
                        .filter(|room| Some(&room.pub_key) != engine.config.active.as_ref())
                        .map(|room| room.pub_key.clone())
                        .collect();
                    if !background.is_empty() {
                        let index = engine.background_sync_index % background.len();
                        let room_id = background[index].clone();
                        engine.background_sync_index = engine.background_sync_index.wrapping_add(1);
                        if let Err(error) = engine.sync_room_quiet(&room_id, 200) {
                            eprintln!("[toloo] background sync failed: {error:#}");
                        }
                        changed = true;
                    }
                    if engine.active_dm.is_none() && !engine.config.dm_contacts.is_empty() {
                        if let Err(error) = engine.sync_dms_with(false) {
                            eprintln!("[toloo] background DM sync failed: {error:#}");
                        }
                        changed = true;
                    }
                    engine.last_background_sync = Instant::now();
                }
                if !engine.locked
                    && engine.config.identity.is_some()
                    && engine.last_prune.elapsed() >= RETENTION_INTERVAL
                {
                    engine.configure_room_retention();
                    changed = true;
                }
                if changed {
                    let _ = updates.send(engine.snapshot());
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn initial(value: &str) -> String {
    value
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".to_owned())
}

fn preview_text(value: &str) -> String {
    let mut result: String = value.chars().take(44).collect();
    if value.chars().count() > 44 {
        result.push('…');
    }
    result
}

fn message_body(inner: &Envelope) -> String {
    inner
        .d
        .c
        .as_ref()
        .and_then(|content| content.get("body"))
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_owned()
}

fn dm_blob_meta(content: &serde_json::Value) -> Option<DmBlobMeta> {
    let manifest = BlobManifest {
        hash: content.get("hash")?.as_str()?.to_owned(),
        size: content.get("size")?.as_u64()?,
        piece_size: content.get("piece_size")?.as_u64()?,
        pieces: content
            .get("pieces")?
            .as_array()?
            .iter()
            .map(|piece| piece.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()?,
    };
    manifest.validate().ok()?;
    let plain_size = content.get("plain_size")?.as_u64()?;
    if plain_size == 0 {
        return None;
    }
    let key: [u8; 32] = base64url::decode(content.get("blob_key")?.as_str()?)
        .ok()?
        .try_into()
        .ok()?;
    Some(DmBlobMeta {
        hash: manifest.hash.clone(),
        name: content
            .get("name")
            .and_then(|value| value.as_str())
            .unwrap_or("attachment")
            .to_owned(),
        mime: content
            .get("mime")
            .and_then(|value| value.as_str())
            .unwrap_or("application/octet-stream")
            .to_owned(),
        plain_size,
        manifest,
        key,
    })
}

fn room_blob_manifest(inner: &Envelope) -> Option<BlobManifest> {
    let content = inner.d.c.as_ref()?;
    let manifest = BlobManifest {
        hash: content.get("hash")?.as_str()?.to_owned(),
        size: content.get("size")?.as_u64()?,
        piece_size: content.get("piece_size")?.as_u64()?,
        pieces: content
            .get("pieces")?
            .as_array()?
            .iter()
            .map(|piece| piece.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()?,
    };
    manifest.validate().ok()?;
    Some(manifest)
}

fn room_blob_meta(inner: &Envelope) -> Option<(String, String, String, u64)> {
    let content = inner.d.c.as_ref()?;
    let manifest = room_blob_manifest(inner)?;
    let name = content
        .get("name")
        .and_then(|value| value.as_str())
        .unwrap_or("attachment")
        .to_owned();
    let mime = content
        .get("mime")
        .and_then(|value| value.as_str())
        .unwrap_or("application/octet-stream")
        .to_owned();
    Some((manifest.hash, name, mime, manifest.size))
}

fn read_attachment_file(
    name: &str,
    mime: &str,
    path: &std::path::Path,
    temporary: bool,
) -> Result<(String, String, Vec<u8>)> {
    let size = std::fs::metadata(path)
        .with_context(|| format!("reading {}", path.display()))?
        .len();
    if size == 0 {
        bail!("Attachment is empty");
    }
    if size > platform::MAX_ATTACHMENT_BYTES {
        bail!("Attachment is too large (max 16 MiB)");
    }
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    if temporary {
        std::fs::remove_file(path).ok();
    }
    let name: String = name.trim().chars().take(256).collect();
    let name = if name.is_empty() {
        "attachment".to_owned()
    } else {
        name
    };
    let mime: String = mime.trim().chars().take(128).collect();
    let mime = if mime.is_empty() {
        "application/octet-stream".to_owned()
    } else {
        mime
    };
    Ok((name, mime, bytes))
}

fn attachment_size_label(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn message_key(author: &str, timestamp: u64, body: &str) -> String {
    format!("{author}\u{1f}{timestamp}\u{1f}{body}")
}

fn short_key(value: &str) -> String {
    if value.len() <= 14 {
        value.to_owned()
    } else {
        format!("{}…{}", &value[..8], &value[value.len() - 4..])
    }
}

fn clock(timestamp: u64) -> String {
    let seconds = (timestamp / 1000) % 86_400;
    format!("{:02}:{:02} UTC", seconds / 3_600, (seconds % 3_600) / 60)
}

fn clock_short(timestamp: u64) -> String {
    let seconds = (timestamp / 1000) % 86_400;
    format!("{:02}:{:02}", seconds / 3_600, (seconds % 3_600) / 60)
}

fn day_label(timestamp: u64) -> String {
    let days = (timestamp / 86_400_000) as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = year + if month <= 2 { 1 } else { 0 };
    format!("{year:04}-{month:02}-{day:02}")
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn wait_until_after(timestamp: u64) {
    while now_ms() <= timestamp {
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn private_cipher_from_value(value: &serde_json::Value) -> Result<PrivateCiphertextV2> {
    Ok(PrivateCiphertextV2 {
        from: value
            .get("from")
            .and_then(|value| value.as_str())
            .context("missing cipher.from")?
            .to_owned(),
        salt: value
            .get("salt")
            .and_then(|value| value.as_str())
            .context("missing cipher.salt")?
            .to_owned(),
        encrypted: value
            .get("encrypted")
            .and_then(|value| value.as_str())
            .context("missing cipher.encrypted")?
            .to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_ID: AtomicU64 = AtomicU64::new(0);

    fn temp_engine() -> (Engine, PathBuf) {
        let id = TEST_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "toloo-app-test-{}-{}-{id}",
            std::process::id(),
            now_ms()
        ));
        let mut engine = Engine::load(dir.clone(), None).expect("engine load");
        engine.passphrase = Some("test passphrase".to_owned());
        engine.vault_auto = false;
        (engine, dir)
    }

    #[test]
    fn stores_and_clears_socks5_proxy() {
        let (mut engine, dir) = temp_engine();
        engine
            .handle(Command::SetSocks5("127.0.0.1:9050".to_owned()))
            .unwrap();
        assert_eq!(engine.snapshot().socks5, "socks5://127.0.0.1:9050");
        assert!(engine
            .handle(Command::SetSocks5("bad/proxy".to_owned()))
            .is_err());
        engine.handle(Command::SetSocks5(String::new())).unwrap();
        assert!(engine.snapshot().socks5.is_empty());

        drop(engine);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn classifies_owned_public_and_private_rooms() {
        let (mut engine, dir) = temp_engine();
        engine.handle(Command::CreateIdentity).unwrap();
        let node = engine.node().unwrap().clone();
        let (public_pub, public_seed) = ed25519_generate();
        let public_room = LocalRoom {
            sig: Keypair {
                pub_key: base64url::encode(&public_pub),
                priv_key: base64url::encode(&public_seed),
            },
        };
        let (_, public_create) = make_room_create(
            &node,
            &public_room,
            Some("Public"),
            Some(json!([{"t": "join", "allow": "*"}])),
        )
        .unwrap();
        let public = RoomConfig {
            pub_key: public_room.sig.pub_key.clone(),
            name: "Public".to_owned(),
            room_identity: None,
            room_create: Some(public_create),
        };
        assert_eq!(room_class_for(&public), RoomClass::Public);

        let (_, private_create) =
            make_room_create(&node, &public_room, Some("Private"), None).unwrap();
        let private = RoomConfig {
            room_create: Some(private_create),
            ..public.clone()
        };
        assert_eq!(room_class_for(&private), RoomClass::Private);

        let owned = RoomConfig {
            room_identity: Some(public_room),
            room_create: None,
            ..public
        };
        assert_eq!(room_class_for(&owned), RoomClass::Personal);

        drop(engine);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn native_dm_round_trip_with_ack_and_auto_contact() {
        let (mut alice, alice_dir) = temp_engine();
        alice.handle(Command::CreateIdentity).unwrap();
        let alice_node = alice.node().unwrap().clone();
        let (mut bob, bob_dir) = temp_engine();
        bob.handle(Command::CreateIdentity).unwrap();
        let bob_node = bob.node().unwrap().clone();

        alice
            .add_dm_contact(&bob_node.sig.pub_key, &bob_node.enc.pub_key, "Bob")
            .unwrap();
        alice.send_dm("secret").unwrap();
        assert_eq!(alice.snapshot().active_dm, bob_node.sig.pub_key);

        let outgoing = alice
            .pool
            .get_private(&alice_node.sig.pub_key)
            .unwrap()
            .into_iter()
            .find(|entry| depth(&entry.env) == 1 && innermost(&entry.env).d.t == "private.message")
            .expect("outgoing private message")
            .env
            .clone();
        bob.pool.put(&outgoing).unwrap();
        bob.refresh_dms().unwrap();
        let bob_thread = bob
            .dm_threads
            .get(&alice_node.sig.pub_key)
            .expect("received thread");
        assert_eq!(bob_thread.messages[0].body, "secret");
        assert_eq!(bob_thread.unread, 1);
        assert!(bob
            .config
            .dm_contacts
            .iter()
            .any(|contact| contact.sig_pub == alice_node.sig.pub_key));
        bob.select_dm(&alice_node.sig.pub_key).unwrap();
        assert_eq!(
            bob.dm_threads.get(&alice_node.sig.pub_key).unwrap().unread,
            0
        );

        let ack = bob
            .pool
            .get_private(&bob_node.sig.pub_key)
            .unwrap()
            .into_iter()
            .find(|entry| depth(&entry.env) == 2 && innermost(&entry.env).d.t == "private.message")
            .expect("private ack")
            .env
            .clone();
        alice.pool.put(&ack).unwrap();
        alice.refresh_dms().unwrap();
        let delivered = alice
            .dm_threads
            .get(&bob_node.sig.pub_key)
            .expect("sent thread");
        assert_eq!(delivered.messages[0].depth, 2);

        let snapshot = alice.snapshot();
        assert_eq!(snapshot.messages.len(), 1);
        assert_eq!(snapshot.messages[0].body, "secret");
        assert_eq!(snapshot.messages[0].status, "delivered");
        assert!(snapshot
            .dm_rows
            .iter()
            .any(|row| row.peer_id == bob_node.sig.pub_key));

        drop(alice);
        drop(bob);
        let _ = std::fs::remove_dir_all(alice_dir);
        let _ = std::fs::remove_dir_all(bob_dir);
    }

    #[test]
    fn snapshot_reuses_room_windows_and_refreshes_after_new_messages() {
        let (mut engine, dir) = temp_engine();
        engine.handle(Command::CreateIdentity).unwrap();
        engine
            .handle(Command::CreateRoom("Cache".to_owned()))
            .unwrap();
        let room_id = engine.config.rooms[0].pub_key.clone();
        engine
            .handle(Command::SendMessage("one".to_owned()))
            .unwrap();

        let first = engine.snapshot();
        assert_eq!(first.messages.len(), 1);
        let version = engine.pool.room_version(&room_id);
        let window = engine.room_windows.get(&room_id).expect("cached window");
        assert_eq!(window.version, version);
        assert_eq!(
            engine.room_summaries.get(&room_id).unwrap().version,
            version
        );
        let last_used = window.last_used;

        let second = engine.snapshot();
        assert_eq!(second.messages.len(), 1);
        let window = engine.room_windows.get(&room_id).expect("cached window");
        assert_eq!(window.version, version);
        assert!(window.last_used > last_used);

        engine
            .handle(Command::SendMessage("two".to_owned()))
            .unwrap();
        let third = engine.snapshot();
        assert_eq!(third.messages.len(), 2);
        let window = engine.room_windows.get(&room_id).expect("cached window");
        assert!(window.version > version);
        assert_eq!(window.messages.len(), 2);

        drop(engine);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn sync_cursor_advances_only_for_room_commits() {
        let (mut engine, dir) = temp_engine();
        engine.handle(Command::CreateIdentity).unwrap();
        engine.handle(Command::CreateRoom("A".to_owned())).unwrap();
        engine.handle(Command::CreateRoom("B".to_owned())).unwrap();
        let room_a = engine.config.rooms[0].clone();
        let room_b = engine.config.rooms[1].clone();
        let node = engine.node().unwrap().clone();

        let future = now_ms() + 10_000;
        let draft_a = make_room_message(&node, &room_a.pub_key, 1, "a", vec![]).unwrap();
        let commit_a =
            wrap_commit(draft_a, room_a.room_identity.as_ref().unwrap(), future).unwrap();
        let draft_b = make_room_message(&node, &room_b.pub_key, 1, "b", vec![]).unwrap();
        let commit_b =
            wrap_commit(draft_b, room_b.room_identity.as_ref().unwrap(), future + 1).unwrap();

        engine.advance_sync_cursor(&room_a.pub_key, &[commit_b, commit_a]);
        assert_eq!(engine.sync_cursors.get(&room_a.pub_key), Some(&future));

        let uncommitted =
            make_room_message(&node, &room_a.pub_key, 1, "uncommitted", vec![]).unwrap();
        engine.advance_sync_cursor(&room_a.pub_key, &[uncommitted]);
        assert_eq!(engine.sync_cursors.get(&room_a.pub_key), Some(&future));

        let newer = make_room_message(&node, &room_a.pub_key, 1, "newer", vec![]).unwrap();
        let newer_commit =
            wrap_commit(newer, room_a.room_identity.as_ref().unwrap(), future + 2).unwrap();
        engine.advance_sync_cursor(&room_a.pub_key, &[newer_commit]);
        assert_eq!(
            engine.sync_cursors.get(&room_a.pub_key).copied(),
            Some(future + 2)
        );

        drop(engine);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn creates_identity_room_and_committed_message_locally() {
        let (mut engine, dir) = temp_engine();
        engine.handle(Command::CreateIdentity).unwrap();
        assert!(engine.config.identity.is_some());

        engine
            .handle(Command::CreateRoom("Test room".to_owned()))
            .unwrap();
        let snapshot = engine.snapshot();
        assert_eq!(snapshot.rooms.len(), 1);
        assert!(snapshot.rooms[0].has_key);
        assert_eq!(snapshot.active_room, "Test room");
        assert!(snapshot.identity_label.contains('…'));
        let room_id = engine.config.rooms[0].pub_key.clone();
        assert!(engine.pool.has_room_class(&room_id));
        assert_eq!(
            engine.pool.get_room_class(&room_id).unwrap(),
            RoomClass::Personal
        );

        engine
            .handle(Command::SendMessage("hello native".to_owned()))
            .unwrap();
        let snapshot = engine.snapshot();
        assert_eq!(snapshot.messages.len(), 1);
        assert_eq!(snapshot.messages[0].body, "hello native");
        assert!(snapshot.messages[0].mine);
        assert!(snapshot.messages[0].committed);
        assert!(dir.join("config.vault.json").exists());
        assert!(!dir.join("config.json").exists());

        drop(engine);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unread_counts_only_incoming_messages() {
        let (mut engine, dir) = temp_engine();
        engine.handle(Command::CreateIdentity).unwrap();
        engine
            .handle(Command::CreateRoom("Alpha".to_owned()))
            .unwrap();
        let room_a = engine.config.rooms[0].pub_key.clone();
        engine
            .handle(Command::CreateRoom("Beta".to_owned()))
            .unwrap();
        let room_b = engine.config.rooms[1].pub_key.clone();

        engine
            .handle(Command::SendMessage("my own message".to_owned()))
            .unwrap();
        engine.handle(Command::SelectRoom(room_a)).unwrap();
        let unread = |engine: &mut Engine| {
            engine
                .snapshot()
                .rooms
                .iter()
                .find(|room| room.room_id == room_b)
                .map(|room| room.unread)
                .unwrap_or(-1)
        };
        assert_eq!(unread(&mut engine), 0);

        let room_identity = engine.config.rooms[1]
            .room_identity
            .clone()
            .expect("room identity");
        let (sig_pub, sig_seed) = ed25519_generate();
        let (enc_pub, enc_priv) = x25519_generate();
        let peer = LocalNode {
            sig: Keypair {
                pub_key: base64url::encode(&sig_pub),
                priv_key: base64url::encode(&sig_seed),
            },
            enc: Keypair {
                pub_key: base64url::encode(&enc_pub),
                priv_key: base64url::encode(&enc_priv),
            },
        };
        let draft = make_room_message(&peer, &room_b, 1, "hello from a peer", vec![]).unwrap();
        let commit = wrap_commit(draft, &room_identity, now_ms() + 1000).unwrap();
        engine.pool.put(&commit).unwrap();
        assert_eq!(unread(&mut engine), 1);

        drop(engine);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restores_identity_from_seeds() {
        let (mut engine, dir) = temp_engine();
        engine.handle(Command::CreateIdentity).unwrap();
        let identity = engine.config.identity.clone().unwrap();

        let (mut restored, restored_dir) = temp_engine();
        restored
            .handle(Command::RestoreIdentity {
                sig_seed: identity.sig.priv_key.clone(),
                enc_priv: identity.enc.priv_key.clone(),
            })
            .unwrap();
        assert_eq!(
            restored.config.identity.as_ref().unwrap().sig.pub_key,
            identity.sig.pub_key
        );
        assert_eq!(
            restored.config.identity.as_ref().unwrap().enc.pub_key,
            identity.enc.pub_key
        );

        drop(engine);
        drop(restored);
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(restored_dir);
    }

    #[test]
    fn syncs_via_configured_relay() {
        let Ok(relay) = std::env::var("TOLOO_TEST_RELAY") else {
            return;
        };
        let (mut engine, dir) = temp_engine();
        engine.handle(Command::CreateIdentity).unwrap();
        engine.handle(Command::AddRelay(relay)).unwrap();
        engine
            .handle(Command::CreateRoom("Relay room".to_owned()))
            .unwrap();
        assert!(
            !engine.status.starts_with("Room saved locally"),
            "publish failed: {}",
            engine.status
        );
        engine.handle(Command::Sync).unwrap();
        assert!(
            !engine.status.starts_with("Sync error"),
            "sync failed: {}",
            engine.status
        );
        drop(engine);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rejects_invalid_room_key() {
        let (mut engine, dir) = temp_engine();
        engine.handle(Command::CreateIdentity).unwrap();
        assert!(engine
            .handle(Command::JoinRoom("not-a-real-room".to_owned()))
            .is_err());
        drop(engine);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn renames_and_leaves_rooms() {
        let (mut engine, dir) = temp_engine();
        engine.handle(Command::CreateIdentity).unwrap();
        engine
            .handle(Command::CreateRoom("Old name".to_owned()))
            .unwrap();
        let room_id = engine.snapshot().active_room_id;
        engine
            .handle(Command::RenameRoom {
                room_id: room_id.clone(),
                name: "New name".to_owned(),
            })
            .unwrap();
        let snapshot = engine.snapshot();
        assert_eq!(snapshot.rooms[0].display_name, "New name");
        assert_eq!(snapshot.active_room, "New name");

        engine.handle(Command::LeaveRoom(room_id)).unwrap();
        let snapshot = engine.snapshot();
        assert!(snapshot.rooms.is_empty());
        assert!(snapshot.active_room_id.is_empty());

        drop(engine);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn exports_and_imports_discovery() {
        let (mut source, source_dir) = temp_engine();
        source.handle(Command::CreateIdentity).unwrap();
        source
            .handle(Command::CreateRoom("Imported room".to_owned()))
            .unwrap();
        source
            .handle(Command::SendMessage("imported hello".to_owned()))
            .unwrap();
        let room_id = source.snapshot().active_room_id;
        source
            .handle(Command::ExportInvite(room_id.clone()))
            .unwrap();
        let invite = source.export_text.clone();
        assert!(invite.starts_with("toloo://"));
        source.handle(Command::ExportMessages(room_id)).unwrap();
        assert!(!source.export_text.is_empty());

        let (mut target, target_dir) = temp_engine();
        target.handle(Command::ImportDiscovery(invite)).unwrap();
        let snapshot = target.snapshot();
        assert_eq!(snapshot.rooms.len(), 1);
        assert_eq!(snapshot.rooms[0].display_name, "Imported room");

        drop(source);
        drop(target);
        let _ = std::fs::remove_dir_all(source_dir);
        let _ = std::fs::remove_dir_all(target_dir);
    }

    #[test]
    fn deletes_messages_and_blocks_authors() {
        let (mut engine, dir) = temp_engine();
        engine.handle(Command::CreateIdentity).unwrap();
        engine
            .handle(Command::CreateRoom("Chat".to_owned()))
            .unwrap();
        engine
            .handle(Command::SendMessage("to be deleted".to_owned()))
            .unwrap();
        let snapshot = engine.snapshot();
        let room_id = snapshot.active_room_id.clone();
        let target = snapshot.messages[0].eid.clone();
        let author = snapshot.messages[0].author_id.clone();
        assert_eq!(snapshot.messages.len(), 1);

        engine
            .handle(Command::DeleteMessage { room_id, target })
            .unwrap();
        assert!(engine.snapshot().messages.is_empty());

        engine
            .handle(Command::SendMessage("visible".to_owned()))
            .unwrap();
        assert_eq!(engine.snapshot().messages.len(), 1);
        engine
            .handle(Command::BlockNode {
                node_pub: author,
                kind: "block".to_owned(),
                reason: "test".to_owned(),
            })
            .unwrap();
        let snapshot = engine.snapshot();
        assert!(snapshot.messages.is_empty());
        assert_eq!(snapshot.blocked.len(), 1);
        engine
            .handle(Command::UnblockNode(snapshot.blocked[0].node_pub.clone()))
            .unwrap();
        assert_eq!(engine.snapshot().messages.len(), 1);

        drop(engine);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reacts_to_and_edits_messages() {
        let (mut engine, dir) = temp_engine();
        engine.handle(Command::CreateIdentity).unwrap();
        engine
            .handle(Command::CreateRoom("Chat".to_owned()))
            .unwrap();
        engine
            .handle(Command::SendMessage("original".to_owned()))
            .unwrap();
        let snapshot = engine.snapshot();
        let room_id = snapshot.active_room_id.clone();
        let target = snapshot.messages[0].eid.clone();

        engine
            .handle(Command::ReactMessage {
                room_id: room_id.clone(),
                target: target.clone(),
                emoji: "👍".to_owned(),
            })
            .unwrap();
        engine
            .handle(Command::EditMessage {
                room_id,
                target,
                body: "edited text".to_owned(),
            })
            .unwrap();

        let snapshot = engine.snapshot();
        let message = snapshot
            .messages
            .iter()
            .find(|message| message.body == "edited text")
            .expect("edited message");
        assert!(message.edited);
        assert!(message.committed);
        assert_eq!(message.reactions.len(), 1);
        assert_eq!(message.reactions[0].emoji, "👍");
        assert_eq!(message.reactions[0].count, 1);
        assert!(message.reactions[0].mine);
        assert!(snapshot.revision > 0);

        drop(engine);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn async_publish_tracks_success_and_failure() {
        let (mut engine, dir) = temp_engine();
        engine.handle(Command::CreateIdentity).unwrap();
        engine
            .handle(Command::CreateRoom("Async".to_owned()))
            .unwrap();
        engine
            .handle(Command::AddRelay("ws://127.0.0.1:9".to_owned()))
            .unwrap();
        let (net_tx, net_rx) = mpsc::channel();
        engine.net_tx = Some(net_tx);

        engine
            .handle(Command::SendMessage("async success".to_owned()))
            .unwrap();
        let job = net_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("publish job");
        assert!(matches!(
            job.scope,
            NetScope::Publish {
                kind: PublishKind::Message { .. },
                ..
            }
        ));
        engine.handle_net_result(NetResult {
            scope: job.scope,
            results: vec![NetRelayResult {
                relay: "test".to_owned(),
                latency_ms: 12,
                result: Ok(Vec::new()),
            }],
        });
        assert_eq!(engine.status, "Message sent");

        while net_rx.try_recv().is_ok() {}
        engine
            .handle(Command::SendMessage("async failure".to_owned()))
            .unwrap();
        let job = net_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("publish job");
        engine.handle_net_result(NetResult {
            scope: job.scope,
            results: vec![NetRelayResult {
                relay: "test".to_owned(),
                latency_ms: 0,
                result: Err("offline".to_owned()),
            }],
        });
        assert!(engine.status.starts_with("Message saved locally"));
        let message = engine
            .snapshot()
            .messages
            .into_iter()
            .find(|message| message.body == "async failure")
            .expect("failed message");
        assert_eq!(message.status, "failed");

        drop(engine);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn sends_and_downloads_room_attachment() {
        let (mut engine, dir) = temp_engine();
        engine.handle(Command::CreateIdentity).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        engine
            .handle(Command::StartHost {
                port,
                proto: "ws".to_owned(),
            })
            .unwrap();
        for _ in 0..40 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        engine
            .handle(Command::AddRelay(format!("ws://127.0.0.1:{port}")))
            .unwrap();
        engine.create_room("Files").unwrap();

        let payload = b"native attachment payload";
        let source = dir.join("source.bin");
        std::fs::write(&source, payload).unwrap();
        engine
            .handle(Command::SendAttachment {
                name: "notes.bin".to_owned(),
                mime: "application/octet-stream".to_owned(),
                path: source.clone(),
                temporary: false,
            })
            .unwrap();

        let snapshot = engine.snapshot();
        let message = snapshot
            .messages
            .iter()
            .find(|message| message.attachment_name == "notes.bin")
            .expect("attachment message");
        assert_eq!(message.attachment_size, "25 B");
        assert_eq!(message.attachment_mime, "application/octet-stream");
        assert!(!message.attachment_hash.is_empty());

        let hash = message.attachment_hash.clone();
        engine.download_attachment(&hash, "notes.bin").unwrap();
        let (name, path) = crate::platform::take_pending_attachment_save().expect("pending save");
        assert_eq!(name, "notes.bin");
        assert_eq!(std::fs::read(&path).unwrap(), payload);
        std::fs::remove_file(path).ok();

        engine.handle(Command::StopHost).unwrap();
        drop(engine);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn sends_and_downloads_encrypted_dm_attachment() {
        let (mut alice, alice_dir) = temp_engine();
        alice.handle(Command::CreateIdentity).unwrap();
        let alice_node = alice.node().unwrap().clone();
        let (mut bob, bob_dir) = temp_engine();
        bob.handle(Command::CreateIdentity).unwrap();
        let bob_node = bob.node().unwrap().clone();

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        alice
            .handle(Command::StartHost {
                port,
                proto: "ws".to_owned(),
            })
            .unwrap();
        for _ in 0..40 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let relay = format!("ws://127.0.0.1:{port}");
        alice.handle(Command::AddRelay(relay.clone())).unwrap();
        bob.handle(Command::AddRelay(relay)).unwrap();
        alice
            .add_dm_contact(&bob_node.sig.pub_key, &bob_node.enc.pub_key, "Bob")
            .unwrap();

        let payload = b"encrypted dm attachment payload";
        let source = alice_dir.join("dm-source.bin");
        std::fs::write(&source, payload).unwrap();
        alice
            .handle(Command::SendAttachment {
                name: "secret.txt".to_owned(),
                mime: "text/plain".to_owned(),
                path: source,
                temporary: false,
            })
            .unwrap();

        bob.sync_dms_with(false).unwrap();
        bob.select_dm(&alice_node.sig.pub_key).unwrap();
        let snapshot = bob.snapshot();
        let message = snapshot
            .messages
            .iter()
            .find(|message| message.attachment_name == "secret.txt")
            .expect("DM attachment message");
        assert_eq!(
            message.attachment_size,
            attachment_size_label(payload.len() as u64)
        );
        assert_eq!(message.attachment_mime, "text/plain");

        let hash = message.attachment_hash.clone();
        bob.download_attachment(&hash, "secret.txt").unwrap();
        let (name, path) = crate::platform::take_pending_attachment_save().expect("pending save");
        assert_eq!(name, "secret.txt");
        assert_eq!(std::fs::read(&path).unwrap(), payload);
        std::fs::remove_file(path).ok();

        alice.handle(Command::StopHost).unwrap();
        drop(alice);
        drop(bob);
        let _ = std::fs::remove_dir_all(alice_dir);
        let _ = std::fs::remove_dir_all(bob_dir);
    }

    #[test]
    fn starts_and_stops_the_relay_host() {
        let (mut engine, dir) = temp_engine();
        engine.handle(Command::CreateIdentity).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        engine
            .handle(Command::StartHost {
                port,
                proto: "ws".to_owned(),
            })
            .unwrap();
        let snapshot = engine.snapshot();
        assert!(snapshot.host_running);
        assert!(snapshot.host_address.contains(&port.to_string()));

        let mut connected = false;
        for _ in 0..40 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                connected = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(connected, "relay host did not accept a connection");

        engine.handle(Command::StopHost).unwrap();
        assert!(!engine.snapshot().host_running);
        drop(engine);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn relay_host_auto_starts_after_unlock() {
        let (mut engine, dir) = temp_engine();
        engine.handle(Command::CreateIdentity).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        engine
            .handle(Command::SetHostAutoStart {
                enabled: true,
                port: port.to_string(),
                proto: "ws".to_owned(),
            })
            .unwrap();
        assert!(engine.snapshot().host_running);
        assert!(engine.snapshot().host_auto_start);
        engine.handle(Command::StopHost).unwrap();
        drop(engine);

        let mut reloaded = Engine::load(dir.clone(), None).unwrap();
        assert!(reloaded.locked);
        reloaded
            .handle(Command::UnlockConfig("test passphrase".to_owned()))
            .unwrap();
        assert!(reloaded.snapshot().host_running);
        assert!(reloaded.snapshot().host_auto_start);
        reloaded.handle(Command::StopHost).unwrap();
        drop(reloaded);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn encrypts_and_restores_identity() {
        let (mut engine, dir) = temp_engine();
        engine.handle(Command::CreateIdentity).unwrap();
        let expected = engine.config.identity.clone().unwrap();
        engine
            .handle(Command::ExportEncryptedIdentity("correct horse".to_owned()))
            .unwrap();
        let blob = engine.export_text.clone();
        assert!(!blob.is_empty());

        let (mut restored, restored_dir) = temp_engine();
        restored
            .handle(Command::LoadEncryptedIdentity {
                blob,
                passphrase: "correct horse".to_owned(),
            })
            .unwrap();
        assert_eq!(
            restored.config.identity.as_ref().unwrap().sig.pub_key,
            expected.sig.pub_key
        );

        drop(engine);
        drop(restored);
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(restored_dir);
    }

    #[test]
    fn encrypted_config_requires_unlock_on_restart() {
        let (mut engine, dir) = temp_engine();
        engine.handle(Command::CreateIdentity).unwrap();
        assert!(dir.join("config.vault.json").exists());
        drop(engine);

        let mut reloaded = Engine::load(dir.clone(), None).unwrap();
        assert!(reloaded.locked);
        assert_eq!(reloaded.lock_mode, "unlock");
        assert!(reloaded
            .handle(Command::AddRelay("ws://127.0.0.1:1".to_owned()))
            .is_err());
        assert!(reloaded
            .handle(Command::UnlockConfig("wrong".to_owned()))
            .is_err());
        assert!(reloaded.locked);

        reloaded
            .handle(Command::UnlockConfig("test passphrase".to_owned()))
            .unwrap();
        assert!(!reloaded.locked);
        assert!(reloaded.config.identity.is_some());
        drop(reloaded);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn device_vault_unlocks_without_a_passphrase() {
        let id = TEST_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "toloo-app-setup-test-{}-{}-{id}",
            std::process::id(),
            now_ms()
        ));
        let mut engine = Engine::load(dir.clone(), None).unwrap();
        engine.handle(Command::CreateIdentity).unwrap();
        assert!(!engine.locked);
        assert!(engine.vault_auto);
        assert!(dir.join("config.vault.json").exists());
        assert!(dir.join("config.key").exists());
        engine
            .handle(Command::AddRelay("ws://127.0.0.1:1".to_owned()))
            .unwrap();
        drop(engine);

        let mut reloaded = Engine::load(dir.clone(), None).unwrap();
        assert!(!reloaded.locked);
        assert!(reloaded.config.identity.is_some());
        reloaded
            .handle(Command::SetVaultPassphrase("correct horse".to_owned()))
            .unwrap();
        assert!(!dir.join("config.key").exists());
        drop(reloaded);

        let mut protected = Engine::load(dir.clone(), None).unwrap();
        assert!(protected.locked);
        protected
            .handle(Command::UnlockConfig("correct horse".to_owned()))
            .unwrap();
        protected.handle(Command::RemoveVaultPassphrase).unwrap();
        assert!(!protected.locked);
        assert!(dir.join("config.key").exists());
        drop(protected);

        let auto = Engine::load(dir.clone(), None).unwrap();
        assert!(!auto.locked);
        assert!(auto.config.identity.is_some());
        drop(auto);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    #[ignore = "manual UI fixture seeder; set TOLOO_SEED_DIR"]
    fn seed_ui_fixture() {
        let dir = std::env::var_os("TOLOO_SEED_DIR")
            .map(PathBuf::from)
            .expect("TOLOO_SEED_DIR");
        let mut engine = Engine::load(dir.clone(), None).unwrap();
        engine.passphrase = Some("fixture passphrase".to_owned());
        if engine.config.identity.is_none() {
            engine.create_identity().unwrap();
        }
        if engine.config.rooms.is_empty() {
            engine.create_room("Fireflies").unwrap();
            engine.create_room("Night Shift").unwrap();
        }
        let room_id = engine.config.rooms[0].pub_key.clone();
        let room_identity = engine.config.rooms[0]
            .room_identity
            .clone()
            .expect("fixture room is owned");
        let (sig_pub, sig_seed) = ed25519_generate();
        let (enc_pub, enc_priv) = x25519_generate();
        let peer = LocalNode {
            sig: Keypair {
                pub_key: base64url::encode(&sig_pub),
                priv_key: base64url::encode(&sig_seed),
            },
            enc: Keypair {
                pub_key: base64url::encode(&enc_pub),
                priv_key: base64url::encode(&enc_priv),
            },
        };
        let messages = [
            "The signal is clean tonight.",
            "Relay hops look stable from here.",
            "Meet at the usual channel after dark.",
        ];
        for body in messages {
            let draft = make_room_message(&peer, &room_id, 1, body, vec![]).unwrap();
            // Message ids are channel:timestamp:author, so keep timestamps distinct.
            std::thread::sleep(std::time::Duration::from_millis(2));
            let commit = wrap_commit(draft, &room_identity, now_ms()).unwrap();
            engine.pool.put(&commit).unwrap();
        }
        for index in 0..30 {
            let body = format!("Fixture scroll message {}", index + 1);
            let draft = make_room_message(&peer, &room_id, 1, &body, vec![]).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(2));
            let commit = wrap_commit(draft, &room_identity, now_ms()).unwrap();
            engine.pool.put(&commit).unwrap();
        }
        let (manifest, _) = blob::split_blob(b"fixture attachment", 64).unwrap();
        let blob = make_room_blob(
            &peer,
            &room_id,
            1,
            &manifest,
            Some("text/plain"),
            Some("field-notes.txt"),
        )
        .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let blob_id = eid(&blob);
        engine
            .pool
            .put(&wrap_commit(blob, &room_identity, now_ms()).unwrap())
            .unwrap();
        let draft =
            make_room_message(&peer, &room_id, 1, "field-notes.txt", vec![blob_id]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        engine
            .pool
            .put(&wrap_commit(draft, &room_identity, now_ms()).unwrap())
            .unwrap();

        let me = engine.config.identity.clone().expect("fixture identity");
        engine.config.dm_contacts.push(DmContactConfig {
            sig_pub: peer.sig.pub_key.clone(),
            enc_pub: peer.enc.pub_key.clone(),
            name: "Mira".to_owned(),
        });
        let stash_dm = |incoming: bool, body: &str| {
            let message = if incoming {
                toloo_lib::events::make_private_message(
                    &peer,
                    &me.sig.pub_key,
                    &me.enc.pub_key,
                    body,
                    vec![],
                )
            } else {
                toloo_lib::events::make_private_message(
                    &me,
                    &peer.sig.pub_key,
                    &peer.enc.pub_key,
                    body,
                    vec![],
                )
            }
            .unwrap();
            engine.pool.put(&message).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(2));
        };
        for (incoming, body) in [
            (true, "Are you on the encrypted line?"),
            (false, "Yes. Nobody else can read this."),
            (true, "Good. Keep the relay quiet."),
        ] {
            stash_dm(incoming, body);
        }
        for index in 0..20 {
            let body = format!("DM scroll message {}", index + 1);
            stash_dm(index % 2 == 0, &body);
        }
        engine.refresh_dms().unwrap();

        engine.select_room(&room_id).unwrap();
        engine.save_config().unwrap();
    }

    #[test]
    #[ignore = "deterministic UI fixture seeder; set TOLOO_SEED_DIR to a fresh directory"]
    fn seed_ui_fixture_deterministic() {
        use toloo_core::fixtures::set_fixture_clock;

        let dir = std::env::var_os("TOLOO_SEED_DIR")
            .map(PathBuf::from)
            .expect("TOLOO_SEED_DIR");
        // 2025-12-01T00:00:00Z; events step one second apart.
        set_fixture_clock(1_764_547_200_000);
        let mut engine = Engine::load(dir.clone(), None).unwrap();
        engine.passphrase = Some("fixture passphrase".to_owned());

        let seed = |byte: u8| [byte; 32];
        let b64 = |bytes: &[u8]| base64url::encode(bytes);
        let sig_seed = seed(0x11);
        let enc_seed = seed(0x22);
        if engine.config.identity.is_none() {
            engine
                .restore_identity(&b64(&sig_seed), &b64(&enc_seed))
                .unwrap();
        }

        let peer_sig_seed = seed(0x33);
        let peer_enc_seed = seed(0x44);
        let peer_sig_pub = ed25519_pub_from_seed(&peer_sig_seed).unwrap();
        let peer_enc_pub = x25519_pub_from_seed(&peer_enc_seed);
        let peer = LocalNode {
            sig: Keypair {
                pub_key: b64(&peer_sig_pub),
                priv_key: b64(&peer_sig_seed),
            },
            enc: Keypair {
                pub_key: b64(&peer_enc_pub),
                priv_key: b64(&peer_enc_seed),
            },
        };

        let room_key = |byte: u8, name: &str| {
            let seed = seed(byte);
            let public = ed25519_pub_from_seed(&seed).unwrap();
            RoomConfig {
                pub_key: b64(&public),
                name: name.to_owned(),
                room_identity: Some(LocalRoom {
                    sig: Keypair {
                        pub_key: b64(&public),
                        priv_key: b64(&seed),
                    },
                }),
                room_create: None,
            }
        };
        if engine.config.rooms.is_empty() {
            engine.config.rooms.push(room_key(0x55, "Fireflies"));
            engine.config.rooms.push(room_key(0x66, "Night Shift"));
        }
        let room = engine.config.rooms[0].clone();
        let room_identity = room.room_identity.clone().unwrap();

        let me = engine.config.identity.clone().expect("fixture identity");
        engine.config.dm_contacts.push(DmContactConfig {
            sig_pub: peer.sig.pub_key.clone(),
            enc_pub: peer.enc.pub_key.clone(),
            name: "Mira".to_owned(),
        });
        for (incoming, body) in [
            (true, "Are you on the encrypted line?"),
            (false, "Yes. Nobody else can read this."),
            (true, "Good. Keep the relay quiet."),
        ] {
            let message = if incoming {
                toloo_lib::events::make_private_message(
                    &peer,
                    &me.sig.pub_key,
                    &me.enc.pub_key,
                    body,
                    vec![],
                )
            } else {
                toloo_lib::events::make_private_message(
                    &me,
                    &peer.sig.pub_key,
                    &peer.enc.pub_key,
                    body,
                    vec![],
                )
            }
            .unwrap();
            engine.pool.put(&message).unwrap();
        }
        engine.refresh_dms().unwrap();

        for body in [
            "The signal is clean tonight.",
            "Relay hops look stable from here.",
            "Meet at the usual channel after dark.",
        ] {
            let draft = make_room_message(&peer, &room.pub_key, 1, body, vec![]).unwrap();
            let timestamp = draft.d.ts;
            let commit = wrap_commit(draft, &room_identity, timestamp).unwrap();
            engine.pool.put(&commit).unwrap();
        }
        let own = make_room_message(
            &me,
            &room.pub_key,
            1,
            "This message is mine so I can edit it.",
            vec![],
        )
        .unwrap();
        let timestamp = own.d.ts;
        engine
            .pool
            .put(&wrap_commit(own, &room_identity, timestamp).unwrap())
            .unwrap();

        let theme = std::env::var("TOLOO_SEED_THEME").unwrap_or_else(|_| "ember".to_owned());
        assert!(
            matches!(
                theme.as_str(),
                "ember" | "midnight" | "daylight" | "forest" | "plum" | "rose"
            ),
            "unknown TOLOO_SEED_THEME {theme}"
        );
        let pattern =
            std::env::var("TOLOO_SEED_PATTERN").unwrap_or_else(|_| "dots".to_owned());
        assert!(
            matches!(pattern.as_str(), "none" | "dots" | "grid" | "waves"),
            "unknown TOLOO_SEED_PATTERN {pattern}"
        );
        engine.config.theme = theme;
        engine.config.chat_pattern = pattern;
        engine.config.animations = false;
        engine.config.rtl = false;
        engine.config.notifications =
            std::env::var("TOLOO_SEED_NOTIFY").ok().as_deref() == Some("1");
        engine.config.notify_sender = engine.config.notifications;
        engine.config.notify_preview = engine.config.notifications;
        engine.select_room(&room.pub_key).unwrap();
        engine.save_config().unwrap();
        toloo_core::fixtures::clear_fixture_clock();
    }

    #[test]
    fn dm_previews_populate_after_reload() {
        let (mut engine, dir) = temp_engine();
        engine.vault_auto = true;
        engine.handle(Command::CreateIdentity).unwrap();
        let me = engine.config.identity.clone().unwrap();
        let (peer_sig, peer_sig_seed) = ed25519_generate();
        let (peer_enc, peer_enc_seed) = x25519_generate();
        let peer = LocalNode {
            sig: Keypair {
                pub_key: base64url::encode(&peer_sig),
                priv_key: base64url::encode(&peer_sig_seed),
            },
            enc: Keypair {
                pub_key: base64url::encode(&peer_enc),
                priv_key: base64url::encode(&peer_enc_seed),
            },
        };
        engine.config.dm_contacts.push(DmContactConfig {
            sig_pub: peer.sig.pub_key.clone(),
            enc_pub: peer.enc.pub_key.clone(),
            name: "Mira".to_owned(),
        });
        let message = toloo_lib::events::make_private_message(
            &peer,
            &me.sig.pub_key,
            &me.enc.pub_key,
            "hello after reload",
            vec![],
        )
        .unwrap();
        engine.pool.put(&message).unwrap();
        engine.refresh_dms().unwrap();
        engine.save_config().unwrap();
        drop(engine);

        let mut reloaded = Engine::load(dir.clone(), None).unwrap();
        assert!(!reloaded.locked, "auto key should unlock the fixture vault");
        let snapshot = reloaded.snapshot();
        let dm = snapshot.dm_rows.first().expect("DM row");
        assert_eq!(dm.preview, "hello after reload");
        assert_eq!(dm.unread, 1);
        drop(reloaded);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn searches_rooms_by_name() {
        let (mut engine, dir) = temp_engine();
        engine.handle(Command::CreateIdentity).unwrap();
        engine
            .handle(Command::CreateRoom("Alpha".to_owned()))
            .unwrap();
        engine
            .handle(Command::CreateRoom("Beta".to_owned()))
            .unwrap();
        engine.handle(Command::SetSearch("bet".to_owned())).unwrap();
        let snapshot = engine.snapshot();
        assert_eq!(snapshot.rooms.len(), 1);
        assert_eq!(snapshot.rooms[0].display_name, "Beta");
        drop(engine);
        let _ = std::fs::remove_dir_all(dir);
    }
}
