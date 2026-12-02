//! Client-side transport for `pool.exchange` and other requests.
//!
//! Supports WebSocket (ws/wss) and HTTP/HTTPS with configurable TLS verification.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
#[cfg(feature = "tls")]
use std::sync::OnceLock;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::{
    client_async_tls_with_config, tungstenite::Message, Connector, MaybeTlsStream,
};

use crate::blob;
use crate::envelope::{
    envelope_to_json_string, make_envelope, parse_envelope, verify_chain, verify_chains_batch,
};
use crate::events::BlobManifest;
use crate::hex;
use crate::types::{Envelope, LocalNode};

#[cfg(feature = "tls")]
use tokio_rustls::rustls::{self, pki_types::ServerName};
#[cfg(feature = "tls")]
use tokio_rustls::TlsConnector;

/// TLS verification mode for client connections.
#[derive(Debug, Clone, Copy)]
pub enum TlsVerify {
    /// Verify certificates using system trust store (standard HTTPS).
    Standard,
    /// Accept any certificate (for self-signed relay certs).
    /// WARNING: Vulnerable to MITM. Only use when you pin the cert fingerprint separately.
    AcceptAny,
}

/// A SOCKS5 proxy endpoint for client-side CONNECT routing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Socks5Proxy {
    host: String,
    port: u16,
}

impl Socks5Proxy {
    pub fn parse(value: &str) -> Result<Self> {
        let raw = value.trim();
        if raw.is_empty() {
            anyhow::bail!("SOCKS5 proxy must not be empty");
        }
        let raw = raw
            .strip_prefix("socks5://")
            .or_else(|| raw.strip_prefix("socks5h://"))
            .unwrap_or(raw);
        if raw.contains('/') || raw.contains('@') {
            anyhow::bail!("SOCKS5 proxy must be host:port without credentials or path");
        }
        let (host, port) = split_host_port(raw, 1080)?;
        if host.is_empty() {
            anyhow::bail!("SOCKS5 proxy host must not be empty");
        }
        if port == 0 {
            anyhow::bail!("SOCKS5 proxy port must be between 1 and 65535");
        }
        Ok(Self { host, port })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

impl std::fmt::Display for Socks5Proxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.host.contains(':') {
            write!(f, "socks5://[{}]:{}", self.host, self.port)
        } else {
            write!(f, "socks5://{}:{}", self.host, self.port)
        }
    }
}

/// Progress and cancellation for blob uploads/downloads.
pub struct BlobTransferControl {
    cancel: Arc<AtomicBool>,
    progress: Option<Box<dyn FnMut(usize, usize) + Send>>,
    done: usize,
    total: usize,
}

impl BlobTransferControl {
    pub fn new(cancel: Arc<AtomicBool>) -> Self {
        Self {
            cancel,
            progress: None,
            done: 0,
            total: 0,
        }
    }

