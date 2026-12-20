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

/// The fifteen-character answer of the first pairing release still parses; a code now shows as
/// two groups of four.
#[test]
fn the_pair_code_answer_parses_and_a_code_shows_in_two_groups_of_four() -> TestResult {
    let answer: PairCodeResult =
        serde_json::from_str(include_str!("fixtures/pair-code-result-v1.json"))?;
    assert_eq!(answer.expires_in_secs, 600);
    assert_eq!(answer.code.as_str(), "R1G1VBJR0PCQGA2");
    assert_eq!(PairingCode::parse("7k4m2p9q")?.to_string(), "7K4M-2P9Q");
    assert_eq!(PairingCode::parse("7k4m2p9q")?.tag(), "7K4");
    Ok(())
}

#[test]
fn a_typed_code_is_read_as_a_person_types_it() -> TestResult {
    let shown = PairingCode::parse("R1G10PCQ")?;
    for typed in ["r1g1-0pcq", "R1G1 0PCQ", "rIgl-Opcq"] {
        assert_eq!(PairingCode::parse(typed)?, shown, "{typed}");
    }
    assert!(
        PairingCode::parse("R1G1-0PC").is_err(),
        "seven characters were taken"
    );
    assert!(
        PairingCode::parse("R1G1-0PCQX").is_err(),
        "nine characters were taken"
    );
    assert!(
        PairingCode::parse("U1G1-0PCQ").is_err(),
        "U is not in the alphabet"
    );
    Ok(())
}

/// The expected codes come from a Python big-integer reading of the same bytes, not from this code.
#[test]
fn a_code_takes_the_40_random_bits_in_crockford_base32() {
    let code = PairingCode::from_random([0xde, 0xad, 0xbe, 0xef, 0x01]);
    assert_eq!(code.as_str(), "VTPVXVR1");
    assert_eq!(PairingCode::from_random([0xff; 5]).as_str(), "ZZZZZZZZ");
}

#[test]
fn a_key_that_is_not_64_hex_digits_is_refused() {
    assert!(NoiseKey::parse(&"0f".repeat(31)).is_err());
    assert!(NoiseKey::parse(&"zz".repeat(32)).is_err());
    assert!(serde_json::from_str::<NoiseKey>("\"éé\"").is_err());
}

#[test]
fn the_recorded_channel_names_the_constants_a_second_client_reads()
-> Result<(), Box<dyn std::error::Error>> {
    use yi_types::pairing::TAG_CHARS;
    use yi_types::pairing_wire::{
        CONNECT_PROLOGUE, HKDF_INFO_PSK, HKDF_INFO_RENDEZVOUS, HKDF_SALT, HOST_RENDEZVOUS_PREFIX,
        JOIN_OK, JOIN_PURPOSE_CONNECT, JOIN_REFUSED_PREFIX, JOIN_ROLE_HOST, NOISE_CONNECT,
        NOISE_PAIR, PAIR_PROLOGUE, PSK_POSITION, SPAKE2_ID_HOST, SPAKE2_ID_JOINER, host_rendezvous,
        join_line,
    };
    for recorded in [
        include_str!("fixtures/pairing-channel-v1.json"),
        include_str!("fixtures/pairing-channel-v2.json"),
        include_str!("fixtures/pairing-channel-v3.json"),
        include_str!("fixtures/pairing-channel-v4.json"),
        include_str!("fixtures/pairing-channel-v5.json"),
    ] {
        let doc: serde_json::Value = serde_json::from_str(recorded)?;
        let host = NoiseKey::parse(doc["host"]["public"].as_str().unwrap_or_default())?;
        let id = host_rendezvous(&host);
        assert_eq!(Some(id.as_str()), doc["host"]["rendezvous"].as_str());
        assert_eq!(
            join_line(JOIN_ROLE_HOST, JOIN_PURPOSE_CONNECT, &id),
            format!("YI-RELAY 1 host connect {id}\n")
        );
        let label = |name: &str| {
            doc["labels"][name]
                .as_str()
                .unwrap_or_default()
                .as_bytes()
                .to_vec()
        };
        assert_eq!(PAIR_PROLOGUE, label("pairPrologue"));
        assert_eq!(CONNECT_PROLOGUE, label("connectPrologue"));
        assert_eq!(HKDF_SALT, label("hkdfSalt"));
        assert_eq!(HKDF_INFO_PSK, label("hkdfInfoPsk"));
        assert_eq!(HKDF_INFO_RENDEZVOUS, label("hkdfInfoRendezvous"));
        assert_eq!(HOST_RENDEZVOUS_PREFIX, label("hostRendezvousPrefix"));
        assert_eq!(JOIN_OK.as_bytes(), label("joinOk"));
        assert_eq!(JOIN_REFUSED_PREFIX.as_bytes(), label("joinRefusedPrefix"));
        if doc["version"].as_u64() >= Some(4) {
            assert_eq!(NOISE_PAIR.as_bytes(), label("noisePair"));
            assert_eq!(NOISE_CONNECT.as_bytes(), label("noiseConnect"));
            assert_eq!(
                doc["labels"]["pskPosition"].as_u64(),
                Some(u64::from(PSK_POSITION))
            );
            assert_eq!(SPAKE2_ID_JOINER, label("spake2IdJoiner"));
            assert_eq!(SPAKE2_ID_HOST, label("spake2IdHost"));
            let tag_chars = doc["labels"]["tagChars"].as_u64();
            assert_eq!(tag_chars, u64::try_from(TAG_CHARS).ok());
        }
    }
    Ok(())
}

