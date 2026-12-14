"""SPAKE2 over the Ed25519 group as python-spake2 defines it, from RFC 8032's curve arithmetic and
python-spake2's published constants M and N, with the standard library alone."""
import hashlib, hmac

P, L = 2**255 - 19, 2**252 + 27742317777372353535851937790883648493
D = -121665 * pow(121666, P - 2, P) % P
I = pow(2, (P - 1) // 4, P)


def recover_x(y, sign):
    xx = (y * y - 1) * pow(D * y * y + 1, P - 2, P) % P
    x = pow(xx, (P + 3) // 8, P)
    if (x * x - xx) % P:
        x = x * I % P
    assert (x * x - xx) % P == 0, "not a point"
    return P - x if x & 1 != sign and x else x


def decode(b):
    y = int.from_bytes(b, "little")
    return recover_x(y & ((1 << 255) - 1), y >> 255), y & ((1 << 255) - 1)


def encode(pt):
    x, y = pt
    return (y | (x & 1) << 255).to_bytes(32, "little")


def add(a, b):
    (x1, y1), (x2, y2) = a, b
    t = D * x1 * x2 * y1 * y2 % P
    return ((x1 * y2 + x2 * y1) * pow(1 + t, P - 2, P) % P,
            (y1 * y2 + x1 * x2) * pow(1 - t, P - 2, P) % P)


def mul(s, pt):
    out = (0, 1)
    while s:
        if s & 1:
            out = add(out, pt)
        pt, s = add(pt, pt), s >> 1
    return out


def neg(pt):
    return (-pt[0] % P, pt[1])


B = decode(bytes.fromhex("5866666666666666666666666666666666666666666666666666666666666666"))
M = decode(bytes.fromhex("15cfd18e385952982b6a8f8c7854963b58e34388c8e6dae891db756481a02312"))
N = decode(bytes.fromhex("f04f2e7eb734b2a8f8b472eaf9c3c632576ac64aea650b496a8a20ff00e583c3"))


def pw_scalar(pw):
    """HKDF-SHA256 (empty salt, info 'SPAKE2 pw') to 48 bytes, read big-endian mod L."""
    prk = hmac.new(b"", pw, hashlib.sha256).digest()
    okm, prev = b"", b""
    for i in (1, 2):
        prev = hmac.new(prk, prev + b"SPAKE2 pw" + bytes([i]), hashlib.sha256).digest()
        okm += prev
    return int.from_bytes(okm[:48], "big") % L


def key(pw, id_a, id_b, X, Y, K):
    h = lambda b: hashlib.sha256(b).digest()
    return h(h(pw) + h(id_a) + h(id_b) + encode(X) + encode(Y) + encode(K))


def run(pw_a, pw_b, id_a, id_b, random_a, random_b):
    """Both sides' messages and keys; side A holds pw_a, side B pw_b, and each side's scalar is
    its 64 random bytes read little-endian mod L."""
    wa, wb = pw_scalar(pw_a), pw_scalar(pw_b)
    x, y = int.from_bytes(random_a, "little") % L, int.from_bytes(random_b, "little") % L
    X, Y = add(mul(x, B), mul(wa, M)), add(mul(y, B), mul(wb, N))
    Ka, Kb = mul(x, add(Y, neg(mul(wa, N)))), mul(y, add(X, neg(mul(wb, M))))
    return (b"A" + encode(X), b"B" + encode(Y),
            key(pw_a, id_a, id_b, X, Y, Ka), key(pw_b, id_a, id_b, X, Y, Kb))


def selfcheck():
    """python-spake2's published asymmetric vector, which the Rust crate's own test carries."""
    w = pw_scalar(b"password")
    assert w == 3515301705789368674385125653994241092664323519848410154015274772661223168839
    a = 2611694063369306139794446498317402240796898290761098242657700742213257926693
    b = 7002393159576182977806091886122272758628412261510164356026361256515836884383
    X, Y = add(mul(a, B), mul(w, M)), add(mul(b, B), mul(w, N))
    assert (b"A" + encode(X)).hex() == "416fc960df73c9cf8ed7198b0c9534e2e96a5984bfc5edc023fd24dacf371f2af9"
    assert (b"B" + encode(Y)).hex() == "42354e97b88406922b1df4bea1d7870f17aed3dba7c720b313edae315b00959309"
    K = mul(a, add(Y, neg(mul(w, N))))
    want = "712295de7219c675ddd31942184aa26e0a957cf216bc230d165b215047b520c1"
    assert key(b"password", b"idA", b"idB", X, Y, K).hex() == want
    _, _, ka, kb = run(b"pw", b"px", b"idA", b"idB", bytes(range(64)), bytes(range(64, 128)))
    assert ka != kb, "different passwords agreed"
