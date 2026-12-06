/// Cross-implementation test vector verification (spec §Appendix E).
///
/// Each test corresponds to a section of E-test-vectors.md and verifies
/// the reference implementation produces the expected deterministic outputs.
/// Any correct Toloo v0.2 implementation given the same inputs MUST produce
/// identical outputs.
use toloo_lib::base64url;
use toloo_lib::canonical::canonical_bytes;
use toloo_lib::crypto::{ed25519_pub_from_seed, sha256, x25519_shared_secret};
use toloo_lib::envelope::{depth, innermost, verify_chain};
use toloo_lib::ids::eid;
use toloo_lib::pow::count_leading_zero_bits;
use toloo_lib::private::{
    decrypt_private, decrypt_private_v2_with_key, derive_pair_key, PrivateCiphertextV2,
};
use toloo_lib::vectors::{
    hex_to_bytes, mk_node, mk_room, VectorSet, ARTA_ENC_SEED_HEX, ARTA_SIG_SEED_HEX,
    BABAK_ENC_SEED_HEX, BABAK_SIG_SEED_HEX, EPH_PRIV_SEED_HEX, MITHRA_ENC_SEED_HEX,
    MITHRA_SIG_SEED_HEX, ROOM_SIG_SEED_HEX, V2_SALT_HEX,
};

// Shared fixture: compute once, test many
fn vectors() -> VectorSet {
    VectorSet::compute().expect("VectorSet::compute failed")
}

// ---- §E.2 Identity ----

#[test]
fn e2_arta_sig_pub_derived_from_seed() {
    let seed = hex_to_bytes(ARTA_SIG_SEED_HEX);
    let pub_bytes = ed25519_pub_from_seed(&seed).unwrap();
    let v = vectors();
    assert_eq!(toloo_lib::hex::encode(&pub_bytes), v.arta.sig_pub_hex);
    assert_eq!(base64url::encode(&pub_bytes), v.arta.sig_pub_b64);
    assert_eq!(
        v.arta.sig_pub_b64.len(),
        43,
        "Ed25519 pub = 43 base64url chars"
    );
}

#[test]
fn e2_babak_sig_pub_derived_from_seed() {
    let seed = hex_to_bytes(BABAK_SIG_SEED_HEX);
    let pub_bytes = ed25519_pub_from_seed(&seed).unwrap();
    let v = vectors();
    assert_eq!(toloo_lib::hex::encode(&pub_bytes), v.babak.sig_pub_hex);
}

#[test]
fn e2_room_has_no_enc_key() {
    let v = vectors();
    assert!(v.room.enc_pub_hex.is_none());
    assert!(v.room.enc_pub_b64.is_none());
}

#[test]
fn e2_enc_pub_length() {
    let v = vectors();
    for node in [&v.arta, &v.babak, &v.mithra, &v.relay] {
        let enc_b64 = node.enc_pub_b64.as_ref().unwrap();
        assert_eq!(
            enc_b64.len(),
            43,
            "X25519 pub = 43 base64url chars: {enc_b64}"
        );
    }
}

// ---- §E.3 Canonical JSON ----

#[test]
fn e3_1_key_ordering() {
    let v = vectors();
    assert_eq!(
        v.e3_1_canonical,
        r#"{"n":"ARTA_SIG","t":"room.message","ts":1710000000000,"v":"0.2"}"#
    );
}

#[test]
fn e3_2_nested_objects() {
    let v = vectors();
    assert_eq!(
        v.e3_2_canonical,
        r#"{"env":{"d":{"c":{"body":"hello","ch":1},"n":"ARTA_SIG","r":"ROOM_SIG","t":"room.message","ts":1710000000000,"v":"0.2"},"p":"INNER_SIG"},"n":"ROOM_SIG","t":"commit","tc":1710000100000,"ts":1710000100000,"v":"0.2"}"#
    );
}

#[test]
fn e3_3_unicode_preserved() {
    let v = vectors();
    // UTF-8 characters outside ASCII are preserved as-is (not escaped).
    assert_eq!(
        v.e3_3_canonical,
        "{\"c\":{\"body\":\"سلام\"},\"n\":\"TEST\",\"t\":\"room.message\",\"ts\":0,\"v\":\"0.2\"}"
    );
    assert!(
        v.e3_3_canonical.contains("سلام"),
        "Arabic chars must not be escaped"
    );
}

