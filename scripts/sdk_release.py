#!/usr/bin/env python3
"""Build and publish python/yi_sdk to the forge's own Python package index, from a `yi-sdk-v<version>` tag.

    sdk_release.py publish <tag>    build, check, upload (needs FORGEJO_URL, FORGEJO_OWNER, SDK_TOKEN)
    sdk_release.py installs         fetch pyproject's version back from the index and install it in a clean environment
    sdk_release.py --selfcheck

The tag form is not the binary's `v<version>` (release.yml); the package's version is pyproject's alone.
Incident: none yet; the checks exist so a tag that disagrees with the package, or a wheel that carries
tests, is refused before anything leaves the runner. Never PyPI: the upload URL is the forge's."""
import contextlib, email.parser, hashlib, importlib.util, io, pathlib, re, secrets, subprocess, sys, tempfile, urllib.error, urllib.request, zipfile

import forgejo_pr_comment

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


def upload(dist, url, token, send):
    """POST every built file to `url`, the forge's `/api/packages/<owner>/pypi`; `send` is the one thing a selfcheck replaces.
    A refusal raises (urllib's HTTPError), so a line printed here is a file the forge took."""
    for file in sorted([*dist.glob("*.whl"), *dist.glob("*.tar.gz")]):
        send("POST", url, None, raw=form(fields_of(file), file), token=token, timeout=120)
        print(f"sdk_release: {file.name} -> {url}")


def said(err, token):
    """An HTTP refusal in the forge's own words, cut to a line, with the token scrubbed.
    Incident: asked about a token it does not know, this forge answers `access token does not exist [sha: <the token>]`."""
    words = err.read(300).decode("utf-8", "replace").strip() or str(err.reason)
    return f"HTTP {err.code} {words.replace(token, '***')!r}"


def shape(token, secret):
    """Which token was sent and what it looks like, never its text: a forge token is 40 hex characters."""
    whose = {"true": "the SDK_PACKAGES_TOKEN secret", "false": "the job's own token (the SDK_PACKAGES_TOKEN secret is empty or not passed to this job)"}.get(secret, "the token in SDK_TOKEN")
    looks = "as a forge token is" if re.fullmatch(r"[0-9a-f]{40}", token) else "which no forge token is"
    return f"  sent {whose}: {len(token)} characters, {looks} (40 hex characters)"


def refusal(err, base, token, send, secret=""):
    """Why an upload was refused: the forge's words, and for a 401 or 403 whether it knows the token at all.
    Incident: two tagged runs died on a bare `HTTP Error 401`, which cannot tell a token the forge does not know from one that may not write packages."""
    lines = [f"FAIL sdk_release: the forge refused the upload: {said(err, token)}"]
    if err.code in (401, 403):
        try:
            send("GET", f"{base}/api/v1/user", None, token=token, timeout=30)
            who = "the forge knows this token"
        except urllib.error.HTTPError as asked:
            words = said(asked, token)
            who = (f"the forge knows this token ({words})" if asked.code == 403
                   else f"the forge does not know this token: the secret is wrong or empty ({words})")
        lines += [f"  {who}", shape(token, secret), "  a known token needs the package scope with write, and its user must be able to write this owner's packages"]
    return lines


