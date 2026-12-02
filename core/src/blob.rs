//! Content-addressed blob helpers shared by native and browser clients.
//!
//! Binary frame layout (spec §9.4):
//! - piece: `0x01 || piece_hash[32] || data`
//! - push:  `0x02 || u32be(meta_len) || blob.push envelope || piece`

use anyhow::{bail, Context, Result};
use serde_json::json;

use crate::crypto::{chacha20_decrypt, chacha20_encrypt, sha256};
use crate::envelope::make_envelope;
use crate::events::BlobManifest;
use crate::hex;
use crate::types::{Envelope, LocalNode};

pub const PIECE_FRAME_TYPE: u8 = 0x01;
pub const PUSH_FRAME_TYPE: u8 = 0x02;
pub const MAX_PUSH_META_BYTES: usize = 16 * 1024;

/// Validate and normalize a 64-character SHA-256 hex string.
pub fn normalize_hash_hex(value: &str, label: &str) -> Result<String> {
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("{label} must be 64 hex chars");
    }
    Ok(value.to_ascii_lowercase())
}

impl BlobManifest {
    /// Validate manifest invariants: hashes, size, piece size, and count.
    pub fn validate(&self) -> Result<()> {
        normalize_hash_hex(&self.hash, "blob hash")?;
        if self.size == 0 {
            bail!("blob size must be > 0");
        }
        if self.piece_size == 0 {
            bail!("blob piece_size must be > 0");
        }
        if self.pieces.is_empty() {
            bail!("blob pieces must be non-empty");
        }
        for piece in &self.pieces {
            normalize_hash_hex(piece, "blob piece hash")?;
        }
        let expected = self.size.div_ceil(self.piece_size);
        if self.pieces.len() as u64 != expected {
            bail!("blob pieces count must equal ceil(size/piece_size) = {expected}");
        }
        Ok(())
    }

    /// Byte length of one piece, including the smaller final piece.
    pub fn piece_len(&self, index: usize) -> Result<usize> {
        if index >= self.pieces.len() {
            bail!("blob piece index out of range");
        }
        let start = (index as u64)
            .checked_mul(self.piece_size)
            .context("blob piece offset overflow")?;
        let len = self.size.saturating_sub(start).min(self.piece_size);
        usize::try_from(len).context("blob piece too large for this platform")
    }
}

/// Split a blob into the default piece layout and compute all hashes.
pub fn split_blob(data: &[u8], piece_size: usize) -> Result<(BlobManifest, Vec<Vec<u8>>)> {
    if data.is_empty() {
        bail!("blob must not be empty");
    }
    if piece_size == 0 {
        bail!("blob piece_size must be > 0");
    }
    let pieces: Vec<Vec<u8>> = data.chunks(piece_size).map(<[u8]>::to_vec).collect();
    let manifest = BlobManifest {
        hash: hex::encode(sha256(data)),
        size: data.len() as u64,
        piece_size: piece_size as u64,
        pieces: pieces
            .iter()
            .map(|piece| hex::encode(sha256(piece)))
            .collect(),
    };
    manifest.validate()?;
    Ok((manifest, pieces))
}

/// Generate a random 32-byte key for an encrypted blob.
pub fn generate_blob_key() -> [u8; 32] {
    let mut key = [0u8; 32];
    getrandom::fill(&mut key).expect("system RNG failure");
    key
}

fn blob_piece_nonce(key: &[u8; 32], piece_index: usize) -> [u8; 12] {
    let mut input = Vec::with_capacity(32 + 8);
    input.extend_from_slice(key);
    input.extend_from_slice(&(piece_index as u64).to_le_bytes());
    let digest = sha256(&input);
    let mut nonce = [0u8; 12];
    nonce.copy_from_slice(&digest[..12]);
    nonce
}