#[test]
fn e3_4_numbers() {
    let v = vectors();
    assert_eq!(
        v.e3_4_canonical,
        r#"{"c":{"a":0,"b":-1,"c":1.5,"d":100},"n":"X","t":"test","ts":1710000000000,"v":"0.2"}"#
    );
}

#[test]
fn e3_5_empty_null_values() {
    let v = vectors();
    assert_eq!(
        v.e3_5_canonical,
        r#"{"c":{"bool":true,"empty":"","list":[],"null_val":null,"obj":{}},"n":"X","t":"test","ts":0,"v":"0.2"}"#
    );
}

// ---- §E.4 Envelope Signing ----

#[test]
fn e4_1_canonical_and_signature() {
    let v = vectors();
    // Canonical hex must be non-empty and valid UTF-8.
    assert!(!v.e4_1_canonical_hex.is_empty());
    // Signature must be 86 base64url chars (64 bytes).
    assert_eq!(v.e4_1_sig_b64.len(), 86, "Ed25519 sig = 86 base64url chars");
    // Hex and b64 must encode the same bytes.
    let from_hex = toloo_lib::hex::decode(&v.e4_1_sig_hex).unwrap();
    let from_b64 = base64url::decode(&v.e4_1_sig_b64).unwrap();
    assert_eq!(from_hex, from_b64);
}

#[test]
fn e4_1_envelope_verifies() {
    let v = vectors();
    verify_chain(&v.e4_1_envelope).expect("depth-1 envelope must verify");
}

#[test]
fn e4_1_tampered_body_fails() {
    let mut env = vectors().e4_1_envelope.clone();
    // Modify body without re-signing.
    env.d.c = Some(serde_json::json!({"ch": 0, "body": "Hello, world!!"}));
    assert!(
        verify_chain(&env).is_err(),
        "tampered body must fail verification"
    );
}

#[test]
fn e4_1_tampered_sig_fails() {
    let mut env = vectors().e4_1_envelope.clone();
    env.p = "a".repeat(86);
    assert!(
        verify_chain(&env).is_err(),
        "tampered sig must fail verification"
    );
}

#[test]
fn e4_1_depth_is_1() {
    let v = vectors();
    assert_eq!(depth(&v.e4_1_envelope), 1);
}

// ---- §E.5 Depth-2 Commit ----

#[test]
fn e5_1_commit_verifies_both_layers() {
    let v = vectors();
    verify_chain(&v.e5_1_commit).expect("depth-2 commit must verify");
}

#[test]
fn e5_1_depth_is_2() {
    let v = vectors();
    assert_eq!(depth(&v.e5_1_commit), 2);
}

#[test]
fn e5_1_outer_signer_is_room() {
    let v = vectors();
    let room = mk_room(ROOM_SIG_SEED_HEX);
    assert_eq!(v.e5_1_commit.d.n, room.sig.pub_key);
    assert_eq!(v.e5_1_commit.d.t, "commit");
}

#[test]
fn e5_1_inner_signer_is_arta() {
    let v = vectors();
    let arta = mk_node(ARTA_SIG_SEED_HEX, ARTA_ENC_SEED_HEX);
    let inner = innermost(&v.e5_1_commit);
    assert_eq!(inner.d.n, arta.sig.pub_key);
    assert_eq!(inner.d.t, "room.message");
}

#[test]
fn e5_1_signer_alternation() {
    let v = vectors();
    let outer_n = &v.e5_1_commit.d.n;
    let inner_n = &innermost(&v.e5_1_commit).d.n;
    assert_ne!(outer_n, inner_n, "depth-1 and depth-2 signers must differ");
    // Outer signer (room) == inner's d.r
    assert_eq!(
        Some(outer_n.as_str()),
        innermost(&v.e5_1_commit).d.r.as_deref()
    );
}

#[test]
fn e5_1_tc_is_commit_timestamp() {
    let v = vectors();
    assert_eq!(v.e5_1_commit.d.tc, Some(1710000100000));
    assert_eq!(v.e5_1_commit.d.ts, 1710000100000);
}