/// Dies when a square code's secret is not the fixture's base32 of its 16 bytes, or the link a
/// host would draw is not the one the fixture's independent generator wrote.
#[test]
fn the_v5_square_secret_and_link_are_the_fixtures() -> TestResult {
    use yi_types::pairing::{PairLink, SQUARE_CHARS};
    let doc: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/pairing-channel-v5.json"))?;
    let hex = doc["squareRandom"].as_str().ok_or("no squareRandom")?;
    let byte = |at: usize| {
        hex.get(at..at + 2)
            .and_then(|two| u8::from_str_radix(two, 16).ok())
    };
    let bytes: Option<Vec<u8>> = (0..32).step_by(2).map(byte).collect();
    let bytes = <[u8; 16]>::try_from(bytes.ok_or("not hex")?).map_err(|_| "not 16 bytes")?;
    let code = PairingCode::square(bytes);
    assert_eq!(Some(code.as_str()), doc["code"].as_str());
    assert_eq!(
        code.tag().len(),
        SQUARE_CHARS,
        "a square has no public part"
    );
    let link = PairLink {
        code,
        relay: "relay.example.invalid:7421".to_owned(),
        host: "forge".to_owned(),
    };
    assert_eq!(Some(link.to_string().as_str()), doc["link"].as_str());
    assert_eq!(PairLink::parse(&link.to_string())?, link);
    Ok(())
}