    pub fn with_progress(mut self, progress: impl FnMut(usize, usize) + Send + 'static) -> Self {
        self.progress = Some(Box::new(progress));
        self
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn set_total(&mut self, total: usize) {
        self.total = total;
        self.done = 0;
    }

    fn step(&mut self) -> Result<()> {
        if self.cancelled() {
            anyhow::bail!("transfer cancelled");
        }
        self.done += 1;
        if let Some(progress) = &mut self.progress {
            progress(self.done, self.total.max(1));
        }
        Ok(())
    }
}

/// Configuration for a pool.exchange request.
#[derive(Debug, Clone)]
pub struct PoolExchangeConfig {
    /// Envelopes to offer to the relay.
    pub offer: Vec<Envelope>,
    /// Rooms to fetch, with optional `after` timestamp and `limit`.
    pub want_rooms: Vec<WantRoom>,
    /// Optional event-type filter for the response.
    pub types: Vec<String>,
    /// Optional SOCKS5 proxy for the connection.
    pub proxy: Option<Socks5Proxy>,
    /// Request timeout.
    pub timeout: Option<Duration>,
}

#[derive(Debug, Clone)]
pub struct WantRoom {
    pub room_pub: String,
    pub after: u64,
    pub limit: usize,
}

impl Default for PoolExchangeConfig {
    fn default() -> Self {
        Self {
            offer: Vec::new(),
            want_rooms: Vec::new(),
            types: Vec::new(),
            proxy: None,
            timeout: Some(Duration::from_secs(30)),
        }
    }
}

/// Perform `pool.exchange` over WebSocket (ws:// or wss://).
///
/// Returns parsed and verified envelopes.
pub async fn pool_exchange_ws(
    url: &str,
    node: &LocalNode,
    config: PoolExchangeConfig,
    tls_verify: TlsVerify,
) -> Result<Vec<Envelope>> {
    let request = build_pool_exchange_request(node, &config)?;

    let (mut ws, _) = connect_ws(url, tls_verify, config.proxy.as_ref())
        .await
        .with_context(|| format!("failed to connect to {url}"))?;

    ws.send(Message::Text(serde_json::to_string(&request)?.into()))
        .await
        .context("WS send failed")?;

    let mut results = Vec::new();
    while let Some(msg) = ws.next().await {
        // The relay sends JSON and the `{"done":true}` terminator as text
        // frames; accept binary frames too for older relays.
        let value = match msg? {
            Message::Text(text) => serde_json::from_str::<Value>(&text).ok(),
            Message::Binary(bytes) => serde_json::from_slice::<Value>(&bytes).ok(),
            Message::Close(_) => break,
            Message::Ping(p) => {
                ws.send(Message::Pong(p)).await.ok();
                None
            }
            _ => None,
        };
        if let Some(v) = value {
            if v.get("done").is_some() {
                break;
            }
            if v.get("error").is_some() {
                continue;
            }
            if v.get("wr").is_some() {
                continue;
            }
            if let Ok(env) = parse_envelope(v) {
                results.push(env);
            }
        }
    }
    let _ = ws.close(None).await;
    Ok(verify_envelope_batch(results))
}

/// Perform `pool.exchange` over HTTP/HTTPS.
///
/// Returns parsed and verified envelopes.
pub async fn pool_exchange_http(
    url: &str,
    node: &LocalNode,
    config: PoolExchangeConfig,
    _tls_verify: TlsVerify,
) -> Result<Vec<Envelope>> {
    let request = build_pool_exchange_request(node, &config)?;
    let request_json = serde_json::to_string(&request)?;

    let resp_body = do_http_request(url, &request_json, config.proxy.as_ref()).await?;
    let values: Vec<Value> = serde_json::from_slice(&resp_body)?;

    let mut results = Vec::new();
    for v in values {
        if v.get("error").is_some() || v.get("done").is_some() {
            continue;
        }
        if let Ok(env) = parse_envelope(v) {
            results.push(env);
        }
    }
    Ok(verify_envelope_batch(results))
}

/// Verify a sync response with one batch when it contains multiple envelopes.
fn verify_envelope_batch(envelopes: Vec<Envelope>) -> Vec<Envelope> {
    if envelopes.len() < 2 {
        return envelopes
            .into_iter()
            .filter(|env| verify_chain(env).is_ok())
            .collect();
    }

    let refs: Vec<&Envelope> = envelopes.iter().collect();
    let verdicts = verify_chains_batch(&refs);
    envelopes
        .into_iter()
        .zip(verdicts)
        .filter_map(|(env, verdict)| verdict.ok().map(|_| env))
        .collect()
}

/// Auto-detect transport from URL scheme and perform `pool.exchange`.
pub async fn pool_exchange(
    url: &str,
    node: &LocalNode,
    config: PoolExchangeConfig,
    tls_verify: TlsVerify,
) -> Result<Vec<Envelope>> {
    if url.starts_with("http://") || url.starts_with("https://") {
        pool_exchange_http(url, node, config, tls_verify).await
    } else {
        pool_exchange_ws(url, node, config, tls_verify).await
    }
}

/// Upload all blob pieces, verifying them locally before transfer.
pub async fn blob_upload(
    url: &str,
    node: &LocalNode,
    manifest: &BlobManifest,
    pieces: &[Vec<u8>],
    tls_verify: TlsVerify,
    proxy: Option<&Socks5Proxy>,
) -> Result<()> {
    if url.starts_with("http://") || url.starts_with("https://") {
        blob_upload_http(url, node, manifest, pieces, proxy).await
    } else {
        blob_upload_ws(url, node, manifest, pieces, tls_verify, proxy).await
    }
}

pub async fn blob_upload_ws(
    url: &str,
    node: &LocalNode,
    manifest: &BlobManifest,
    pieces: &[Vec<u8>],
    tls_verify: TlsVerify,
    proxy: Option<&Socks5Proxy>,
) -> Result<()> {
    blob_upload_ws_inner(url, node, manifest, pieces, tls_verify, proxy, None).await
}

async fn blob_upload_ws_inner(
    url: &str,
    node: &LocalNode,
    manifest: &BlobManifest,
    pieces: &[Vec<u8>],
    tls_verify: TlsVerify,
    proxy: Option<&Socks5Proxy>,
    mut control: Option<&mut BlobTransferControl>,
) -> Result<()> {
    validate_blob_pieces(manifest, pieces)?;
    let (mut ws, _) = connect_ws(url, tls_verify, proxy)
        .await
        .with_context(|| format!("failed to connect to {url}"))?;
    for (index, piece) in pieces.iter().enumerate() {
        if control.as_ref().is_some_and(|control| control.cancelled()) {
            anyhow::bail!("transfer cancelled");
        }
        let envelope = blob::make_blob_push(node, manifest, index as u32)?;
        let frame = blob::encode_blob_push_frame(
            &envelope_to_json_string(&envelope),
            &manifest.pieces[index],
            piece,
        )?;
        ws.send(Message::Binary(frame.into()))
            .await
            .context("blob upload send")?;
        let mut acknowledged = false;
        loop {
            let next = tokio::time::timeout(Duration::from_secs(120), ws.next())
                .await
                .context("blob upload timeout")?;
            let Some(next) = next else {
                anyhow::bail!("relay closed during blob upload");
            };
            let message = next.context("blob upload read")?;
            match message {
                Message::Text(text) => {
                    let value: Value = serde_json::from_str(&text)?;
                    if let Some(error) = blob_error(&value) {
                        anyhow::bail!("{error}");
                    }
                    if value.get("done").is_some() {
                        break;
                    }
                    if value.get("ok").is_some() {
                        acknowledged = true;
                    }
                }
                Message::Binary(bytes) => {
                    if let Ok(value) = serde_json::from_slice::<Value>(&bytes) {
                        if let Some(error) = blob_error(&value) {
                            anyhow::bail!("{error}");
                        }
                        if value.get("done").is_some() {
                            break;
                        }
                        if value.get("ok").is_some() {
                            acknowledged = true;
                        }
                    }
                }
                Message::Ping(payload) => {
                    ws.send(Message::Pong(payload)).await.ok();
                }
                Message::Close(_) => anyhow::bail!("relay closed during blob upload"),
                _ => {}
            }
        }
        if !acknowledged {
            anyhow::bail!("relay did not acknowledge blob piece {index}");
        }
        if let Some(control) = control.as_deref_mut() {
            control.step()?;
        }
    }
    let _ = ws.close(None).await;
    Ok(())
}

pub async fn blob_upload_http(
    url: &str,
    node: &LocalNode,
    manifest: &BlobManifest,
    pieces: &[Vec<u8>],
    proxy: Option<&Socks5Proxy>,
) -> Result<()> {
    blob_upload_http_inner(url, node, manifest, pieces, proxy, None).await
}

async fn blob_upload_http_inner(
    url: &str,
    node: &LocalNode,
    manifest: &BlobManifest,
    pieces: &[Vec<u8>],
    proxy: Option<&Socks5Proxy>,
    mut control: Option<&mut BlobTransferControl>,
) -> Result<()> {
    validate_blob_pieces(manifest, pieces)?;
    for (index, piece) in pieces.iter().enumerate() {
        if control.as_ref().is_some_and(|control| control.cancelled()) {
            anyhow::bail!("transfer cancelled");
        }
        let envelope = blob::make_blob_push(node, manifest, index as u32)?;
        let frame = blob::encode_blob_push_frame(
            &envelope_to_json_string(&envelope),
            &manifest.pieces[index],
            piece,
        )?;
        let response = tokio::time::timeout(
            Duration::from_secs(120),
            do_http_request_with_type(url, &frame, "application/octet-stream", proxy),
        )
        .await
        .context("blob upload timeout")??;
        let value: Value = serde_json::from_slice(&response)?;
        if let Some(error) = blob_error(&value) {
            anyhow::bail!("{error}");
        }
        if value.get("ok").is_none() {
            anyhow::bail!("relay did not acknowledge blob piece {index}");
        }
        if let Some(control) = control.as_deref_mut() {
            control.step()?;
        }
    }
    Ok(())
}

/// Upload all pieces to every reachable relay, reporting progress and
/// checking cancellation between pieces.
pub async fn blob_upload_many(
    urls: &[String],
    node: &LocalNode,
    manifest: &BlobManifest,
    pieces: &[Vec<u8>],
    tls_verify: TlsVerify,
    proxy: Option<&Socks5Proxy>,
    control: &mut BlobTransferControl,
) -> Result<()> {
    validate_blob_pieces(manifest, pieces)?;
    if urls.is_empty() {
        anyhow::bail!("no relay configured");
    }
    control.set_total(pieces.len().saturating_mul(urls.len()));
    let mut reached = 0usize;
    let mut errors = Vec::new();
    for url in urls {
        if control.cancelled() {
            anyhow::bail!("transfer cancelled");
        }
        let result = if url.starts_with("http://") || url.starts_with("https://") {
            blob_upload_http_inner(url, node, manifest, pieces, proxy, Some(control)).await
        } else {
            blob_upload_ws_inner(
                url,
                node,
                manifest,
                pieces,
                tls_verify,
                proxy,
                Some(control),
            )
            .await
        };
        match result {
            Ok(()) => reached += 1,
            Err(error) if error.to_string().contains("transfer cancelled") => {
                anyhow::bail!("transfer cancelled");
            }
            Err(error) => errors.push(format!("{url}: {error}")),
        }
    }
    if reached == 0 {
        anyhow::bail!("{}", errors.join("; "));
    }
    Ok(())
}

/// Download, verify, and reassemble a blob from one relay.
pub async fn blob_download(
    url: &str,
    node: &LocalNode,
    manifest: &BlobManifest,
    tls_verify: TlsVerify,
    proxy: Option<&Socks5Proxy>,
) -> Result<Vec<u8>> {
    if url.starts_with("http://") || url.starts_with("https://") {
        blob_download_http(url, node, manifest, proxy).await
    } else {
        blob_download_ws(url, node, manifest, tls_verify, proxy).await
    }
}

async fn fetch_piece_ws(
    ws: &mut tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>,
    node: &LocalNode,
    manifest: &BlobManifest,
    index: usize,
) -> Result<Vec<u8>> {
    let piece_hash = &manifest.pieces[index];
    let request = blob::make_blob_fetch(node, piece_hash)?;
    ws.send(Message::Text(envelope_to_json_string(&request).into()))
        .await
        .context("blob fetch send")?;
    let mut piece: Option<Vec<u8>> = None;
    loop {
        let next = tokio::time::timeout(Duration::from_secs(120), ws.next())
            .await
            .context("blob fetch timeout")?;
        let Some(next) = next else {
            anyhow::bail!("relay closed during blob fetch");
        };
        let message = next.context("blob fetch read")?;
        match message {
            Message::Text(text) => {
                let value: Value = serde_json::from_str(&text)?;
                if let Some(error) = blob_error(&value) {
                    anyhow::bail!("{error}");
                }
                if value.get("done").is_some() {
                    break;
                }
            }
            Message::Binary(bytes) => {
                if let Ok(value) = serde_json::from_slice::<Value>(&bytes) {
                    if let Some(error) = blob_error(&value) {
                        anyhow::bail!("{error}");
                    }
                    if value.get("done").is_some() {
                        break;
                    }
                }
                let (frame_hash, data) = blob::decode_piece_frame(&bytes)?;
                if !hex::encode(frame_hash).eq_ignore_ascii_case(piece_hash) {
                    anyhow::bail!("relay sent the wrong blob piece");
                }
                blob::verify_blob_piece(manifest, index, data)?;
                piece = Some(data.to_vec());
            }
            Message::Ping(payload) => {
                ws.send(Message::Pong(payload)).await.ok();
            }
            Message::Close(_) => anyhow::bail!("relay closed during blob fetch"),
            _ => {}
        }
    }
    piece.context("relay omitted a blob piece")
}

async fn fetch_piece_http(
    url: &str,
    node: &LocalNode,
    manifest: &BlobManifest,
    index: usize,
    proxy: Option<&Socks5Proxy>,
) -> Result<Vec<u8>> {
    let piece_hash = &manifest.pieces[index];
    let request = blob::make_blob_fetch(node, piece_hash)?;
    let request_json = envelope_to_json_string(&request);
    let response = tokio::time::timeout(
        Duration::from_secs(120),
        do_http_request(url, &request_json, proxy),
    )
    .await
    .context("blob fetch timeout")??;
    if response.first() != Some(&blob::PIECE_FRAME_TYPE) {
        let value: Value = serde_json::from_slice(&response)
            .unwrap_or_else(|_| serde_json::json!({"error": "invalid_response"}));
        anyhow::bail!(
            "{}",
            blob_error(&value).unwrap_or_else(|| "relay sent an invalid blob response".to_owned())
        );
    }
    let (frame_hash, data) = blob::decode_piece_frame(&response)?;
    if !hex::encode(frame_hash).eq_ignore_ascii_case(piece_hash) {
        anyhow::bail!("relay sent the wrong blob piece");
    }
    blob::verify_blob_piece(manifest, index, data)?;
    Ok(data.to_vec())
}

pub async fn blob_download_ws(
    url: &str,
    node: &LocalNode,
    manifest: &BlobManifest,
    tls_verify: TlsVerify,
    proxy: Option<&Socks5Proxy>,
) -> Result<Vec<u8>> {
    manifest.validate()?;
    let (mut ws, _) = connect_ws(url, tls_verify, proxy)
        .await
        .with_context(|| format!("failed to connect to {url}"))?;
    let mut pieces = Vec::with_capacity(manifest.pieces.len());
    for index in 0..manifest.pieces.len() {
        pieces.push(fetch_piece_ws(&mut ws, node, manifest, index).await?);
    }
    let _ = ws.close(None).await;
    blob::assemble_blob(manifest, &pieces)
}

pub async fn blob_download_http(
    url: &str,
    node: &LocalNode,
    manifest: &BlobManifest,
    proxy: Option<&Socks5Proxy>,
) -> Result<Vec<u8>> {
    manifest.validate()?;
    let mut pieces = Vec::with_capacity(manifest.pieces.len());
    for index in 0..manifest.pieces.len() {
        pieces.push(fetch_piece_http(url, node, manifest, index, proxy).await?);
    }
    blob::assemble_blob(manifest, &pieces)
}

/// Fetch missing pieces from whichever relay has them, preserving pieces
/// already obtained from earlier relays.
pub async fn blob_download_many(
    urls: &[String],
    node: &LocalNode,
    manifest: &BlobManifest,
    tls_verify: TlsVerify,
    proxy: Option<&Socks5Proxy>,
    control: &mut BlobTransferControl,
) -> Result<Vec<u8>> {
    manifest.validate()?;
    if urls.is_empty() {
        anyhow::bail!("no relay configured");
    }
    control.set_total(manifest.pieces.len());
    let mut pieces: Vec<Option<Vec<u8>>> = (0..manifest.pieces.len()).map(|_| None).collect();
    let mut errors = Vec::new();
    for url in urls {
        if control.cancelled() {
            anyhow::bail!("transfer cancelled");
        }
        if pieces.iter().all(Option::is_some) {
            break;
        }
        let is_http = url.starts_with("http://") || url.starts_with("https://");
        let mut ws = if is_http {
            None
        } else {
            match connect_ws(url, tls_verify, proxy).await {
                Ok((socket, _)) => Some(socket),
                Err(error) => {
                    errors.push(format!("{url}: {error}"));
                    continue;
                }
            }
        };
        let mut relay_failed = false;
        for index in 0..manifest.pieces.len() {
            if pieces[index].is_some() {
                continue;
            }
            if control.cancelled() {
                anyhow::bail!("transfer cancelled");
            }
            let result = if let Some(socket) = ws.as_mut() {
                fetch_piece_ws(socket, node, manifest, index).await
            } else {
                fetch_piece_http(url, node, manifest, index, proxy).await
            };
            match result {
                Ok(piece) => {
                    pieces[index] = Some(piece);
                    control.step()?;
                }
                Err(error) => {
                    errors.push(format!("{url} piece {index}: {error}"));
                    relay_failed = true;
                }
            }
        }
        if let Some(mut socket) = ws {
            let _ = socket.close(None).await;
        }
        if !relay_failed && pieces.iter().all(Option::is_some) {
            break;
        }
    }
    let missing = pieces.iter().filter(|piece| piece.is_none()).count();
    if missing > 0 {
        anyhow::bail!(
            "could not fetch {missing} blob piece(s): {}",
            errors.last().cloned().unwrap_or_default()
        );
    }
    let pieces: Vec<Vec<u8>> = pieces.into_iter().flatten().collect();
    blob::assemble_blob(manifest, &pieces)
}

fn validate_blob_pieces(manifest: &BlobManifest, pieces: &[Vec<u8>]) -> Result<()> {
    manifest.validate()?;
    if pieces.len() != manifest.pieces.len() {
        anyhow::bail!(
            "expected {} blob pieces, got {}",
            manifest.pieces.len(),
            pieces.len()
        );
    }
    for (index, piece) in pieces.iter().enumerate() {
        blob::verify_blob_piece(manifest, index, piece)?;
    }
    Ok(())
}

fn blob_error(value: &Value) -> Option<String> {
    value.get("error").map(|error| {
        let code = error.as_str().unwrap_or("relay_error");
        let message = value
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if message.is_empty() {
            code.to_owned()
        } else {
            format!("{code}: {message}")
        }
    })
}

fn build_pool_exchange_request(node: &LocalNode, config: &PoolExchangeConfig) -> Result<Envelope> {
    let offer_values: Vec<Value> = config
        .offer
        .iter()
        .map(|e| serde_json::to_value(e))
        .collect::<Result<Vec<_>, _>>()?;

    // relay schema: want.rooms is a string array plus global after/limit.
    let rooms: Vec<&str> = config
        .want_rooms
        .iter()
        .map(|w| w.room_pub.as_str())
        .collect();
    let after = config.want_rooms.iter().map(|w| w.after).min().unwrap_or(0);
    let limit = config
        .want_rooms
        .iter()
        .map(|w| w.limit)
        .max()
        .unwrap_or(200);
    let mut want = serde_json::json!({
        "rooms": rooms,
        "after": after,
        "limit": limit,
    });
    if !config.types.is_empty() {
        want["types"] = serde_json::json!(config.types);
    }

    make_envelope(
        "pool.exchange",
        Some(serde_json::json!({
            "offer": offer_values,
            "want": want,
        })),
        node,
        None,
    )
}

async fn connect_ws(
    url: &str,
    tls_verify: TlsVerify,
    proxy: Option<&Socks5Proxy>,
) -> Result<(
    tokio_tungstenite::WebSocketStream<MaybeTlsStream<TcpStream>>,
    tokio_tungstenite::tungstenite::handshake::client::Response,
)> {
    let (tls, host, port) = parse_ws_target(url)?;
    let stream = connect_target(&host, port, proxy).await?;

    #[cfg(feature = "tls")]
    let connector = if tls {
        Connector::Rustls(match tls_verify {
            TlsVerify::Standard => standard_client_config(),
            TlsVerify::AcceptAny => accept_any_client_config(),
        })
    } else {
        Connector::Plain
    };

    #[cfg(not(feature = "tls"))]
    let connector = {
        let _ = tls_verify;
        if tls {
            anyhow::bail!("TLS support (wss) requires the 'tls' feature");
        }
        Connector::Plain
    };

    client_async_tls_with_config(url, stream, None, Some(connector))
        .await
        .map_err(|e| anyhow::anyhow!("WS connect: {e}"))
}

fn parse_ws_target(url: &str) -> Result<(bool, String, u16)> {
    let (tls, rest, default_port) = if let Some(rest) = url.strip_prefix("wss://") {
        (true, rest, 443)
    } else if let Some(rest) = url.strip_prefix("ws://") {
        (false, rest, 80)
    } else {
        anyhow::bail!("WebSocket URL must start with ws:// or wss://");
    };
    let authority = rest.split('/').next().unwrap_or(rest);
    let (host, port) = split_host_port(authority, default_port)?;
    if host.is_empty() {
        anyhow::bail!("WebSocket URL has no host");
    }
    Ok((tls, host, port))
}

fn split_host_port(raw: &str, default_port: u16) -> Result<(String, u16)> {
    if raw.is_empty() {
        anyhow::bail!("missing host");
    }
    if let Some(rest) = raw.strip_prefix('[') {
        let end = rest.find(']').context("missing closing ']' in IPv6 host")?;
        let host = &rest[..end];
        let after = &rest[end + 1..];
        let port = if after.is_empty() {
            default_port
        } else {
            after
                .strip_prefix(':')
                .context("unexpected text after IPv6 host")?
                .parse()
                .context("invalid port")?
        };
        return Ok((host.to_owned(), port));
    }
    if raw.parse::<std::net::Ipv6Addr>().is_ok() {
        return Ok((raw.to_owned(), default_port));
    }
    if let Some((host, port)) = raw.rsplit_once(':') {
        if !host.is_empty() {
            return Ok((
                host.to_owned(),
                port.parse()
                    .with_context(|| format!("invalid port in {raw}"))?,
            ));
        }
    }
    Ok((raw.to_owned(), default_port))
}

async fn connect_target(host: &str, port: u16, proxy: Option<&Socks5Proxy>) -> Result<TcpStream> {
    match proxy {
        Some(proxy) => {
            tokio::time::timeout(Duration::from_secs(30), socks5_connect(proxy, host, port))
                .await
                .context("SOCKS5 connect timed out")?
        }
        None => TcpStream::connect((host, port))
            .await
            .with_context(|| format!("TCP connect to {host}:{port}")),
    }
}

async fn socks5_connect(proxy: &Socks5Proxy, host: &str, port: u16) -> Result<TcpStream> {
    let mut stream = TcpStream::connect((proxy.host(), proxy.port()))
        .await
        .with_context(|| format!("SOCKS5 proxy connect to {proxy}"))?;

    stream.write_all(&[0x05, 0x01, 0x00]).await?;
    let mut greeting = [0u8; 2];
    stream.read_exact(&mut greeting).await?;
    if greeting[0] != 0x05 {
        anyhow::bail!("SOCKS5 proxy returned an invalid version");
    }
    if greeting[1] != 0x00 {
        anyhow::bail!("SOCKS5 proxy rejected no-auth authentication");
    }

    let mut request = vec![0x05, 0x01, 0x00];
    if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
        request.push(0x01);
        request.extend_from_slice(&ip.octets());
    } else if let Ok(ip) = host.parse::<std::net::Ipv6Addr>() {
        request.push(0x04);
        request.extend_from_slice(&ip.octets());
    } else {
        let bytes = host.as_bytes();
        if bytes.len() > u8::MAX as usize {
            anyhow::bail!("SOCKS5 target hostname is too long");
        }
        request.push(0x03);
        request.push(bytes.len() as u8);
        request.extend_from_slice(bytes);
    }
    request.extend_from_slice(&port.to_be_bytes());
    stream.write_all(&request).await?;