/// Encrypt a blob piece-by-piece with ChaCha20-Poly1305 and build its manifest.
///
/// Each plaintext chunk is sealed independently using a nonce derived from the
/// blob key and the piece index, so pieces can be verified and decrypted
/// independently after transfer. The manifest describes ciphertext pieces.
pub fn encrypt_blob(
    data: &[u8],
    key: &[u8; 32],
    piece_size: usize,
) -> Result<(BlobManifest, Vec<Vec<u8>>)> {
    if data.is_empty() {
        bail!("blob must not be empty");
    }
    if piece_size == 0 {
        bail!("blob piece_size must be > 0");
    }
    let encrypted_piece_size = piece_size.checked_add(16).context("piece size overflow")?;
    let pieces: Vec<Vec<u8>> = data
        .chunks(piece_size)
        .enumerate()
        .map(|(index, chunk)| {
            let nonce = blob_piece_nonce(key, index);
            chacha20_encrypt(key, &nonce, chunk)
        })
        .collect();
    let size: u64 = pieces.iter().map(|piece| piece.len() as u64).sum();
    let mut full =
        Vec::with_capacity(usize::try_from(size).context("blob too large for this platform")?);
    for piece in &pieces {
        full.extend_from_slice(piece);
    }
    let manifest = BlobManifest {
        hash: hex::encode(sha256(&full)),
        size,
        piece_size: encrypted_piece_size as u64,
        pieces: pieces
            .iter()
            .map(|piece| hex::encode(sha256(piece)))
            .collect(),
    };
    manifest.validate()?;
    Ok((manifest, pieces))
}

/// Decrypt and reassemble ciphertext pieces produced by [`encrypt_blob`].
pub fn decrypt_blob(
    manifest: &BlobManifest,
    pieces: &[Vec<u8>],
    key: &[u8; 32],
    expected_size: usize,
) -> Result<Vec<u8>> {
    manifest.validate()?;
    if pieces.len() != manifest.pieces.len() {
        bail!(
            "expected {} blob pieces, got {}",
            manifest.pieces.len(),
            pieces.len()
        );
    }
    let plain_piece_size = manifest
        .piece_size
        .checked_sub(16)
        .context("encrypted blob piece_size is too small")?;
    let mut out = Vec::with_capacity(expected_size);
    for (index, piece) in pieces.iter().enumerate() {
        verify_blob_piece(manifest, index, piece)?;
        let nonce = blob_piece_nonce(key, index);
        let plain = chacha20_decrypt(key, &nonce, piece)?;
        if index + 1 < pieces.len() && plain.len() as u64 != plain_piece_size {
            bail!("blob piece {index} has the wrong plaintext length");
        }
        out.extend_from_slice(&plain);
    }
    if out.len() != expected_size {
        bail!(
            "decrypted blob size mismatch: expected {expected_size}, got {}",
            out.len()
        );
    }
    Ok(out)
}

/// Decrypt and reassemble a contiguous ciphertext blob.
pub fn decrypt_blob_bytes(
    manifest: &BlobManifest,
    encrypted: &[u8],
    key: &[u8; 32],
    expected_size: usize,
) -> Result<Vec<u8>> {
    manifest.validate()?;
    if encrypted.len() as u64 != manifest.size {
        bail!(
            "encrypted blob size mismatch: expected {}, got {}",
            manifest.size,
            encrypted.len()
        );
    }
    let plain_piece_size = manifest
        .piece_size
        .checked_sub(16)
        .context("encrypted blob piece_size is too small")?;
    let mut out = Vec::with_capacity(expected_size);
    let mut offset = 0usize;
    for index in 0..manifest.pieces.len() {
        let len = manifest.piece_len(index)?;
        let end = offset
            .checked_add(len)
            .context("blob piece offset overflow")?;
        let piece = encrypted
            .get(offset..end)
            .context("encrypted blob is truncated")?;
        verify_blob_piece(manifest, index, piece)?;
        let nonce = blob_piece_nonce(key, index);
        let plain = chacha20_decrypt(key, &nonce, piece)?;
        if index + 1 < manifest.pieces.len() && plain.len() as u64 != plain_piece_size {
            bail!("blob piece {index} has the wrong plaintext length");
        }
        out.extend_from_slice(&plain);
        offset = end;
    }
    if offset != encrypted.len() {
        bail!("encrypted blob has trailing data");
    }
    if out.len() != expected_size {
        bail!(
            "decrypted blob size mismatch: expected {expected_size}, got {}",
            out.len()
        );
    }
    Ok(out)
}

/// Verify one piece's length and SHA-256 hash against the manifest.
pub fn verify_blob_piece(manifest: &BlobManifest, index: usize, data: &[u8]) -> Result<()> {
    if data.len() != manifest.piece_len(index)? {
        bail!("blob piece {index} has the wrong length");
    }
    let expected = manifest
        .pieces
        .get(index)
        .context("blob piece index out of range")?;
    let actual = hex::encode(sha256(data));
    if !actual.eq_ignore_ascii_case(expected) {
        bail!("blob piece {index} hash mismatch");
    }
    Ok(())
}