// ---- §E.6 Envelope Identity ----

#[test]
fn e6_1_eid_stable_across_depths() {
    let v = vectors();
    // eid of depth-2 == eid of its inner depth-1
    let eid_d1 = eid(&v.e4_1_envelope);
    let eid_d2 = eid(&v.e5_1_commit);
    assert_eq!(eid_d1, eid_d2, "eid must be stable across depths");
    assert_eq!(eid_d1, v.e6_1_eid);
}

#[test]
fn e6_1_eid_format_channel_prefixed() {
    let v = vectors();
    // Room message eid: ch:ts:n
    assert!(
        v.e6_1_eid.starts_with("1:"),
        "room eid starts with channel: {}",
        v.e6_1_eid
    );
    assert!(
        v.e6_1_eid.contains("1710000000000"),
        "eid contains timestamp"
    );
}

#[test]
fn e6_3_datum_id_differs_between_depths() {
    let v = vectors();
    assert_ne!(
        v.e6_3_datum_id_d1, v.e6_3_datum_id_d2,
        "datum_id changes when envelope is wrapped"
    );
    // datum_id is a SHA-256 hex string (64 hex chars)
    assert_eq!(v.e6_3_datum_id_d1.len(), 64);
    assert_eq!(v.e6_3_datum_id_d2.len(), 64);
}

#[test]
fn e6_3_datum_id_is_canonical_sha256() {
    let v = vectors();
    let env_val = serde_json::to_value(&v.e4_1_envelope).unwrap();
    let canonical = canonical_bytes(&env_val).unwrap();
    let hash = sha256(&canonical);
    assert_eq!(toloo_lib::hex::encode(hash), v.e6_3_datum_id_d1);
}

// ---- §E.7 Private Message Encryption ----

#[test]
fn e7_eph_pub_length() {
    let v = vectors();
    let pub_bytes = toloo_lib::hex::decode(&v.e7_eph_pub_hex).unwrap();
    assert_eq!(pub_bytes.len(), 32);
    assert_eq!(v.e7_eph_pub_b64.len(), 43);
}

#[test]
fn e7_shared_secret_deterministic() {
    let v = vectors();
    let babak = mk_node(BABAK_SIG_SEED_HEX, BABAK_ENC_SEED_HEX);
    let eph_priv = hex_to_bytes(EPH_PRIV_SEED_HEX);
    let babak_enc_pub = base64url::decode(&babak.enc.pub_key).unwrap();
    let shared = x25519_shared_secret(&eph_priv, &babak_enc_pub).unwrap();
    assert_eq!(toloo_lib::hex::encode(&shared), v.e7_shared_hex);
}

#[test]
fn e7_key_nonce_lengths() {
    let v = vectors();
    let key_bytes = toloo_lib::hex::decode(&v.e7_key_hex).unwrap();
    let nonce_bytes = toloo_lib::hex::decode(&v.e7_nonce_hex).unwrap();
    assert_eq!(key_bytes.len(), 32, "ChaCha20 key = 32 bytes");
    assert_eq!(nonce_bytes.len(), 12, "ChaCha20 nonce = 12 bytes");
}

#[test]
fn e7_decrypt_recovers_plaintext() {
    let v = vectors();
    let babak = mk_node(BABAK_SIG_SEED_HEX, BABAK_ENC_SEED_HEX);
    let cipher = toloo_lib::private::PrivateCiphertext {
        eph: v.e7_eph_pub_b64.clone(),
        encrypted: v.e7_ciphertext_b64.clone(),
    };
    let plaintext = decrypt_private(&cipher, &babak.enc.priv_key, &babak.enc.pub_key).unwrap();
    assert_eq!(plaintext["body"], "Hello Babak");
}

#[test]
fn e7_tampered_ciphertext_fails() {
    let v = vectors();
    let babak = mk_node(BABAK_SIG_SEED_HEX, BABAK_ENC_SEED_HEX);
    let mut bad_ct = base64url::decode(&v.e7_ciphertext_b64).unwrap();
    bad_ct[0] ^= 0xff; // flip first byte
    let cipher = toloo_lib::private::PrivateCiphertext {
        eph: v.e7_eph_pub_b64.clone(),
        encrypted: base64url::encode(&bad_ct),
    };
    assert!(decrypt_private(&cipher, &babak.enc.priv_key, &babak.enc.pub_key).is_err());
}