    let mut reply = [0u8; 4];
    stream.read_exact(&mut reply).await?;
    if reply[0] != 0x05 {
        anyhow::bail!("SOCKS5 proxy returned an invalid CONNECT reply");
    }
    if reply[1] != 0x00 {
        let reason = match reply[1] {
            0x01 => "general failure",
            0x02 => "connection not allowed",
            0x03 => "network unreachable",
            0x04 => "host unreachable",
            0x05 => "connection refused",
            0x06 => "TTL expired",
            0x07 => "command not supported",
            0x08 => "address type not supported",
            _ => "unknown error",
        };
        anyhow::bail!("SOCKS5 CONNECT failed: {reason}");
    }
    match reply[3] {
        0x01 => {
            let mut rest = [0u8; 6];
            stream.read_exact(&mut rest).await?;
        }
        0x03 => {
            let mut len = [0u8; 1];
            stream.read_exact(&mut len).await?;
            let mut rest = vec![0u8; len[0] as usize + 2];
            stream.read_exact(&mut rest).await?;
        }
        0x04 => {
            let mut rest = [0u8; 18];
            stream.read_exact(&mut rest).await?;
        }
        _ => anyhow::bail!("SOCKS5 proxy returned an invalid address type"),
    }
    Ok(stream)
}

#[cfg(feature = "tls")]
fn standard_client_config() -> Arc<rustls::ClientConfig> {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    Arc::clone(CONFIG.get_or_init(|| {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        Arc::new(
            rustls::ClientConfig::builder_with_provider(Arc::new(
                rustls::crypto::aws_lc_rs::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .expect("safe default protocol versions")
            .with_root_certificates(roots)
            .with_no_client_auth(),
        )
    }))
}

#[cfg(feature = "tls")]
#[derive(Debug)]
struct AcceptAny {
    schemes: Vec<rustls::SignatureScheme>,
}

#[cfg(feature = "tls")]
impl rustls::client::danger::ServerCertVerifier for AcceptAny {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _msg: &[u8],
        _cert: &rustls::pki_types::CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }
    fn verify_tls13_signature(
        &self,
        _msg: &[u8],
        _cert: &rustls::pki_types::CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.schemes.clone()
    }
}

#[cfg(feature = "tls")]
fn accept_any_client_config() -> Arc<rustls::ClientConfig> {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    Arc::clone(CONFIG.get_or_init(|| {
        let provider = rustls::crypto::aws_lc_rs::default_provider();
        let schemes = provider
            .signature_verification_algorithms
            .supported_schemes();
        let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .expect("safe default protocol versions")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAny { schemes }))
            .with_no_client_auth();
        Arc::new(cfg)
    }))
}