/// Dies when pairing-channel-v4.json drifts from what code independent of Yi computes from its
/// inputs, which is what makes it a reference a second client can build against.
#[expect(
    clippy::disallowed_methods,
    reason = "the contract under test is the committed Python generator's own verdict"
)]
#[test]
fn the_v4_channel_is_what_independent_code_computes() -> TestResult {
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/pairing-channel-v4-source/make_v4.py");
    let output = std::process::Command::new("python3")
        .arg("-I")
        .arg(&script)
        .arg("--check")
        .current_dir(std::env::temp_dir())
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

const LINK: &str =
    "yi://pair/64S36D1N6RVKGE9T7CY3TFHZ80?relay=relay.example.invalid:7421&host=forge";

/// Dies when a link is taken that a host never writes: each row bends one field of a good link,
/// and the refusal must name that field.
#[test]
fn a_link_with_a_malformed_code_relay_or_host_name_is_refused() -> TestResult {
    use yi_types::pairing::PairLink;
    let code = "64S36D1N6RVKGE9T7CY3TFHZ80";
    let with = |from: &str, to: &str| LINK.replacen(from, to, 1);
    let long_name = format!("host={}", "n".repeat(65));
    let rows: Vec<(String, &str)> = vec![
        (with("yi://", "https://"), "does not start yi://pair/"),
        (
            with(code, code.get(..25).unwrap_or_default()),
            "its code is not 26",
        ),
        (with(code, &format!("{code}0")), "its code is not 26"),
        (with(code, &code.to_lowercase()), "its code is not 26"),
        (with("64S", "U4S"), "its code is not 26"),
        (format!("yi://pair/{code}"), "names no relay or host"),
        (
            with("relay=relay.example.invalid:7421&", ""),
            "names no relay",
        ),
        (with(":7421", ""), "its relay is not"),
        (with(":7421", ":0"), "its relay is not"),
        (with(":7421", ":65536"), "its relay is not"),
        (with(":7421", ":x"), "its relay is not"),
        (with("relay.example.invalid", ""), "its relay is not"),
        (
            with("relay.example.invalid", "relay%20lan"),
            "its relay is not",
        ),
        (with("relay.example.invalid", "a/b"), "its relay is not"),
        (with("&host=forge", ""), "names no host"),
        (with("host=forge", "host="), "its host name is not"),
        (with("host=forge", &long_name), "its host name is not"),
        (with("forge", "for%0Age"), "its host name is not"),
        (with("forge", "%FF"), "not UTF-8"),
        (with("forge", "%G1"), "%-escape is broken"),
        (with("forge", "%4"), "%-escape is broken"),
        (format!("{LINK}&relay=other.lan:1"), "names its relay twice"),
        (format!("{LINK}&x=1"), "a field other than relay and host"),
        (
            format!("{LINK}{}", "a".repeat(1024)),
            "longer than 1024 bytes",
        ),
        (with("TFHZ80", "TFHZ81"), "sets bits past the secret's 128"),
        (with("forge", "for%E2%80%AEge"), "its host name is not"),
        (with("forge", "%C2%AD"), "its host name is not"),
        (with("relay.example.invalid", "-"), "its relay is not"),
        (
            with("relay.example.invalid", "relay..lan"),
            "its relay is not",
        ),
        (
            with("relay.example.invalid", "-relay.lan"),
            "its relay is not",
        ),
        (with(":7421", ":07421"), "its relay is not"),
        (with(":7421", ":+7421"), "its relay is not"),
        (
            with("relay.example.invalid", "%5Bzz%5D"),
            "its relay is not",
        ),
        (format!("{LINK}#x"), "#fragment"),
    ];
    for (link, why) in rows {
        let refused = PairLink::parse(&link)
            .err()
            .ok_or(format!("taken: {link}"))?;
        assert!(refused.to_string().contains(why), "{link}: {refused}");
    }
    Ok(())
}

/// A host name at the 64-character limit, in letters a URL escapes, comes back as written.
#[test]
fn a_link_carries_a_long_host_name_in_any_script_back_unchanged() -> TestResult {
    use yi_types::pairing::PairLink;
    let mut link = PairLink::parse(LINK)?;
    link.host = format!("Jack’s Mac ✓ {}", "é".repeat(51));
    assert_eq!(link.host.chars().count(), 64);
    let written = link.to_string();
    assert!(written.is_ascii(), "{written}");
    assert_eq!(PairLink::parse(&written)?, link);
    let as_json = serde_json::to_string(&link)?;
    assert_eq!(serde_json::from_str::<PairLink>(&as_json)?, link);
    Ok(())
}

/// Recorded from `yi serve --relay` answering `_yi/pair_code {"square": true}`, host renamed
/// `forge` before it ran; Vision read its rows back as its link when it was recorded.
#[test]
fn the_square_answer_a_daemon_wrote_parses_and_writes_back_byte_for_byte() -> TestResult {
    use yi_types::pairing::PairSquareResult;
    let recorded = include_str!("fixtures/pair-square-result-v1.json");
    let answer: PairSquareResult = serde_json::from_str(recorded)?;
    assert_eq!(answer.link.host, "forge");
    assert_eq!(answer.link.relay, "relay.localhost:47822");
    assert_eq!(answer.expires_in_secs, 600);
    let square = answer.rows.len();
    assert!(answer.rows.iter().all(|row| row.len() == square));
    assert_eq!(serde_json::to_string(&answer)?, recorded);
    Ok(())
}

/// A relay at a bracketed IPv6 address, as `yi relay [::1]:7421` listens, is a link's relay.
#[test]
fn a_link_names_a_relay_at_an_ipv6_address() -> TestResult {
    use yi_types::pairing::PairLink;
    let mut link = PairLink::parse(LINK)?;
    link.relay = "[::1]:7421".to_owned();
    assert_eq!(PairLink::parse(&link.to_string())?, link);
    Ok(())
}