#[test]
fn e7_v2_fixed_salt_vector_round_trips() {
    let v = vectors();
    let arta = mk_node(ARTA_SIG_SEED_HEX, ARTA_ENC_SEED_HEX);
    let babak = mk_node(BABAK_SIG_SEED_HEX, BABAK_ENC_SEED_HEX);

    assert_eq!(v.e7_v2_salt_hex, V2_SALT_HEX);
    assert_eq!(v.e7_v2_salt_b64.len(), 43);
    assert_eq!(
        v.e7_v2_envelope.d.t, "private.message",
        "vector envelope type"
    );
    assert_eq!(v.e7_v2_envelope.d.to, Some(babak.sig.pub_key.clone()));
    verify_chain(&v.e7_v2_envelope).expect("v2 vector envelope must verify");

    let content = v.e7_v2_envelope.d.c.as_ref().expect("private content");
    assert_eq!(content["v"], 2);
    assert_eq!(content["from"], arta.enc.pub_key);
    assert_eq!(content["salt"], v.e7_v2_salt_b64);
    assert_eq!(content["encrypted"], v.e7_v2_ciphertext_b64);

    let recv_key = derive_pair_key(&babak.enc.priv_key, &arta.enc.pub_key).unwrap();
    assert_eq!(
        toloo_lib::hex::encode(recv_key),
        v.e7_v2_pair_key_hex,
        "both directions derive the same pair key"
    );
    let cipher = PrivateCiphertextV2 {
        from: arta.enc.pub_key.clone(),
        salt: v.e7_v2_salt_b64.clone(),
        encrypted: v.e7_v2_ciphertext_b64.clone(),
    };
    let plaintext = decrypt_private_v2_with_key(&cipher, &babak.enc.pub_key, &recv_key).unwrap();
    assert_eq!(plaintext["body"], "Hello Bob (v2)");
}

#[test]
fn e7_v2_reference_values_are_stable() {
    let v = vectors();
    assert_eq!(
        v.e7_v2_shared_hex,
        "8e7d0212571ca64e4ea96e8bfcd2f9dada3a677533c501590d3d8744463ac11f"
    );
    assert_eq!(
        v.e7_v2_pair_key_hex,
        "e53dde28c60281e32e7493d8ef7af0f588e7941d14ca5111f5d50d34d42f26a2"
    );
    assert_eq!(
        v.e7_v2_salt_hash_hex,
        "b3b5c38a1bb93b01c42b92ba23415f3761e6a8d0a2102e615ae0cfc563390df8"
    );
    assert_eq!(
        v.e7_v2_key_hex,
        "5667092739b27807360a8a40f60d864aa432509a6010853330f0ac3a9631abff"
    );
    assert_eq!(v.e7_v2_nonce_hex, "da131b196d95b55a4071b5e7");
    assert_eq!(
        v.e7_v2_plaintext_hex,
        "7b22626f6479223a2248656c6c6f20426f622028763229227d"
    );
    assert_eq!(
        v.e7_v2_ciphertext_hex,
        "1f7411e58b42b1c5d4fdc63b63303350afb0d96dfab42fc7672657a6129aa39fab3f25ed42bcd460a7"
    );
    assert_eq!(
        v.e7_v2_ciphertext_b64,
        "H3QR5YtCscXU_cY7YzAzUK-w2W36tC_HZyZXphKao5-rPyXtQrzUYKc"
    );
    assert_eq!(
        v.e7_v2_envelope.p,
        "1CExSAZcXabHK6qPhGwfugkS9mbUuhPCbbIxxfuEH5C-bHqoez2wpURFb6yilBu12Cn_WNQTr-mFPDRroFd8DA"
    );
}