#[cfg(feature = "tls")]
fn accept_any_tls_connector() -> TlsConnector {
    static CONNECTOR: OnceLock<TlsConnector> = OnceLock::new();
    CONNECTOR
        .get_or_init(|| TlsConnector::from(accept_any_client_config()))
        .clone()
}

async fn do_http_request(url: &str, body: &str, proxy: Option<&Socks5Proxy>) -> Result<Vec<u8>> {
    do_http_request_with_type(url, body.as_bytes(), "application/json", proxy).await
}

async fn do_http_request_with_type(
    url: &str,
    body_bytes: &[u8],
    content_type: &str,
    proxy: Option<&Socks5Proxy>,
) -> Result<Vec<u8>> {
    let is_https = url.starts_with("https://");
    let without_scheme = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .context("invalid HTTP(S) URL")?;

    let (host_port, path) = match without_scheme.find('/') {
        Some(i) => (&without_scheme[..i], &without_scheme[i..]),
        None => (without_scheme, "/"),
    };
    let default_port = if is_https { 443u16 } else { 80 };
    let (host, port) = split_host_port(host_port, default_port)?;

    let req_headers = format!(
        "POST {} HTTP/1.1\r\nHost: {host_port}\r\n\
         Content-Type: {content_type}\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n",
        path,
        body_bytes.len()
    );

    let stream = connect_target(&host, port, proxy).await?;

    #[cfg(feature = "tls")]
    let resp_body: Vec<u8> = if is_https {
        let connector = accept_any_tls_connector();
        let server_name = ServerName::try_from(host.to_owned())?;
        let mut tls = connector.connect(server_name, stream).await?;
        tls.write_all(req_headers.as_bytes()).await?;
        tls.write_all(body_bytes).await?;
        tls.flush().await?;
        read_http_response_body(&mut tls).await?
    } else {
        let mut plain = stream;
        plain.write_all(req_headers.as_bytes()).await?;
        plain.write_all(body_bytes).await?;
        plain.flush().await?;
        read_http_response_body(&mut plain).await?
    };

    #[cfg(not(feature = "tls"))]
    let resp_body: Vec<u8> = {
        if is_https {
            anyhow::bail!("HTTPS support requires the 'tls' feature");
        }
        let mut plain = stream;
        plain.write_all(req_headers.as_bytes()).await?;
        plain.write_all(body_bytes).await?;
        plain.flush().await?;
        read_http_response_body(&mut plain).await?
    };

    Ok(resp_body)
}

