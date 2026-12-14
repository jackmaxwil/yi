"""Computes pairing-channel-v4.json (a typed code) and, with --v5, pairing-channel-v5.json (a
square code) from fixed inputs with spake2_ref.py and noise_ref.py, none of it from Yi or its
crates, after checking both against their published vectors. With --check it exits non-zero
unless both committed fixtures equal what it computes."""
import hashlib, hmac, json, os, sys

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import noise_ref as nr  # noqa: E402
import spake2_ref as sp  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))
FIXTURES = {v: os.path.join(HERE, "..", f"pairing-channel-v{v}.json") for v in (4, 5)}
CROCKFORD = "0123456789ABCDEFGHJKMNPQRSTVWXYZ"


def seq(b, n=32):
    return bytes([(b + i) % 256 for i in range(n)])


def hkdf(salt, ikm, info):
    prk = hmac.new(salt, ikm, hashlib.sha256).digest()
    return hmac.new(prk, info + b"\x01", hashlib.sha256).digest()


def base32(data):
    """Five bits to a character, most significant first, zeros after the last bit."""
    bits = "".join(f"{byte:08b}" for byte in data)
    bits += "0" * (-len(bits) % 5)
    return "".join(CROCKFORD[int(bits[at:at + 5], 2)] for at in range(0, len(bits), 5))


def compact(value):
    return json.dumps(value, separators=(",", ":")).encode()


def framed(frames):
    return [{"from": side, "hex": body.hex()} for side, body in frames]


NOTE = (
    "One pairing and one connect with every random input fixed. Frames are the bytes after "
    "each frame's big-endian u16 length, in the order they crossed the wire; every frame was "
    "computed from these inputs by code independent of yi, and yi's own channel code wrote "
    "the same bytes. The code is eight Crockford base32 characters; its first three are a "
    "public tag and the relay id is HKDF-SHA256 of the tag alone (salt 'yi pairing v1', info "
    "'rendezvous'). Pairing: the joiner sends 01 within 5 s of joining, the host answers 00, "
    "then the joiner sends its SPAKE2 message (side A, 'A' then 32 bytes) and the host its "
    "own (side B). SPAKE2 is the Ed25519 group of python-spake2 and the Rust spake2 0.4 "
    "crate, password the eight code characters in upper case with no dash, identities A 'yi "
    "pair joiner' and B 'yi pair host'; each side's scalar is its 64 random bytes below read "
    "little-endian mod the group order. The pre-shared key is HKDF-SHA256 of the 32-byte "
    "SPAKE2 key (salt 'yi pairing v1', info 'psk'). Then Noise_XXpsk0 with that psk and "
    "prologue 'yi pair v1', so message 1 is sealed under the code and message 2's host key "
    "is unreadable without it. Then the host speaks first, its hello, then the joiner's; the "
    "joiner pins the host's key only after it has read the host's hello. Not recorded here: "
    "where the host would send its SPAKE2 message it may instead send 01 then a reason (the "
    "code is spent, expired or gone), and where it would send message 2 it may instead send "
    "01 then 'the code did not match; N tries left' or '...; this code was spent by wrong "
    "attempts...'. Last, the host ends the pairing with one more frame sealed under its "
    "transport key: empty for success, as recorded here, or else the refusal reason as text. "
    "Connect is Noise_KK with prologue 'yi kk v1' then the client public key; its request "
    "and reply are plaintext each way."
)


NOTE_V5 = (
    "Version 4's exchange keyed by a square code's secret in place of a typed code. The secret "
    "is the 16 random bytes below in Crockford base32, 26 characters, the last carrying three "
    "bits then two zeros. The SPAKE2 password is all 26 characters, and the relay id is "
    "HKDF-SHA256 of all 26 (salt 'yi pairing v1', info 'rendezvous'): a square has no public "
    "tag. Everything else, every refusal included, is version 4's. The link is what the host's "
    "square code holds: yi://pair/<secret>?relay=<host:port>&host=<name>, each field's bytes "
    "other than letters, digits and -._~: written %XX."
)


