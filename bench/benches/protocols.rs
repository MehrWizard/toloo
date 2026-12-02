//! Cross-protocol benchmarks: Toloo vs IRC/XMPP wire serialization, Signal
//! (libsignal), Matrix (ruma + vodozemac Olm), Nostr (secp256k1 Schnorr +
//! NIP-44), and OpenMLS for room commits.
//!
//! All libraries receive the same ~2 KB message body as the relay-side
//! `canonical/encode/medium` benchmark. Setup work (key generation, X3DH,
//! Olm sessions, MLS group state, signing for decrypt inputs) is untimed via
//! `iter_batched`. libsignal stores are `?Send`, so everything runs on one
//! current-thread Tokio runtime.

use std::sync::OnceLock;
use std::time::Duration;

use criterion::{black_box, criterion_group, criterion_main, BatchSize, Criterion};
use ed25519_dalek::{Signer, SigningKey};
use libsignal_protocol_syft::SignalMessage;
use toloo_bench::adapters::{irc, matrix, mls, nostr, signal, xmpp};
use toloo_bench::{body, payload_json};
use toloo_lib::crypto::x25519_generate;
use toloo_lib::envelope::{verify_chain_uncached, wrap_commit};
use toloo_lib::events::make_room_message;
use toloo_lib::vectors::{
    mk_node, mk_room, ARTA_ENC_SEED_HEX, ARTA_SIG_SEED_HEX, ROOM_SIG_SEED_HEX,
};
use toloo_lib::{base64url, private};

fn rt() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime")
    })
}

/// Envelope serialization / event encoding for the non-Toloo protocols.
fn canonical_benches(c: &mut Criterion) {
    let mut group = c.benchmark_group("protocol_canonical");

    let matrix_object = matrix::event_object();
    group.bench_function("matrix", |b| {
        b.iter(|| matrix::canonical_encode(black_box(&matrix_object)).expect("canonical"))
    });

    let nostr_pair = nostr::NostrPair::new();
    let nostr_event = nostr_pair.build_signed(&body()).expect("nostr sign");
    group.bench_function("nostr", |b| {
        b.iter(|| nostr::NostrPair::event_json(black_box(&nostr_event)).expect("nostr json"))
    });

    let irc_message = irc::build(&body()).expect("irc build");
    group.bench_function("irc", |b| b.iter(|| irc::encode(black_box(&irc_message))));

    let xmpp_stanza = xmpp::build(&body());
    group.bench_function("xmpp", |b| {
        b.iter(|| xmpp::encode(black_box(&xmpp_stanza)).expect("xmpp serialize"))
    });

    group.finish();
}

/// Per-message signature verification.
fn verify_benches(c: &mut Criterion) {
    let mut group = c.benchmark_group("protocol_verify");

    let matrix_signer = matrix::MatrixSigner::new().expect("matrix signer");
    let mut matrix_signed = matrix::event_object();
    matrix_signer.sign(&mut matrix_signed).expect("matrix sign");
    group.bench_function("matrix", |b| {
        b.iter(|| {
            matrix_signer
                .verify(black_box(&matrix_signed))
                .expect("verify")
        })
    });

    let nostr_pair = nostr::NostrPair::new();
    let nostr_event = nostr_pair.build_signed(&body()).expect("nostr sign");
    group.bench_function("nostr", |b| {
        b.iter(|| nostr_pair.verify(black_box(&nostr_event)).expect("verify"))
    });

    group.finish();
}

/// Wire-format decoding.
fn parse_benches(c: &mut Criterion) {
    let mut group = c.benchmark_group("protocol_parse");

    let matrix_object = matrix::event_object();
    let matrix_json = matrix::canonical_encode(&matrix_object).expect("canonical");
    group.bench_function("matrix", |b| {
        b.iter(|| matrix::parse_canonical(black_box(&matrix_json)).expect("parse"))
    });

    let nostr_pair = nostr::NostrPair::new();
    let nostr_event = nostr_pair.build_signed(&body()).expect("nostr sign");
    let nostr_json = nostr::NostrPair::event_json(&nostr_event).expect("nostr json");
    group.bench_function("nostr", |b| {
        b.iter(|| nostr::NostrPair::parse_event(black_box(&nostr_json)).expect("parse"))
    });

    // libsignal serializes protobuf on construction, so parsing is the only
    // standalone wire-format operation. Measure the steady-state (non
    // pre-key) message that the relay would carry for an established session.
    let mut pair = rt()
        .block_on(signal::SignalPair::new())
        .expect("signal pair");
    rt().block_on(pair.complete_handshake())
        .expect("signal handshake");
    let steady = rt()
        .block_on(pair.encrypt(body().as_bytes()))
        .expect("signal encrypt");
    let signal_bytes = steady.serialize().to_vec();
    group.bench_function("signal", |b| {
        b.iter(|| SignalMessage::try_from(black_box(signal_bytes.as_slice())).expect("parse"))
    });

    let irc_line = irc::encode(&irc::build(&body()).expect("irc build"));
    group.bench_function("irc", |b| {
        b.iter(|| irc::parse(black_box(&irc_line)).expect("irc parse"))
    });

    let xmpp_xml = xmpp::encode(&xmpp::build(&body())).expect("xmpp serialize");
    group.bench_function("xmpp", |b| {
        b.iter(|| xmpp::parse(black_box(&xmpp_xml)).expect("xmpp parse"))
    });

    group.finish();
}

