//! Shared test fixtures. Compiled only for tests within this crate.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use serde_json::json;

use crate::base64url;
use crate::crypto::{ed25519_generate, x25519_generate};
use crate::envelope::sign_envelope;
use crate::types::{DatumBody, Envelope, Keypair, LocalNode, LocalRoom};

static FIXTURE_CLOCK_ON: AtomicBool = AtomicBool::new(false);
static FIXTURE_CLOCK_MS: AtomicU64 = AtomicU64::new(0);

/// Make every envelope timestamp deterministic, stepping by one second.
/// Used by cross-crate UI fixtures so screenshots do not depend on wall time.
pub fn set_fixture_clock(base_ms: u64) {
    FIXTURE_CLOCK_MS.store(base_ms, Ordering::SeqCst);
    FIXTURE_CLOCK_ON.store(true, Ordering::SeqCst);
}

/// Disable the fixture clock and return to the system clock.
pub fn clear_fixture_clock() {
    FIXTURE_CLOCK_ON.store(false, Ordering::SeqCst);
}

/// Next fixture timestamp, if the deterministic clock is enabled.
pub fn fixture_clock_next() -> Option<u64> {
    if !FIXTURE_CLOCK_ON.load(Ordering::Relaxed) {
        return None;
    }
    Some(FIXTURE_CLOCK_MS.fetch_add(1_000, Ordering::Relaxed))
}

/// A fresh node with random signing + encryption keypairs.
pub fn mk_node() -> LocalNode {
    let (sig_pub, sig_seed) = ed25519_generate();
    let (enc_pub, enc_priv) = x25519_generate();
    LocalNode {
        sig: Keypair {
            pub_key: base64url::encode(&sig_pub),
            priv_key: base64url::encode(&sig_seed),
        },
        enc: Keypair {
            pub_key: base64url::encode(&enc_pub),
            priv_key: base64url::encode(&enc_priv),
        },
    }
}

/// A fresh room keypair.
pub fn mk_room() -> LocalRoom {
    let (room_pub, room_seed) = ed25519_generate();
    LocalRoom {
        sig: Keypair {
            pub_key: base64url::encode(&room_pub),
            priv_key: base64url::encode(&room_seed),
        },
    }
}

/// A signed, uncommitted room event.
pub fn mk_room_event(
    author: &LocalNode,
    room: &LocalRoom,
    event_type: &str,
    ts: u64,
    content: serde_json::Value,
) -> Envelope {
    let d = DatumBody {
        n: author.sig.pub_key.clone(),
        t: event_type.to_owned(),
        ts,
        r: Some(room.sig.pub_key.clone()),
        c: Some(content),
        ..DatumBody::default()
    };
    sign_envelope(d, &author.sig.priv_key).expect("sign should succeed")
}

/// A signed, uncommitted private message.
pub fn mk_private_message(sender: &LocalNode, recipient_sig: &str, ts: u64) -> Envelope {
    let d = DatumBody {
        n: sender.sig.pub_key.clone(),
        t: "private.message".to_owned(),
        ts,
        to: Some(recipient_sig.to_owned()),
        c: Some(json!({
            "v": 2,
            "from": sender.enc.pub_key,
            "salt": base64url::encode(&[0u8; 32]),
            "encrypted": "abc",
        })),
        ..DatumBody::default()
    };
    sign_envelope(d, &sender.sig.priv_key).expect("sign should succeed")
}