/// Verify every piece, reassemble, and check the full-blob hash.
pub fn assemble_blob(manifest: &BlobManifest, pieces: &[Vec<u8>]) -> Result<Vec<u8>> {
    manifest.validate()?;
    if pieces.len() != manifest.pieces.len() {
        bail!(
            "expected {} blob pieces, got {}",
            manifest.pieces.len(),
            pieces.len()
        );
    }
    let capacity = usize::try_from(manifest.size).context("blob too large for this platform")?;
    let mut out = Vec::with_capacity(capacity);
    for (index, piece) in pieces.iter().enumerate() {
        verify_blob_piece(manifest, index, piece)?;
        out.extend_from_slice(piece);
    }
    let full_hash = hex::encode(sha256(&out));
    if !full_hash.eq_ignore_ascii_case(&manifest.hash) {
        bail!("blob hash mismatch");
    }
    Ok(out)
}

/// Encode a downloaded piece frame.
pub fn encode_piece_frame(piece_hash: &str, data: &[u8]) -> Result<Vec<u8>> {
    let hash = hex::decode(&normalize_hash_hex(piece_hash, "piece hash")?)
        .context("piece hash decode failed")?;
    let mut frame = Vec::with_capacity(1 + hash.len() + data.len());
    frame.push(PIECE_FRAME_TYPE);
    frame.extend_from_slice(&hash);
    frame.extend_from_slice(data);
    Ok(frame)
}

/// Decode a downloaded piece frame into its raw hash and data.
pub fn decode_piece_frame(frame: &[u8]) -> Result<([u8; 32], &[u8])> {
    if frame.len() < 33 {
        bail!("blob piece frame is too short");
    }
    if frame[0] != PIECE_FRAME_TYPE {
        bail!("unexpected blob frame type");
    }
    let mut hash = [0u8; 32];
    hash.copy_from_slice(&frame[1..33]);
    Ok((hash, &frame[33..]))
}

/// Encode a signed upload frame carrying one piece.
pub fn encode_blob_push_frame(
    envelope_json: &str,
    piece_hash: &str,
    data: &[u8],
) -> Result<Vec<u8>> {
    if envelope_json.len() > MAX_PUSH_META_BYTES {
        bail!("blob.push metadata exceeds {MAX_PUSH_META_BYTES} bytes");
    }
    let meta_len = u32::try_from(envelope_json.len()).context("blob.push metadata too large")?;
    let piece = encode_piece_frame(piece_hash, data)?;
    let mut frame = Vec::with_capacity(1 + 4 + envelope_json.len() + piece.len());
    frame.push(PUSH_FRAME_TYPE);
    frame.extend_from_slice(&meta_len.to_be_bytes());
    frame.extend_from_slice(envelope_json.as_bytes());
    frame.extend_from_slice(&piece);
    Ok(frame)
}

/// Decode a signed upload frame into its envelope JSON, raw piece hash, and data.
pub fn decode_blob_push_frame(frame: &[u8]) -> Result<(&str, [u8; 32], &[u8])> {
    if frame.len() < 5 {
        bail!("blob.push frame is too short");
    }
    if frame[0] != PUSH_FRAME_TYPE {
        bail!("unexpected blob.push frame type");
    }
    let meta_len = u32::from_be_bytes([frame[1], frame[2], frame[3], frame[4]]) as usize;
    if meta_len > MAX_PUSH_META_BYTES {
        bail!("blob.push metadata exceeds {MAX_PUSH_META_BYTES} bytes");
    }
    let meta_end = 5usize
        .checked_add(meta_len)
        .filter(|end| *end <= frame.len())
        .context("blob.push metadata is truncated")?;
    let envelope_json =
        std::str::from_utf8(&frame[5..meta_end]).context("blob.push metadata is not UTF-8")?;
    let (hash, data) = decode_piece_frame(&frame[meta_end..])?;
    Ok((envelope_json, hash, data))
}

/// Build a signed `blob.push` envelope for one manifest piece.
pub fn make_blob_push(
    node: &LocalNode,
    manifest: &BlobManifest,
    piece_index: u32,
) -> Result<Envelope> {
    manifest.validate()?;
    if piece_index as usize >= manifest.pieces.len() {
        bail!("blob.push piece index out of range");
    }
    make_envelope(
        "blob.push",
        Some(json!({ "manifest": manifest, "piece_index": piece_index })),
        node,
        None,
    )
}