/// Event construction + signing.
fn build_benches(c: &mut Criterion) {
    let mut group = c.benchmark_group("protocol_build");

    let matrix_signer = matrix::MatrixSigner::new().expect("matrix signer");
    group.bench_function("matrix", |b| {
        b.iter_batched(
            matrix::event_object,
            |mut object| {
                matrix_signer.sign(black_box(&mut object)).expect("sign");
                object
            },
            BatchSize::SmallInput,
        )
    });

    let nostr_pair = nostr::NostrPair::new();
    let payload = body();
    group.bench_function("nostr", |b| {
        b.iter(|| nostr_pair.build_signed(black_box(&payload)).expect("sign"))
    });

    group.bench_function("irc", |b| {
        b.iter(|| irc::build(black_box(&payload)).expect("irc build"))
    });

    group.bench_function("xmpp", |b| b.iter(|| xmpp::build(black_box(&payload))));

    group.finish();
}

/// Raw ed25519 verification for the crypto card (same primitive Matrix uses).
fn crypto_benches(c: &mut Criterion) {
    let mut group = c.benchmark_group("protocol_crypto");

    let signing = SigningKey::from_bytes(&[7u8; 32]);
    let verifying = signing.verifying_key();
    let message = body();
    let signature = signing.sign(message.as_bytes());
    group.bench_function("matrix_verify", |b| {
        b.iter(|| {
            verifying
                .verify_strict(black_box(message.as_bytes()), black_box(&signature))
                .is_ok()
        })
    });

    group.finish();
}

/// Room commits: Toloo commit wrapping/verification vs OpenMLS add-member
/// commit creation and merge.
fn mls_benches(c: &mut Criterion) {
    let mut group = c.benchmark_group("protocol_mls");
    group.sample_size(10);
    group.measurement_time(Duration::from_secs(5));

    let node = mk_node(ARTA_SIG_SEED_HEX, ARTA_ENC_SEED_HEX);
    let room = mk_room(ROOM_SIG_SEED_HEX);
    let inner =
        make_room_message(&node, &room.sig.pub_key, 1, &body(), vec![]).expect("room message");

    let inner_ts = inner.d.ts;
    let mut tc = inner_ts;
    group.bench_function("toloo_commit", |b| {
        b.iter(|| {
            tc += 1;
            wrap_commit(black_box(inner.clone()), black_box(&room), tc).expect("toloo commit")
        })
    });

    let commit = wrap_commit(inner, &room, inner_ts + 1).expect("toloo commit");
    group.bench_function("toloo_verify_commit", |b| {
        b.iter(|| verify_chain_uncached(black_box(&commit)))
    });

    group.bench_function("openmls_add_member", |b| {
        b.iter_batched(
            || mls::MlsCommitSetup::new().expect("mls setup"),
            |mut setup| setup.stage_add_member().expect("mls add member"),
            BatchSize::SmallInput,
        )
    });

    group.bench_function("openmls_merge_commit", |b| {
        b.iter_batched(
            || {
                let mut setup = mls::MlsCommitSetup::new().expect("mls setup");
                setup.stage_add_member().expect("mls add member");
                setup
            },
            |mut setup| setup.merge().expect("mls merge"),
            BatchSize::SmallInput,
        )
    });

    group.finish();
}