def build(version=4):
    square = seq(0x31, 16)
    code = "7K4M2P9Q" if version == 4 else base32(square)
    client, host = seq(0x41), seq(0x61)
    client_random, host_random = seq(0x10, 64), seq(0x50, 64)
    pair_e, connect_e = (seq(0x81), seq(0xA1)), (seq(0xC1), seq(0xE0))
    hellos = ({"name": "forge", "os": "linux", "arch": "x86_64"},
              {"name": "laptop", "os": "macos", "arch": "aarch64"})
    request = '{"jsonrpc":"2.0","id":1,"method":"initialize"}\n'
    reply = '{"jsonrpc":"2.0","id":1,"result":{}}\n'
    msg_a, msg_b, key_a, key_b = sp.run(code.encode(), code.encode(), b"yi pair joiner",
                                        b"yi pair host", client_random, host_random)
    assert key_a == key_b
    psk = hkdf(b"yi pairing v1", key_a, b"psk")
    noise = nr.xxpsk0(b"yi pair v1", psk, client, pair_e[0], host, pair_e[1],
                      (compact(hellos[0]), compact(hellos[1])))
    pairing = [("client", b"\x01"), ("host", b"\x00"), ("client", msg_a), ("host", msg_b)]
    pairing += list(zip(["client", "host", "client", "host", "client", "host"], noise))
    kk = nr.kk(b"yi kk v1" + nr.pub(client), client, connect_e[0], host, connect_e[1],
               request.encode(), reply.encode())
    connect = [("client", b"\x02" + nr.pub(client)), ("host", b"\x00")]
    connect += list(zip(["client", "host", "client", "host"], kk))
    doc = {
        "version": version,
        "note": NOTE if version == 4 else NOTE_V5,
        "code": code,
        "client": {"public": nr.pub(client).hex(), "private": client.hex(), "hello": hellos[1]},
        "host": {"public": nr.pub(host).hex(), "private": host.hex(), "hello": hellos[0],
                 "rendezvous": hashlib.sha256(b"yi host v1" + nr.pub(host)).hexdigest()},
        "pairing": {
            "clientEphemeral": pair_e[0].hex(), "hostEphemeral": pair_e[1].hex(),
            "clientSpakeRandom": client_random.hex(), "hostSpakeRandom": host_random.hex(),
            "spakeAgreed": key_a.hex(),
            "psk": psk.hex(),
            "rendezvous": hkdf(b"yi pairing v1", (code[:3] if version == 4 else code).encode(),
                               b"rendezvous").hex(),
            "frames": framed(pairing),
        },
        "connect": {
            "clientEphemeral": connect_e[0].hex(), "hostEphemeral": connect_e[1].hex(),
            "request": request, "reply": reply,
            "frames": framed(connect),
        },
        "labels": {
            "noisePair": "Noise_XXpsk0_25519_ChaChaPoly_SHA256",
            "noiseConnect": "Noise_KK_25519_ChaChaPoly_SHA256",
            "pskPosition": 0, "pairPrologue": "yi pair v1", "connectPrologue": "yi kk v1",
            "tagChars": 3, "openerSecs": 5, "spake2Group": "Ed25519",
            "spake2IdJoiner": "yi pair joiner", "spake2IdHost": "yi pair host",
            "hkdfSalt": "yi pairing v1", "hkdfInfoPsk": "psk", "hkdfInfoRendezvous": "rendezvous",
            "hostRendezvousPrefix": "yi host v1", "joinOk": "ok", "joinRefusedPrefix": "refused ",
        },
    }
    if version == 5:
        doc["squareRandom"] = square.hex()
        doc["link"] = f"yi://pair/{code}?relay=relay.example.invalid:7421&host=forge"
    return doc


if __name__ == "__main__":
    nr.selfcheck()
    sp.selfcheck()
    if sys.argv[1:] == ["--check"]:
        for version, path in FIXTURES.items():
            with open(path) as committed:
                if json.load(committed) != build(version):
                    sys.exit(f"pairing-channel-v{version}.json differs from what make_v4.py computes")
            print(f"pairing-channel-v{version}.json equals what independent code computes")
    else:
        print(json.dumps(build(5 if sys.argv[1:] == ["--v5"] else 4), indent=2))