#[test]
fn e7_v2_tampered_ciphertext_fails() {
    let v = vectors();
    let babak = mk_node(BABAK_SIG_SEED_HEX, BABAK_ENC_SEED_HEX);
    let arta = mk_node(ARTA_SIG_SEED_HEX, ARTA_ENC_SEED_HEX);
    let mut bad_ct = base64url::decode(&v.e7_v2_ciphertext_b64).unwrap();
    bad_ct[0] ^= 0xff;
    let cipher = PrivateCiphertextV2 {
        from: arta.enc.pub_key.clone(),
        salt: v.e7_v2_salt_b64.clone(),
        encrypted: base64url::encode(&bad_ct),
    };
    let pair = derive_pair_key(&babak.enc.priv_key, &arta.enc.pub_key).unwrap();
    assert!(decrypt_private_v2_with_key(&cipher, &babak.enc.pub_key, &pair).is_err());
}

// ---- §E.9 Proof of Work ----

#[test]
fn e9_winning_nonce_produces_16_leading_zero_bits() {
    let v = vectors();
    let hash_bytes = toloo_lib::hex::decode(&v.e9_winning_hash_hex).unwrap();
    let hash_array: [u8; 32] = hash_bytes.try_into().unwrap();
    let zeros = count_leading_zero_bits(&hash_array);
    assert!(
        zeros >= 16,
        "winning nonce hash must have >=16 leading zero bits, got {zeros}"
    );
}

#[test]
fn e9_leading_zero_bit_cases() {
    // §E.9.2 reference table
    let cases: Vec<(&str, u32)> = vec![
        ("00000000", 32),
        ("0000ffff", 16),
        ("00ffffff", 8),
        ("0fffffff", 4),
        ("7fffffff", 1),
        ("80000000", 0),
        ("ffffffff", 0),
    ];
    for (hex_prefix, expected_min) in cases {
        let mut hash = [0u8; 32];
        let prefix_bytes = toloo_lib::hex::decode(hex_prefix).unwrap();
        hash[..prefix_bytes.len()].copy_from_slice(&prefix_bytes);
        let got = count_leading_zero_bits(&hash);
        assert!(
            got >= expected_min,
            "hash {hex_prefix}... expected >= {expected_min} leading zeros, got {got}"
        );
        if hex_prefix == "80000000" || hex_prefix == "ffffffff" {
            assert_eq!(got, 0, "must be exactly 0 for {hex_prefix}");
        }
        if hex_prefix == "7fffffff" {
            assert_eq!(got, 1, "must be exactly 1 for {hex_prefix}");
        }
    }
}

// ---- §E.10 Membership Reconstruction ----

#[test]
fn e10_basic_membership_sequence() {
    use toloo_lib::envelope::wrap_commit;
    use toloo_lib::events::{make_room_join, make_room_leave};
    use toloo_lib::pool::Pool;

    let pool = Pool::memory().unwrap();
    let mithra = mk_node(MITHRA_SIG_SEED_HEX, MITHRA_ENC_SEED_HEX);
    let room = mk_room(ROOM_SIG_SEED_HEX);

    let arta = mk_node(ARTA_SIG_SEED_HEX, ARTA_ENC_SEED_HEX);
    let babak = mk_node(BABAK_SIG_SEED_HEX, BABAK_ENC_SEED_HEX);
    let dave_seed = "ccddee11223344ccddee11223344ccddee11223344ccddee11223344ccddee11";
    let dave_enc_seed = "ddee11223344ccddee11223344ccddee11223344ccddee11223344ccddee1122";
    let dave = mk_node(dave_seed, dave_enc_seed);

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    // Authored events use their own wall-clock timestamp; leave headroom so the
    // commit timestamp cannot land one millisecond behind them.
    let mut tc = now + 60_000;
    let commit = |env, tc| wrap_commit(env, &room, tc).unwrap();

    // seq 1: Arta joins
    pool.put(&commit(
        make_room_join(&arta, &room.sig.pub_key, None).unwrap(),
        tc,
    ))
    .unwrap();
    tc += 100000;
    // seq 2: Babak joins
    pool.put(&commit(
        make_room_join(&babak, &room.sig.pub_key, None).unwrap(),
        tc,
    ))
    .unwrap();
    tc += 100000;
    // seq 3: Mithra joins
    pool.put(&commit(
        make_room_join(&mithra, &room.sig.pub_key, None).unwrap(),
        tc,
    ))
    .unwrap();
    tc += 100000;
    // seq 4: Babak leaves
    pool.put(&commit(
        make_room_leave(&babak, &room.sig.pub_key).unwrap(),
        tc,
    ))
    .unwrap();
    tc += 100000;
    // seq 5: Mithra bans Arta
    let ban = toloo_lib::envelope::make_envelope(
        "room.ban",
        Some(serde_json::json!({"r": room.sig.pub_key, "banned": arta.sig.pub_key})),
        &mithra,
        Some(toloo_lib::envelope::DatumBodyExtra {
            r: Some(room.sig.pub_key.clone()),
            to: None,
            tc: None,
            exp: None,
            nonce: None,
        }),
    )
    .unwrap();
    pool.put(&commit(ban, tc)).unwrap();
    tc += 100000;
    // seq 6: Dave joins
    pool.put(&commit(
        make_room_join(&dave, &room.sig.pub_key, None).unwrap(),
        tc,
    ))
    .unwrap();

    let state = pool.build_membership(&room.sig.pub_key).unwrap();
    assert!(
        state.members.contains(&mithra.sig.pub_key),
        "Mithra should be member"
    );
    assert!(
        state.members.contains(&dave.sig.pub_key),
        "Dave should be member"
    );
    assert!(
        !state.members.contains(&arta.sig.pub_key),
        "Arta should be banned out"
    );
    assert!(!state.members.contains(&babak.sig.pub_key), "Babak left");
    assert!(
        state.banned.contains(&arta.sig.pub_key),
        "Arta should be in banned set"
    );
}

