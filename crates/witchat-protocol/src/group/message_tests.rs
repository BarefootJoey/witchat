use super::*;

fn envelope(ciphertext_len: usize) -> GroupMessageEnvelope {
    GroupMessageEnvelope {
        group_id: [1; GROUP_ID_LEN],
        epoch: 2,
        nonce: [3; NONCE_LEN],
        ciphertext: vec![4; ciphertext_len],
        silent_telemetry: false,
    }
}

#[test]
fn has_body_needs_more_than_the_tag() {
    assert!(!envelope(TAG_LEN).has_body());
    assert!(envelope(TAG_LEN + 1).has_body());
}

#[test]
fn silent_flag_is_only_the_byte_one() {
    let loud = envelope(20).encode().unwrap();
    let mut silent = envelope(20);
    silent.silent_telemetry = true;
    assert_eq!(GroupMessageEnvelope::decode(&silent.encode().unwrap()), Some(silent));
    for value in [&[0x00][..], &[0x02], &[0x01, 0x01], &[]] {
        let mut wire = loud.clone();
        put(&mut wire, E_SILENT, value).unwrap();
        assert!(!GroupMessageEnvelope::decode(&wire).unwrap().silent_telemetry, "{value:?}");
    }
}

#[test]
fn nostr_binding_content_is_domain_then_both_keys() {
    let content = nostr_binding_content(&[0xAA; 32], &[0xBB; 32]);
    assert_eq!(content, [NOSTR_BINDING_DOMAIN, &[0xAA; 32], &[0xBB; 32]].concat());
    assert_eq!(&content[..27], b"bitchat-group-nostr-bind-v1");
}

#[test]
fn crew_telemetry_content_length_prefixes_each_part() {
    let content = crew_telemetry_signing_content(&[1; 16], 0x0203, "m", 0x0405, Some(&[7; 15]), None).unwrap();
    let want =
        [&b"bitchat-crew-v1"[..], &[1; 16], &[0, 0, 2, 3], b"m", &[0, 0, 0, 0, 0, 0, 4, 5], &[15], &[7; 15], &[0]]
            .concat();
    assert_eq!(content, want);
    assert!(crew_telemetry_signing_content(&[1; 16], 0, "m", 0, None, Some(&[0; 256])).is_none());
    assert!(crew_telemetry_signing_content(&[1; 16], 0, "m", 0, None, Some(&[0; 255])).is_some());
}