/// 1:1 private messages: Toloo static-static X25519 (cached pair key) +
/// ChaCha20-Poly1305, Signal Double Ratchet, Matrix Olm, Nostr NIP-44
/// (cached conversation key).
fn private_benches(c: &mut Criterion) {
    let mut group = c.benchmark_group("protocol_private");
    group.sample_size(10);
    group.measurement_time(Duration::from_secs(5));

    let content = payload_json();
    let payload = body();

    let (sender_pub, sender_priv) = x25519_generate();
    let sender_pub = base64url::encode(&sender_pub);
    let sender_priv = base64url::encode(&sender_priv);
    let (recipient_pub, _recipient_priv) = x25519_generate();
    let recipient_pub = base64url::encode(&recipient_pub);
    let pair_key = private::derive_pair_key(&sender_priv, &recipient_pub).expect("pair key");

    group.bench_function("toloo_pair_setup", |b| {
        b.iter(|| {
            private::derive_pair_key(black_box(&sender_priv), black_box(&recipient_pub))
                .expect("pair key")
        })
    });

    group.bench_function("toloo_encrypt", |b| {
        b.iter(|| {
            private::encrypt_private_v2_with_key(
                black_box(&content),
                black_box(&sender_pub),
                black_box(&recipient_pub),
                black_box(&pair_key),
            )
            .expect("encrypt")
        })
    });

    group.bench_function("toloo_decrypt", |b| {
        b.iter_batched(
            || {
                private::encrypt_private_v2_with_key(
                    &content,
                    &sender_pub,
                    &recipient_pub,
                    &pair_key,
                )
                .expect("encrypt")
            },
            |ciphertext| {
                private::decrypt_private_v2_with_key(
                    black_box(&ciphertext),
                    black_box(&recipient_pub),
                    black_box(&pair_key),
                )
                .expect("decrypt")
            },
            BatchSize::SmallInput,
        )
    });

    group.bench_function("signal_setup", |b| {
        b.iter_batched(
            || {
                rt().block_on(signal::SignalPrepared::new())
                    .expect("prepare")
            },
            |mut prepared| rt().block_on(prepared.establish()).expect("x3dh"),
            BatchSize::SmallInput,
        )
    });

    // Receiver's first message: PreKeySignalMessage processing establishes the
    // inbound session and decrypts in one call.
    group.bench_function("signal_inbound", |b| {
        b.iter_batched(
            || {
                let mut pair = rt()
                    .block_on(signal::SignalPair::new())
                    .expect("signal pair");
                let first = rt()
                    .block_on(pair.encrypt(black_box(payload.as_bytes())))
                    .expect("encrypt");
                (pair, first)
            },
            |(mut pair, first)| {
                rt().block_on(pair.decrypt(black_box(&first)))
                    .expect("inbound decrypt")
            },
            BatchSize::SmallInput,
        )
    });

    let mut signal_pair = rt()
        .block_on(signal::SignalPair::new())
        .expect("signal pair");
    rt().block_on(signal_pair.complete_handshake())
        .expect("signal handshake");
    group.bench_function("signal_encrypt", |b| {
        b.iter(|| {
            rt().block_on(signal_pair.encrypt(black_box(payload.as_bytes())))
                .expect("encrypt")
        })
    });

    group.bench_function("signal_decrypt", |b| {
        b.iter_batched(
            || {
                let mut pair = rt()
                    .block_on(signal::SignalPair::new())
                    .expect("signal pair");
                rt().block_on(pair.complete_handshake()).expect("handshake");
                let ciphertext = rt()
                    .block_on(pair.encrypt(black_box(payload.as_bytes())))
                    .expect("encrypt");
                (pair, ciphertext)
            },
            |(mut pair, ciphertext)| {
                rt().block_on(pair.decrypt(black_box(&ciphertext)))
                    .expect("decrypt")
            },
            BatchSize::SmallInput,
        )
    });

    group.bench_function("olm_setup", |b| {
        b.iter_batched(
            matrix::OlmSetup::new,
            |setup| setup.create_outbound().expect("olm session"),
            BatchSize::SmallInput,
        )
    });

    // Receiver's first message: inbound session creation plus decryption.
    group.bench_function("olm_inbound", |b| {
        b.iter_batched(
            || {
                let mut pair = matrix::OlmPair::new().expect("olm pair");
                let first = pair
                    .encrypt(black_box(payload.as_bytes()))
                    .expect("encrypt");
                (pair, first)
            },
            |(mut pair, first)| pair.decrypt(black_box(&first)).expect("inbound decrypt"),
            BatchSize::SmallInput,
        )
    });

    let mut olm_pair = matrix::OlmPair::new().expect("olm pair");
    olm_pair.complete_handshake().expect("olm handshake");
    group.bench_function("olm_encrypt", |b| {
        b.iter(|| {
            olm_pair
                .encrypt(black_box(payload.as_bytes()))
                .expect("encrypt")
        })
    });

    group.bench_function("olm_decrypt", |b| {
        b.iter_batched(
            || {
                let mut pair = matrix::OlmPair::new().expect("olm pair");
                pair.complete_handshake().expect("olm handshake");
                let ciphertext = pair
                    .encrypt(black_box(payload.as_bytes()))
                    .expect("encrypt");
                (pair, ciphertext)
            },
            |(mut pair, ciphertext)| pair.decrypt(black_box(&ciphertext)).expect("decrypt"),
            BatchSize::SmallInput,
        )
    });

    let nostr_pair = nostr::NostrPair::new();
    let nostr_key = nostr_pair.conversation_key().expect("nostr pair key");

    group.bench_function("nostr_pair_setup", |b| {
        b.iter(|| nostr_pair.conversation_key().expect("pair key"))
    });

    group.bench_function("nostr_encrypt", |b| {
        b.iter(|| {
            nostr_pair
                .encrypt_cached(black_box(&nostr_key), black_box(payload.as_bytes()))
                .expect("encrypt")
        })
    });

    let nostr_ciphertext = nostr_pair
        .encrypt_cached(&nostr_key, payload.as_bytes())
        .expect("encrypt");
    group.bench_function("nostr_decrypt", |b| {
        b.iter(|| {
            nostr_pair
                .decrypt_cached(black_box(&nostr_key), black_box(&nostr_ciphertext))
                .expect("decrypt")
        })
    });

    group.finish();
}

criterion_group!(
    benches,
    canonical_benches,
    verify_benches,
    parse_benches,
    build_benches,
    crypto_benches,
    mls_benches,
    private_benches
);
criterion_main!(benches);