def version():
    """pyproject's version, read by the package's own reader so the two cannot drift."""
    spec = importlib.util.spec_from_file_location("yi_sdk_version", PKG / "src" / "yi_sdk" / "_version.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module.written()


def build(out):
    subprocess.run(["uv", "build", "--out-dir", str(out), str(PKG)], check=True)


def publish(tag, env, build=build, send=forgejo_pr_comment.send):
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
        base = env["FORGEJO_URL"].rstrip("/")
        try:
            upload(dist, f"{base}/api/packages/{env['FORGEJO_OWNER']}/pypi", env["SDK_TOKEN"], send)
        except urllib.error.HTTPError as err:
            print("\n".join(refusal(err, base, env["SDK_TOKEN"], send, env.get("SDK_SECRET_SET", ""))))
            return 1
    return 0


def dist_with(root, members, sdist=True):
    """A wheel holding `members`, and an sdist, in `root`: built from names only, the smallest input each check reads."""
    root.mkdir(exist_ok=True)
    # Incident: `uv build` also writes a .gitignore into its out dir, and an upload of every file there died on it.
    (root / ".gitignore").write_text("*")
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


def fetch(url, token):
    """The bytes at a forge URL, read with the token."""
    with urllib.request.urlopen(urllib.request.Request(url, headers={"Authorization": f"token {token}"}), timeout=120) as reply:
        return reply.read()


def installed(index, token, version, fetch=fetch, run=subprocess.run):
    """(the version an install of the published wheel reports, "") or (None, why not). The wheel is fetched by the index's own
    file route and checked against the digest its page states, since the page's links name the forge's public address,
    which a runner may not reach or trust."""
    name = f"yi_sdk-{version}-py3-none-any.whl"
    listed = re.search(rf"{re.escape(name)}#sha256[-=]([0-9a-f]{{64}})", fetch(f"{index}/simple/yi-sdk", token).decode("utf-8", "replace"))
    if not listed:
        return None, f"the index's page for yi-sdk does not list {name}"
    wheel = fetch(f"{index}/files/yi-sdk/{version}/{name}", token)
    if hashlib.sha256(wheel).hexdigest() != listed.group(1):
        return None, f"{name} from the index is not the file its page states: sha256 {hashlib.sha256(wheel).hexdigest()}, stated {listed.group(1)}"
    with tempfile.TemporaryDirectory() as tmp:
        (pathlib.Path(tmp) / name).write_bytes(wheel)
        run(["uv", "venv", "-q", f"{tmp}/venv"], check=True)
        run(["uv", "pip", "install", "-q", "--python", f"{tmp}/venv", "--no-index", f"{tmp}/{name}"], check=True)
        said_ = run([f"{tmp}/venv/bin/python", "-c", "import yi_sdk; print(yi_sdk.__version__)"], check=True, capture_output=True, text=True)
    return said_.stdout.strip(), ""


def installs(env, fetch=fetch, run=subprocess.run, want=None):
    for name in ("FORGEJO_URL", "FORGEJO_OWNER", "SDK_TOKEN"):
        if not env.get(name):
            print(f"sdk_release: {name} is not set")
            return 1
    base, want = env["FORGEJO_URL"].rstrip("/"), want or version()
    try:
        got, why = installed(f"{base}/api/packages/{env['FORGEJO_OWNER']}/pypi", env["SDK_TOKEN"], want, fetch, run)
    except urllib.error.HTTPError as err:
        print(f"FAIL sdk_release: the forge refused a read of the index: {said(err, env['SDK_TOKEN'])}\n{shape(env['SDK_TOKEN'], env.get('SDK_SECRET_SET', ''))}")
        return 1
    if got != want:
        print(f"FAIL sdk_release: {why or f'the installed package reports {got!r}, not {want!r}'}")
        return 1
    print(f"sdk_release: yi-sdk {want} from the index installs in a clean environment and reports {got}")
    return 0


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
        record = lambda method, url, payload, **said: sent.append((method, url, said))
        upload(tmp / "ok", "https://forge.invalid/api/packages/apex/pypi", "T", send=record)
        if len(sent) != 2 or any(m != "POST" or said["token"] != "T" or b'name="sha256_digest"' not in said["raw"][0] for m, _, said in sent):
            errs.append("upload does not post both files with the token and a digest")
        env, clean = {"FORGEJO_URL": "https://forge.invalid", "FORGEJO_OWNER": "apex", "SDK_TOKEN": "T"}, lambda out: dist_with(out, ["yi_sdk/__init__.py"])
        for tag, build, want, why in ((f"yi-sdk-v{version()}", clean, (0, 2), "a matching tag over a clean build is not published"),
                                      ("yi-sdk-v0.0.0", clean, (1, 0), "a tag that disagrees with pyproject reached the forge"),
                                      (f"yi-sdk-v{version()}", lambda out: dist_with(out, ["yi_sdk/tests/t.py"]), (1, 0), "a wheel carrying tests reached the forge")):
            del sent[:]
            with contextlib.redirect_stdout(io.StringIO()):
                done = publish(tag, env, build, record)
            if (done, len(sent)) != want:
                errs.append(why)

        def refusing(method, url, payload, **said_):
            words = b"reqPackageAccess" if method == "POST" else b'{"message":"token does not have at least one of required scope(s): [read:user]"}'
            raise urllib.error.HTTPError(url, 401 if method == "POST" else 403, "Unauthorized", {}, io.BytesIO(words))
        with contextlib.redirect_stdout(io.StringIO()) as out:
            done = publish(f"yi-sdk-v{version()}", env, clean, refusing)
        if done != 1 or not all(w in out.getvalue() for w in ("HTTP 401 'reqPackageAccess'", "the forge knows this token (HTTP 403", "read:user")):
            errs.append(f"a refused upload does not say the forge's own words and that it knows the token: {out.getvalue()!r}")

        def unknown(method, url, payload, **said_):
            words = b"reqPackageAccess" if method == "POST" else b'{"message":"access token does not exist [sha: T]"}'
            raise urllib.error.HTTPError(url, 401, "Unauthorized", {}, io.BytesIO(words))
        with contextlib.redirect_stdout(io.StringIO()) as out:
            publish(f"yi-sdk-v{version()}", env, clean, unknown)
        whl = (tmp / "ok" / "yi_sdk-0.1.0-py3-none-any.whl").read_bytes()
        digest = hashlib.sha256(whl).hexdigest()

        def index(page, body=whl):
            return lambda url, token: page.encode() if url.endswith("/simple/yi-sdk") else body
        ran = []

        def ok(cmd, **kw):
            ran.append(cmd[:3])
            return subprocess.CompletedProcess(cmd, 0, "0.1.0\n", "")
        page = f'<a href="https://forge.invalid/api/packages/apex/pypi/files/yi-sdk/0.1.0/yi_sdk-0.1.0-py3-none-any.whl#sha256-{digest}">w</a>'
        if installed("https://forge.invalid/x", "T", "0.1.0", index(page), ok) != ("0.1.0", "") or len(ran) != 3:
            errs.append("a wheel the index lists and serves is not installed and asked its version")
        for why, served in (("does not list", index("<a>yi_sdk-0.0.9-py3-none-any.whl#sha256-" + digest + "</a>")),
                            ("is not the file its page states", index(page, whl + b"x"))):
            del ran[:]
            got = installed("https://forge.invalid/x", "T", "0.1.0", served, ok)
            if got[0] is not None or why not in got[1] or ran:
                errs.append(f"an index whose wheel {why} is installed anyway: {got}")
        with contextlib.redirect_stdout(io.StringIO()) as wrong:
            stale = installs(env, index(page), lambda cmd, **kw: subprocess.CompletedProcess(cmd, 0, "9.9.9\n", ""), "0.1.0")
        if stale != 1 or "reports '9.9.9'" not in wrong.getvalue():
            errs.append(f"an install that reports another version passes: {wrong.getvalue()!r}")
        with contextlib.redirect_stdout(io.StringIO()) as fell:
            publish(f"yi-sdk-v{version()}", {**env, "SDK_SECRET_SET": "false", "SDK_TOKEN": "a" * 40}, clean, unknown)
        if "the job's own token" not in fell.getvalue() or "40 characters, as a forge token is" not in fell.getvalue() or "1 characters, which no forge token is" not in out.getvalue():
            errs.append(f"a refusal does not say which token was sent and its shape: {fell.getvalue()!r}")
        if "does not know this token" not in out.getvalue() or "[sha: T]" in out.getvalue() or "[sha: ***]" not in out.getvalue():
            errs.append(f"a token the forge does not know is not named as one, or is printed: {out.getvalue()!r}")
    return errs


def main(argv):
    if argv == ["--selfcheck"]:
        errs = selfcheck()
        print("\n".join(f"FAIL sdk_release selfcheck: {e}" for e in errs) or "ok   sdk_release selfcheck")
        return 1 if errs else 0
    if len(argv) == 2 and argv[0] == "publish":
        import os
        return publish(argv[1], os.environ)
    if argv == ["installs"]:
        import os
        return installs(os.environ)
    print(__doc__.split("\n\n")[0], file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