async fn read_http_response_body<S>(stream: &mut S) -> Result<Vec<u8>>
where
    S: AsyncRead + Unpin,
{
    let mut header_buf: Vec<u8> = Vec::with_capacity(2048);
    loop {
        let mut byte = [0u8; 1];
        match stream.read(&mut byte).await {
            Ok(0) | Err(_) => break,
            Ok(_) => header_buf.push(byte[0]),
        }
        if header_buf.ends_with(b"\r\n\r\n") {
            break;
        }
        if header_buf.len() > 16 * 1024 {
            anyhow::bail!("HTTP response headers too large");
        }
    }
    let header_str = std::str::from_utf8(&header_buf)?;
    let mut content_length: Option<usize> = None;
    for line in header_str.split("\r\n").skip(1) {
        if let Some(rest) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            content_length = rest.trim().parse().ok();
        }
    }
    if let Some(len) = content_length {
        let mut buf = vec![0u8; len];
        stream.read_exact(&mut buf).await?;
        Ok(buf)
    } else {
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await?;
        Ok(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn parses_socks5_proxy_forms() {
        let proxy = Socks5Proxy::parse("socks5://127.0.0.1:9050").unwrap();
        assert_eq!(proxy.host(), "127.0.0.1");
        assert_eq!(proxy.port(), 9050);
        assert_eq!(proxy.to_string(), "socks5://127.0.0.1:9050");

        let proxy = Socks5Proxy::parse("localhost").unwrap();
        assert_eq!(proxy.port(), 1080);

        let proxy = Socks5Proxy::parse("[::1]:1081").unwrap();
        assert_eq!(proxy.host(), "::1");
        assert_eq!(proxy.port(), 1081);
    }

    #[test]
    fn rejects_socks5_proxy_credentials_and_paths() {
        assert!(Socks5Proxy::parse("socks5://user:pass@127.0.0.1:1080").is_err());
        assert!(Socks5Proxy::parse("socks5://127.0.0.1:1080/path").is_err());
        assert!(Socks5Proxy::parse("127.0.0.1:0").is_err());
    }

    #[cfg(feature = "tls")]
    #[test]
    fn tls_client_configs_are_cached() {
        assert!(Arc::ptr_eq(
            &standard_client_config(),
            &standard_client_config()
        ));
        assert!(Arc::ptr_eq(
            &accept_any_client_config(),
            &accept_any_client_config()
        ));
        assert!(!Arc::ptr_eq(
            &standard_client_config(),
            &accept_any_client_config()
        ));
    }

    #[tokio::test]
    async fn negotiates_socks5_no_auth_connect() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut greeting = [0u8; 3];
            stream.read_exact(&mut greeting).await.unwrap();
            assert_eq!(greeting, [0x05, 0x01, 0x00]);
            stream.write_all(&[0x05, 0x00]).await.unwrap();

            let mut head = [0u8; 4];
            stream.read_exact(&mut head).await.unwrap();
            assert_eq!(head, [0x05, 0x01, 0x00, 0x03]);
            let mut len = [0u8; 1];
            stream.read_exact(&mut len).await.unwrap();
            let mut host = vec![0u8; len[0] as usize];
            stream.read_exact(&mut host).await.unwrap();
            assert_eq!(host, b"relay.example");
            let mut port = [0u8; 2];
            stream.read_exact(&mut port).await.unwrap();
            assert_eq!(u16::from_be_bytes(port), 443);

            stream
                .write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                .await
                .unwrap();
            let mut echo = [0u8; 4];
            stream.read_exact(&mut echo).await.unwrap();
            stream.write_all(&echo).await.unwrap();
        });

        let proxy = Socks5Proxy::parse(&format!("socks5://{addr}")).unwrap();
        let mut stream = socks5_connect(&proxy, "relay.example", 443).await.unwrap();
        stream.write_all(b"ping").await.unwrap();
        let mut echoed = [0u8; 4];
        stream.read_exact(&mut echoed).await.unwrap();
        assert_eq!(&echoed, b"ping");
        server.await.unwrap();
    }
}
