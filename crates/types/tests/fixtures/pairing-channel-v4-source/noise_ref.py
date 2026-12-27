"""X25519 (RFC 7748), ChaCha20-Poly1305 (RFC 8439) and the Noise XXpsk0 and KK handshakes with
25519, ChaChaPoly and SHA256 (Noise specification revision 34), written from those documents with
the standard library alone and sharing no code with Yi or snow."""
import hashlib, hmac, struct

P = 2**255 - 19


def clamp(k):
    k = bytearray(k)
    k[0] &= 248
    k[31] &= 127
    k[31] |= 64
    return int.from_bytes(k, "little")


def x25519(k, u):
    x1, x2, z2, x3, z3, swap = u, 1, 0, u, 1, 0
    for t in range(254, -1, -1):
        bit = (k >> t) & 1
        if swap ^ bit:
            x2, x3, z2, z3 = x3, x2, z3, z2
        swap = bit
        a, b = (x2 + z2) % P, (x2 - z2) % P
        aa, bb = a * a % P, b * b % P
        e = (aa - bb) % P
        c, d = (x3 + z3) % P, (x3 - z3) % P
        da, cb = d * a % P, c * b % P
        x3, z3 = (da + cb) ** 2 % P, x1 * (da - cb) ** 2 % P
        x2, z2 = aa * bb % P, e * (aa + 121665 * e) % P
    if swap:
        x2, z2 = x3, z3
    return (x2 * pow(z2, P - 2, P) % P).to_bytes(32, "little")


def pub(k):
    return x25519(clamp(k), 9)


def dh(k, p):
    return x25519(clamp(k), int.from_bytes(p, "little") & ((1 << 255) - 1))


def rotl(v, c):
    return ((v << c) & 0xFFFFFFFF) | (v >> (32 - c))


def block(key, counter, nonce):
    s = [0x61707865, 0x3320646E, 0x79622D32, 0x6B206574]
    s += list(struct.unpack("<8I", key)) + [counter] + list(struct.unpack("<3I", nonce))
    w = s[:]
    for _ in range(10):
        for a, b, c, d in ((0, 4, 8, 12), (1, 5, 9, 13), (2, 6, 10, 14), (3, 7, 11, 15),
                           (0, 5, 10, 15), (1, 6, 11, 12), (2, 7, 8, 13), (3, 4, 9, 14)):
            w[a] = (w[a] + w[b]) & 0xFFFFFFFF; w[d] = rotl(w[d] ^ w[a], 16)
            w[c] = (w[c] + w[d]) & 0xFFFFFFFF; w[b] = rotl(w[b] ^ w[c], 12)
            w[a] = (w[a] + w[b]) & 0xFFFFFFFF; w[d] = rotl(w[d] ^ w[a], 8)
            w[c] = (w[c] + w[d]) & 0xFFFFFFFF; w[b] = rotl(w[b] ^ w[c], 7)
    return struct.pack("<16I", *((x + y) & 0xFFFFFFFF for x, y in zip(w, s)))


