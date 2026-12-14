"""Plays the bytes `yi daemon pair` wrote to a terminal (captured with `script -q <file> yi daemon
pair`) through agg, a terminal emulator renderer, in light and dark themes at several sizes, and
asks Vision, the iPhone Camera's own QR reader, what each frame holds.

    python3 -I decode_terminal.py <capture> <square_ref binary> <out dir>

Prints one row a rendering and exits non-zero unless every one decodes to the printed link."""
import json, os, re, subprocess, sys

capture, reader, out = sys.argv[1:4]
raw = open(capture, "rb").read().decode("utf-8", "replace")
raw = raw.replace("\x04", "").replace("\x08", "")
link = re.search(r"yi://pair/[^'\s]+", re.sub(r"\x1b\[[0-9;]*m", "", raw)).group(0)
os.makedirs(out, exist_ok=True)
themes = ["github-light", "solarized-light", "github-dark", "solarized-dark"]
# A terminal narrower or shorter than the square cannot show it whole: 40 columns fails a
# version 5 square (41 wide) by wrapping it, and that is not a size the square is claimed at.
sizes = [(80, 24), (120, 40)]
faces = [(12, 1.0), (14, 1.2), (16, 1.4), (10, 1.0)]
failed = 0
for theme in themes:
    for cols, rows in sizes:
        for font, line in faces:
            name = f"{theme}-{cols}x{rows}-{font}px-{line}"
            cast = os.path.join(out, name + ".cast")
            with open(cast, "w") as f:
                f.write(json.dumps({"version": 2, "width": cols, "height": rows}) + "\n")
                f.write(json.dumps([0.0, "o", raw]) + "\n")
                f.write(json.dumps([0.5, "o", ""]) + "\n")
            gif = os.path.join(out, name + ".gif")
            subprocess.run(["agg", "--theme", theme, "--font-size", str(font), "--line-height",
                            str(line), "--last-frame-duration", "1", cast, gif],
                           check=True, capture_output=True)
            said = subprocess.run([reader, "decode", gif], capture_output=True, text=True).stdout
            read = said.strip().split("\t")[-1]
            ok = read == link
            failed += not ok
            print(f"{'ok  ' if ok else 'FAIL'} {name}: {read}")
print(f"{failed} of {len(themes) * len(sizes) * len(faces)} renderings failed to read {link}")
sys.exit(1 if failed else 0)