#[test]
fn e10_unban_then_rejoin() {
    use toloo_lib::envelope::{make_envelope, wrap_commit, DatumBodyExtra};
    use toloo_lib::events::make_room_join;
    use toloo_lib::pool::Pool;

    let pool = Pool::memory().unwrap();
    let mithra = mk_node(MITHRA_SIG_SEED_HEX, MITHRA_ENC_SEED_HEX);
    let room = mk_room(ROOM_SIG_SEED_HEX);
    let arta = mk_node(ARTA_SIG_SEED_HEX, ARTA_ENC_SEED_HEX);
    let commit = |env, tc| wrap_commit(env, &room, tc).unwrap();

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    // Authored events use their own wall-clock timestamp; leave headroom so the
    // commit timestamp cannot land one millisecond behind them.
    let mut tc = now + 60_000;

    // Ban Arta
    let ban = make_envelope(
        "room.ban",
        Some(serde_json::json!({"r": room.sig.pub_key, "banned": arta.sig.pub_key})),
        &mithra,
        Some(DatumBodyExtra {
            r: Some(room.sig.pub_key.clone()),
            to: None,
            tc: None,
            exp: None,
            nonce: None,
        }),
    )
    .unwrap();
    pool.put(&commit(ban, tc)).unwrap();
    tc += 100000;

    // Unban Arta
    let unban = make_envelope(
        "room.unban",
        Some(serde_json::json!({"r": room.sig.pub_key, "unbanned": arta.sig.pub_key})),
        &mithra,
        Some(DatumBodyExtra {
            r: Some(room.sig.pub_key.clone()),
            to: None,
            tc: None,
            exp: None,
            nonce: None,
        }),
    )
    .unwrap();
    pool.put(&commit(unban, tc)).unwrap();
    tc += 100000;

    // Arta rejoins
    pool.put(&commit(
        make_room_join(&arta, &room.sig.pub_key, None).unwrap(),
        tc,
    ))
    .unwrap();

    let state = pool.build_membership(&room.sig.pub_key).unwrap();
    assert!(
        state.members.contains(&arta.sig.pub_key),
        "Arta should be a member after unban+rejoin"
    );
    assert!(state.banned.is_empty(), "banned set should be empty");
}

// ---- §E.11 Room Rule Evaluation ----

