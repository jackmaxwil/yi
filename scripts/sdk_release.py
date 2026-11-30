#!/usr/bin/env python3
"""Build and publish python/yi_sdk to the forge's own Python package index, from a `yi-sdk-v<version>` tag.

    sdk_release.py publish <tag>    build, check, upload (needs FORGEJO_URL, FORGEJO_OWNER, SDK_TOKEN)
    sdk_release.py --selfcheck

The tag form is not the binary's `v<version>` (release.yml); the package's version is pyproject's alone.
Incident: none yet; the checks exist so a tag that disagrees with the package, or a wheel that carries
tests, is refused before anything leaves the runner. Never PyPI: the upload URL is the forge's."""
import email.parser, hashlib, io, pathlib, re, secrets, subprocess, sys, tempfile, tomllib, urllib.request, zipfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
PKG = ROOT / "python" / "yi_sdk"
TAG = re.compile(r"yi-sdk-v(\d+\.\d+\.\d+)")
BANNED = ("tests/", "fixtures/", "examples/", "__pycache__/", ".pyc")


def problems(tag, dist, version, off=""):
    """Why this tag and these built files may not be published; empty when they may."""
    out = []
    m = TAG.fullmatch(tag)
    if off != "tag" and not m:
        out.append(f"tag {tag!r} is not yi-sdk-v<major>.<minor>.<patch>")
    if off != "mismatch" and m and m.group(1) != version:
        out.append(f"tag {tag} says {m.group(1)} but python/yi_sdk/pyproject.toml says {version}")
    wheels, sdists = sorted(dist.glob("*.whl")), sorted(dist.glob("*.tar.gz"))
    if off != "pair" and (len(wheels) != 1 or len(sdists) != 1):
        out.append(f"{dist} holds {len(wheels)} wheel(s) and {len(sdists)} sdist(s), not one each")
    for wheel in wheels:
        with zipfile.ZipFile(wheel) as z:
            stray = [n for n in z.namelist() if any(b in n for b in BANNED)]
        if off != "tests" and stray:
            out.append(f"{wheel.name} carries {', '.join(stray[:5])}")
    return out


def form(fields, file):
    """A multipart/form-data body, the shape twine uploads and the forge's PyPI route reads."""
    bound = secrets.token_hex(16)
    body = b"".join(f'--{bound}\r\nContent-Disposition: form-data; name="{k}"\r\n\r\n{v}\r\n'.encode() for k, v in fields.items())
    body += (f'--{bound}\r\nContent-Disposition: form-data; name="content"; filename="{file.name}"\r\n'
             f"Content-Type: application/octet-stream\r\n\r\n").encode() + file.read_bytes() + f"\r\n--{bound}--\r\n".encode()
    return body, f"multipart/form-data; boundary={bound}"


def fields_of(file):
    """The upload's metadata fields, read from the built file's own METADATA."""
    if file.suffix == ".whl":
        with zipfile.ZipFile(file) as z:
            text = z.read(next(n for n in z.namelist() if n.endswith(".dist-info/METADATA"))).decode()
    else:
        import tarfile
        with tarfile.open(file) as t:
            text = t.extractfile(next(n for n in t.getnames() if n.endswith("/PKG-INFO"))).read().decode()
    meta = email.parser.Parser().parsestr(text)
    return {":action": "file_upload", "protocol_version": "1", "name": meta["Name"], "version": meta["Version"],
            "summary": meta["Summary"] or "", "requires_python": meta["Requires-Python"] or "",
            "filetype": "bdist_wheel" if file.suffix == ".whl" else "sdist",
            "pyversion": "py3" if file.suffix == ".whl" else "source", "metadata_version": meta["Metadata-Version"],
            "sha256_digest": hashlib.sha256(file.read_bytes()).hexdigest()}


def post(request):
    with urllib.request.urlopen(request, timeout=120) as reply:
        return reply.status


def upload(dist, url, token, send=post):
    """POST every built file to `url`, the forge's `/api/packages/<owner>/pypi`; `send` is the one thing a selfcheck replaces."""
    for file in sorted(dist.iterdir()):
        body, ctype = form(fields_of(file), file)
        request = urllib.request.Request(url, data=body, method="POST",
                                         headers={"Authorization": f"token {token}", "Content-Type": ctype})
        print(f"sdk_release: {file.name} -> {url}: {send(request)}")


