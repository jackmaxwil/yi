//! Fixtures are files `yi serve --relay` and `yi host pair` wrote in a real pairing through a
//! relay, scrubbed: the private key and the paired laptop key are replaced, the machine renamed `laptop`.

use yi_types::pairing::{
    KeyFile, NoiseKey, PairCodeResult, PairedClients, PairingCode, PushDevices, PushKind,
    PushMessage,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn the_key_and_paired_files_round_trip_byte_for_byte() -> TestResult {
    let key = include_str!("fixtures/pairing-key-file-v1.json");
    let parsed: KeyFile = serde_json::from_str(key)?;
    assert_eq!(
        parsed.public.hex(),
        "24541ee9116cba3eb67c1e0d6078f4d5113c0d57207df06829cf22583ba8f535"
    );
    assert_eq!(serde_json::to_string_pretty(&parsed)?, key);
    let paired = include_str!("fixtures/pairing-paired-clients-v1.json");
    let parsed: PairedClients = serde_json::from_str(paired)?;
    let laptop = parsed.clients.get("laptop").ok_or("no laptop entry")?;
    assert_eq!(laptop.paired_ms, 1_796_782_967_054);
    assert_eq!(serde_json::to_string_pretty(&parsed)?, paired);
    Ok(())
}

/// `push.json` is the file a real daemon wrote for a `_yi/push_register` through a relay, and each
/// message is the body its gateway caught, with the machine renamed; a gateway parses the body.
/// v3 is a named session's body, v2 a body with no name, v1 one from before the name was cut.
#[test]
fn the_push_file_and_the_gateways_body_round_trip_byte_for_byte() -> TestResult {
    let file = include_str!("fixtures/pairing-push-devices-v1.json");
    let parsed: PushDevices = serde_json::from_str(file)?;
    let phone = parsed.devices.get("phone").ok_or("no phone entry")?;
    assert_eq!(phone.environment, "sandbox");
    assert_eq!(serde_json::to_string_pretty(&parsed)?, file);
    let named = include_str!("fixtures/pairing-push-message-v3.json");
    let parsed: PushMessage = serde_json::from_str(named)?;
    assert_eq!(parsed.session_name.as_deref(), Some("sleeper"));
    assert_eq!(serde_json::to_string(&parsed)?, named);
    for body in [
        include_str!("fixtures/pairing-push-message-v2.json"),
        include_str!("fixtures/pairing-push-message-v1.json"),
    ] {
        let parsed: PushMessage = serde_json::from_str(body)?;
        assert_eq!(parsed.kind, PushKind::Done);
        assert_eq!(serde_json::to_string(&parsed)?, body);
    }
    let newer: PushKind = serde_json::from_str(r#""nudge""#)?;
    assert_eq!(newer, PushKind::Other("nudge".to_owned()));
    assert_eq!(serde_json::to_string(&newer)?, r#""nudge""#);
    Ok(())
}

#[test]
fn the_pair_code_answer_parses_and_shows_in_groups_of_three() -> TestResult {
    let answer: PairCodeResult =
        serde_json::from_str(include_str!("fixtures/pair-code-result-v1.json"))?;
    assert_eq!(answer.expires_in_secs, 600);
    assert_eq!(answer.code.to_string(), "R1G-1VB-JR0-PCQ-GA2");
    Ok(())
}

#[test]
fn a_typed_code_is_read_as_a_person_types_it() -> TestResult {
    let shown = PairingCode::parse("R1G1VBJR0PCQGA2")?;
    for typed in [
        "r1g-1vb-jr0-pcq-ga2",
        "R1G 1VB JR0 PCQ GA2",
        "rIg-lvb-jrO-pcq-ga2",
    ] {
        assert_eq!(PairingCode::parse(typed)?, shown, "{typed}");
    }
    assert!(
        PairingCode::parse("R1G-1VB-JR0-PCQ-GA").is_err(),
        "fourteen characters were taken"
    );
    assert!(
        PairingCode::parse("R1G-1VB-JR0-PCQ-GA2X").is_err(),
        "sixteen characters were taken"
    );
    assert!(
        PairingCode::parse("U1G-1VB-JR0-PCQ-GA2").is_err(),
        "U is not in the alphabet"
    );
    Ok(())
}

/// The expected codes come from a Python big-integer reading of the same bytes, not from this code.
#[test]
fn a_code_takes_the_first_75_random_bits_in_crockford_base32() {
    let code =
        PairingCode::from_random([0xde, 0xad, 0xbe, 0xef, 0x01, 0x23, 0x45, 0x67, 0x89, 0xab]);
    assert_eq!(code.as_str(), "VTPVXVR14D2PF2D");
    assert_eq!(
        PairingCode::from_random([0xff; 10]).as_str(),
        "ZZZZZZZZZZZZZZZ"
    );
}

#[test]
fn a_key_that_is_not_64_hex_digits_is_refused() {
    assert!(NoiseKey::parse(&"0f".repeat(31)).is_err());
    assert!(NoiseKey::parse(&"zz".repeat(32)).is_err());
    assert!(serde_json::from_str::<NoiseKey>("\"éé\"").is_err());
}