#[test]
fn e11_last_matching_rule_wins() {
    use toloo_lib::rules::RuleSet;

    let arta = mk_node(ARTA_SIG_SEED_HEX, ARTA_ENC_SEED_HEX);
    let babak = mk_node(BABAK_SIG_SEED_HEX, BABAK_ENC_SEED_HEX);

    // Rule format: "allow": "*" = anyone, "deny": [key] = specific deny.
    // Last matching rule wins. Arta is denied by the second rule; Babak only hits the first.
    let rules = serde_json::json!([
        {"t": "post", "allow": "*"},
        {"t": "post", "deny": [arta.sig.pub_key]}
    ]);
    let rs = RuleSet::from_json(&rules);

    assert!(
        !rs.can_post_node(&arta.sig.pub_key, &[]),
        "Arta denied by last matching rule"
    );
    assert!(
        rs.can_post_node(&babak.sig.pub_key, &[]),
        "Babak allowed by wildcard rule"
    );
}

#[test]
fn e11_rate_limit_rule() {
    use toloo_lib::rules::RuleSet;

    let rules = serde_json::json!([
        {"t": "rate_limit", "who": "*", "max": 10, "window": 60000}
    ]);
    let rs = RuleSet::from_json(&rules);
    let arta = mk_node(ARTA_SIG_SEED_HEX, ARTA_ENC_SEED_HEX);

    // 9 events in window: at 9, max is 10 → allowed
    assert!(
        rs.check_rate_limit(&arta.sig.pub_key, 9),
        "9 events allows one more (9 <= 10)"
    );
    // 11 events in window: over limit → denied
    assert!(
        !rs.check_rate_limit(&arta.sig.pub_key, 11),
        "11 events in window = over limit, denied (11 > 10)"
    );
}

// ---- §E.13 Base64url Encoding ----

#[test]
fn e13_encoding_cases() {
    let v = vectors();
    let expected = vec![
        (vec![], ""),
        (vec![0x00u8], "AA"),
        (vec![0xffu8], "_w"),
        (vec![0x00u8, 0xff], "AP8"),
        (vec![0xde, 0xad, 0xbe, 0xef], "3q2-7w"),
    ];

    for (input_bytes, expected_b64) in &expected {
        let got = base64url::encode(input_bytes);
        assert_eq!(
            &got,
            expected_b64,
            "base64url({}) = {expected_b64}",
            toloo_lib::hex::encode(input_bytes)
        );
    }

    // 32 zero bytes → 43-character base64url
    let zeros = base64url::encode(&[0u8; 32]);
    assert_eq!(zeros.len(), 43);
    assert_eq!(zeros, "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA");

    // vector set cases match
    for (hex_in, expected_out) in &v.e13_cases {
        if hex_in.is_empty() {
            assert!(expected_out.is_empty());
            continue;
        }
        let bytes = toloo_lib::hex::decode(hex_in).unwrap();
        let got = base64url::encode(&bytes);
        assert_eq!(&got, expected_out, "mismatch for hex {hex_in}");
    }
}

#[test]
fn e13_roundtrip() {
    let inputs: &[&[u8]] = &[
        b"",
        &[0x00],
        &[0xff],
        &[0xde, 0xad, 0xbe, 0xef],
        &[0u8; 32],
        &[0u8; 64],
    ];
    for input in inputs {
        let encoded = base64url::encode(input);
        let decoded = base64url::decode(&encoded).unwrap();
        assert_eq!(&decoded, input, "base64url roundtrip failed");
    }
}

#[test]
fn e13_no_padding_chars() {
    let cases = &[b"a".as_ref(), b"ab", b"abc", b"abcd"];
    for input in cases {
        let encoded = base64url::encode(input);
        assert!(
            !encoded.contains('='),
            "base64url must not contain padding: {encoded}"
        );
        assert!(
            !encoded.contains('+'),
            "base64url must not contain +: {encoded}"
        );
        assert!(
            !encoded.contains('/'),
            "base64url must not contain /: {encoded}"
        );
    }
}

// ---- §E.14 Canonical Envelope Ordering ----

#[test]
fn e14_envelope_canonical_d_before_p() {
    let v = vectors();
    let env_val = serde_json::to_value(&v.e4_1_envelope).unwrap();
    let canonical = canonical_bytes(&env_val).unwrap();
    let s = std::str::from_utf8(&canonical).unwrap();
    assert!(
        s.starts_with("{\"d\":"),
        "canonical envelope must start with {{\"d\": — got: {s}"
    );
}