def chacha(key, counter, nonce, data):
    out = bytearray()
    for i in range(0, len(data), 64):
        pad = block(key, counter + i // 64, nonce)
        out += bytes(x ^ y for x, y in zip(data[i:i + 64], pad))
    return bytes(out)


def poly1305(otk, msg):
    r = int.from_bytes(otk[:16], "little") & 0x0FFFFFFC0FFFFFFC0FFFFFFC0FFFFFFF
    s, acc, p = int.from_bytes(otk[16:], "little"), 0, 2**130 - 5
    for i in range(0, len(msg), 16):
        acc = (acc + int.from_bytes(msg[i:i + 16] + b"\x01", "little")) * r % p
    return ((acc + s) % 2**128).to_bytes(16, "little")


def pad16(b):
    return b"\x00" * (-len(b) % 16)


def seal(key, nonce, aad, plain):
    otk = block(key, 0, nonce)[:32]
    ct = chacha(key, 1, nonce, plain)
    mac = aad + pad16(aad) + ct + pad16(ct) + struct.pack("<QQ", len(aad), len(ct))
    return ct + poly1305(otk, mac)


def noise_nonce(n):
    return b"\x00" * 4 + struct.pack("<Q", n)


def hkdf(ck, ikm, n):
    temp = hmac.new(ck, ikm, hashlib.sha256).digest()
    outs, prev = [], b""
    for i in range(1, n + 1):
        prev = hmac.new(temp, prev + bytes([i]), hashlib.sha256).digest()
        outs.append(prev)
    return outs


class Sym:
    def __init__(self, name, prologue):
        name = name.encode()
        self.h = name.ljust(32, b"\x00") if len(name) <= 32 else hashlib.sha256(name).digest()
        self.ck, self.k, self.n = self.h, None, 0
        self.mix_hash(prologue)

    def mix_hash(self, data):
        self.h = hashlib.sha256(self.h + data).digest()

    def mix_key(self, ikm):
        self.ck, self.k = hkdf(self.ck, ikm, 2)
        self.n = 0

    def mix_key_and_hash(self, ikm):
        self.ck, temp_h, self.k = hkdf(self.ck, ikm, 3)
        self.mix_hash(temp_h)
        self.n = 0

    def encrypt_and_hash(self, plain):
        sealed = plain if self.k is None else seal(self.k, noise_nonce(self.n), self.h, plain)
        self.n += self.k is not None
        self.mix_hash(sealed)
        return sealed

    def split(self):
        return hkdf(self.ck, b"", 2)


def xxpsk0(prologue, psk, i_s, i_e, r_s, r_e, hellos):
    """The pairing frames as both sides write them: msg1, msg2, msg3, host hello, joiner hello,
    then the host's verdict, empty for success."""
    st = Sym("Noise_XXpsk0_25519_ChaChaPoly_SHA256", prologue)
    st.mix_key_and_hash(psk)
    m1 = pub(i_e); st.mix_hash(m1); st.mix_key(m1)
    m1 += st.encrypt_and_hash(b"")
    m2 = pub(r_e); st.mix_hash(m2); st.mix_key(m2)
    st.mix_key(dh(i_e, pub(r_e)))
    m2 += st.encrypt_and_hash(pub(r_s))
    st.mix_key(dh(i_e, pub(r_s)))
    m2 += st.encrypt_and_hash(b"")
    m3 = st.encrypt_and_hash(pub(i_s))
    st.mix_key(dh(i_s, pub(r_e)))
    m3 += st.encrypt_and_hash(b"")
    k1, k2 = st.split()
    host_hello = seal(k2, noise_nonce(0), b"", hellos[0])
    joiner_hello = seal(k1, noise_nonce(0), b"", hellos[1])
    verdict = seal(k2, noise_nonce(1), b"", b"")
    return [m1, m2, m3, host_hello, joiner_hello, verdict]


def kk(prologue, i_s, i_e, r_s, r_e, request, reply):
    st = Sym("Noise_KK_25519_ChaChaPoly_SHA256", prologue)
    st.mix_hash(pub(i_s)); st.mix_hash(pub(r_s))
    m1 = pub(i_e); st.mix_hash(m1)
    st.mix_key(dh(i_e, pub(r_s))); st.mix_key(dh(i_s, pub(r_s)))
    m1 += st.encrypt_and_hash(b"")
    m2 = pub(r_e); st.mix_hash(m2)
    st.mix_key(dh(i_e, pub(r_e))); st.mix_key(dh(i_s, pub(r_e)))
    m2 += st.encrypt_and_hash(b"")
    k1, k2 = st.split()
    return [m1, m2, seal(k1, noise_nonce(0), b"", request), seal(k2, noise_nonce(0), b"", reply)]


def selfcheck():
    """The published vectors of RFC 7748 section 5.2 and RFC 8439 sections 2.5.2 and 2.8.2."""
    k = bytes.fromhex("a546e36bf0527c9d3b16154b82465edd62144c0ac1fc5a18506a2244ba449ac4")
    u = bytes.fromhex("e6db6867583030db3594c1a424b15f7c726624ec26b3353b10a903a6d0ab1c4c")
    assert dh(k, u).hex() == "c3da55379de9c6908e94ea4df28d084f32eccf03491c71f754b4075577a28552"
    otk = bytes.fromhex("85d6be7857556d337f4452fe42d506a80103808afb0db2fd4abff6af4149f51b")
    assert poly1305(otk, b"Cryptographic Forum Research Group").hex() == "a8061dc1305136c6c22b8baf0c0127a9"
    key, nonce = bytes(range(0x80, 0xA0)), bytes.fromhex("070000004041424344454647")
    plain = (b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for "
             b"the future, sunscreen would be it.")
    sealed = seal(key, nonce, bytes.fromhex("50515253c0c1c2c3c4c5c6c7"), plain)
    assert sealed[:16].hex() == "d31a8d34648e60db7b86afbc53ef7ec2", sealed[:16].hex()
    assert sealed[-16:].hex() == "1ae10b594f09e26a7e902ecbd0600691", sealed[-16:].hex()