/// Build a signed `blob.fetch` request for a blob or piece hash.
pub fn make_blob_fetch(node: &LocalNode, hash: &str) -> Result<Envelope> {
    normalize_hash_hex(hash, "blob.fetch hash")?;
    make_envelope("blob.fetch", Some(json!({ "hash": hash })), node, None)
}

/// Extract the manifest and index from a verified `blob.push` datum.
pub fn parse_blob_push_content(content: Option<&serde_json::Value>) -> Result<(BlobManifest, u32)> {
    let content = content.context("blob.push requires content")?;
    let manifest: BlobManifest = serde_json::from_value(
        content
            .get("manifest")
            .cloned()
            .context("blob.push requires manifest")?,
    )
    .context("invalid blob.push manifest")?;
    manifest.validate()?;
    let piece_index = content
        .get("piece_index")
        .and_then(serde_json::Value::as_u64)
        .and_then(|index| u32::try_from(index).ok())
        .context("blob.push requires a valid piece_index")?;
    if piece_index as usize >= manifest.pieces.len() {
        bail!("blob.push piece_index out of range");
    }
    Ok((manifest, piece_index))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_and_reassemble_roundtrip() {
        let data: Vec<u8> = (0..1000).map(|i| (i % 251) as u8).collect();
        let (manifest, pieces) = split_blob(&data, 256).expect("split");
        assert_eq!(manifest.pieces.len(), 4);
        assert_eq!(manifest.piece_len(3).unwrap(), 232);
        assert_eq!(assemble_blob(&manifest, &pieces).expect("assemble"), data);
    }

    #[test]
    fn tampered_piece_fails_reassembly() {
        let (manifest, mut pieces) = split_blob(b"hello blob world", 4).expect("split");
        pieces[1][0] ^= 1;
        assert!(assemble_blob(&manifest, &pieces).is_err());
    }

    #[test]
    fn piece_frame_roundtrip() {
        let hash = hex::encode(sha256(b"piece"));
        let frame = encode_piece_frame(&hash, b"piece").expect("encode");
        let (decoded_hash, data) = decode_piece_frame(&frame).expect("decode");
        assert_eq!(hex::encode(decoded_hash), hash);
        assert_eq!(data, b"piece");
    }

    #[test]
    fn push_frame_roundtrip() {
        let (manifest, pieces) = split_blob(b"abcdefghij", 4).expect("split");
        let node = crate::fixtures::mk_node();
        let envelope = make_blob_push(&node, &manifest, 1).expect("push env");
        let json = crate::envelope::envelope_to_json_string(&envelope);
        let frame = encode_blob_push_frame(&json, &manifest.pieces[1], &pieces[1]).expect("frame");
        let (meta, hash, data) = decode_blob_push_frame(&frame).expect("decode");
        assert_eq!(meta, json);
        assert_eq!(hex::encode(hash), manifest.pieces[1]);
        assert_eq!(data, pieces[1]);
    }

    #[test]
    fn encrypted_blob_roundtrip_and_tamper_detection() {
        let data: Vec<u8> = (0..1000).map(|i| (i % 251) as u8).collect();
        let key = generate_blob_key();
        let (manifest, pieces) = encrypt_blob(&data, &key, 256).expect("encrypt");
        assert_eq!(pieces.len(), 4);
        assert_eq!(manifest.piece_size, 272);
        assert_eq!(
            decrypt_blob(&manifest, &pieces, &key, data.len()).expect("decrypt"),
            data
        );
        let encrypted: Vec<u8> = pieces.concat();
        assert_eq!(
            decrypt_blob_bytes(&manifest, &encrypted, &key, data.len()).expect("decrypt bytes"),
            data
        );

        let mut tampered = pieces.clone();
        tampered[1][0] ^= 1;
        assert!(decrypt_blob(&manifest, &tampered, &key, data.len()).is_err());
        assert!(decrypt_blob(&manifest, &pieces, &key, data.len() + 1).is_err());

        let other_key = generate_blob_key();
        assert!(decrypt_blob(&manifest, &pieces, &other_key, data.len()).is_err());
    }

    #[test]
    fn manifest_validation_rejects_bad_count() {
        let mut manifest = BlobManifest {
            hash: hex::encode(sha256(b"x")),
            size: 10,
            piece_size: 4,
            pieces: vec![
                hex::encode(sha256(b"x")),
                hex::encode(sha256(b"y")),
                hex::encode(sha256(b"z")),
            ],
        };
        assert!(manifest.validate().is_ok());
        manifest.pieces.pop();
        assert!(manifest.validate().is_err());
    }
}