def version():
    return tomllib.loads((PKG / "pyproject.toml").read_text("utf-8"))["project"]["version"]


def build(out):
    subprocess.run(["uv", "build", "--out-dir", str(out), str(PKG)], check=True)


def publish(tag, env):
    for name in ("FORGEJO_URL", "FORGEJO_OWNER", "SDK_TOKEN"):
        if not env.get(name):
            print(f"sdk_release: {name} is not set" + (" (the secret sdk-release.yml names, or the job token)" if name == "SDK_TOKEN" else ""))
            return 1
    with tempfile.TemporaryDirectory() as tmp:
        dist = pathlib.Path(tmp)
        build(dist)
        if bad := problems(tag, dist, version()):
            print("\n".join(f"FAIL sdk_release: {p}" for p in bad))
            return 1
        upload(dist, f"{env['FORGEJO_URL'].rstrip('/')}/api/packages/{env['FORGEJO_OWNER']}/pypi", env["SDK_TOKEN"])
    return 0


def dist_with(root, members, sdist=True):
    """A wheel holding `members`, and an sdist, in `root`: built from names only, the smallest input each check reads."""
    root.mkdir()
    meta = "Metadata-Version: 2.5\nName: yi-sdk\nVersion: 0.1.0\nSummary: s\n"
    with zipfile.ZipFile(root / "yi_sdk-0.1.0-py3-none-any.whl", "w") as z:
        for name in members:
            z.writestr(name, "x")
        z.writestr("yi_sdk-0.1.0.dist-info/METADATA", meta)
    if sdist:
        import tarfile
        with tarfile.open(root / "yi_sdk-0.1.0.tar.gz", "w:gz") as t:
            info = tarfile.TarInfo("yi_sdk-0.1.0/PKG-INFO")
            info.size = len(meta)
            t.addfile(info, io.BytesIO(meta.encode()))


def selfcheck():
    errs = []
    with tempfile.TemporaryDirectory() as tmp:
        tmp = pathlib.Path(tmp)
        dist_with(tmp / "ok", ["yi_sdk/__init__.py"])
        dist_with(tmp / "tests", ["yi_sdk/__init__.py", "yi_sdk/tests/test_x.py"])
        dist_with(tmp / "one", ["yi_sdk/__init__.py"], sdist=False)
        if problems("yi-sdk-v0.1.0", tmp / "ok", "0.1.0"):
            errs.append("a matching tag over a clean wheel and sdist is refused")
        refused = {"tag": ("v0.1.0", "ok", "the binary's own tag form is accepted"),
                   "mismatch": ("yi-sdk-v0.2.0", "ok", "a tag whose version differs from pyproject is accepted"),
                   "tests": ("yi-sdk-v0.1.0", "tests", "a wheel containing a tests directory is accepted"),
                   "pair": ("yi-sdk-v0.1.0", "one", "a build with no sdist is accepted")}
        for off, (tag, name, why) in refused.items():
            if not problems(tag, tmp / name, "0.1.0"):
                errs.append(why)
            elif problems(tag, tmp / name, "0.1.0", off):
                errs.append(f"the {off} check is not the only reason it refuses: {why}")
        sent = []
        upload(tmp / "ok", "https://forge.invalid/api/packages/apex/pypi", "T", send=lambda r: sent.append(r) or 201)
        if len(sent) != 2 or any(r.get_header("Authorization") != "token T" or b'name="sha256_digest"' not in r.data for r in sent):
            errs.append("upload does not post both files with the token and a digest")
    return errs


def main(argv):
    if argv == ["--selfcheck"]:
        errs = selfcheck()
        print("\n".join(f"FAIL sdk_release selfcheck: {e}" for e in errs) or "ok   sdk_release selfcheck")
        return 1 if errs else 0
    if len(argv) == 2 and argv[0] == "publish":
        import os
        return publish(argv[1], os.environ)
    print(__doc__.split("\n\n")[0], file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
