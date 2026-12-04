#!/usr/bin/env python3
"""Cell latency of the ipython tool, offline, over a faux cassette.

Runs `yi ask --yolo --model faux/faux-1 --faux <cassette> --json` in a scratch project, one
ipython call per scripted turn, and reads each call's kernel-side durationMs from the event
stream. durationMs starts once the kernel is up, so boot is not in it. Each number is the minimum
over --repeat runs: contention only raises a latency, so the minimum is the closest to its cost.
With --base-binary the base and head binaries run alternately under the same load.

    python3 evals/kernel_bench.py [--binary P] [--base-binary P] [--repeat N] [--out P]
                                  [--check first|later|bang]
"""

import argparse
import json
import os
import statistics
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ZERO = {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "totalTokens": 0,
        "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0}}
CELLS = ([("first", "1+0")] + [("later", f"1+{i}") for i in range(1, 21)]
         + [("bang", f"!true {i}") for i in range(5)] + [("bash", f"%%bash\ntrue {i}") for i in range(5)])
LATER_GAIN_MS = 3
FIRST_SLACK_MS = 50
BANG_CEILING_MS = 30


def message(content, stop):
    return {"role": "assistant", "content": content, "api": "faux", "provider": "faux",
            "model": "faux-1", "usage": ZERO, "stopReason": stop, "timestamp": 0}


def cassette(path):
    lines = [message([{"type": "toolCall", "id": f"c{i}", "name": "ipython",
                       "arguments": {"code": code}}], "toolUse")
             for i, (_, code) in enumerate(CELLS)]
    lines.append(message([{"type": "text", "text": "done"}], "stop"))
    path.write_text("\n".join(json.dumps(line) for line in lines))


def durations(stream):
    found = {}
    for line in stream.splitlines():
        try:
            event = json.loads(line)
        except json.JSONDecodeError:
            continue
        if event.get("type") != "tool_execution_end" or event.get("toolName") != "ipython":
            continue
        details = (event.get("result") or {}).get("details") or {}
        if "durationMs" in details:
            found[event.get("toolCallId")] = details["durationMs"]
    return found


def once(binary):
    home = ROOT / "target" / "yi-home"
    home.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ, HOME=str(home))
    real = Path(os.environ.get("HOME", str(Path.home())))
    env.setdefault("UV_CACHE_DIR", str(real / ".cache" / "uv"))
    # Under target/, not /tmp: a run's checkpointer adds its whole cwd to git.
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as scratch:
        project = Path(scratch)
        subprocess.run(["git", "init", "-q", str(project)], check=True)
        tape = project / "script.jsonl"
        cassette(tape)
        done = subprocess.run(
            [str(binary), "ask", "--here", "--yolo", "--model", "faux/faux-1", "--faux",
             str(tape), "--json", "run the cells"],
            cwd=project, env=env, capture_output=True, text=True, timeout=600)
    found = durations(done.stdout)
    if len(found) != len(CELLS):
        sys.exit(f"{binary}: read {len(found)} of {len(CELLS)} ipython durations "
                 f"(exit {done.returncode})\nstderr tail: {done.stderr[-2000:]}")
    by_kind = {}
    for index, (kind, _) in enumerate(CELLS):
        by_kind.setdefault(kind, []).append(found[f"c{index}"])
    return {
        "first_ms": by_kind["first"][0],
        "later_median_ms": statistics.median(by_kind["later"]),
        "bang_median_ms": statistics.median(by_kind["bang"]),
        "bash_median_ms": statistics.median(by_kind["bash"]),
    }


def best(runs):
    return {key: min(run[key] for run in runs) for key in runs[0]}


def misses(target, head, base):
    if target == "first" and head["first_ms"] > head["later_median_ms"] + FIRST_SLACK_MS:
        return f"first {head['first_ms']} ms > later {head['later_median_ms']} + {FIRST_SLACK_MS}"
    if target == "bang" and head["bang_median_ms"] > BANG_CEILING_MS:
        return f"bang {head['bang_median_ms']} ms > {BANG_CEILING_MS}"
    if target == "later":
        if base is None:
            return "--check later needs --base-binary"
        if head["later_median_ms"] > base["later_median_ms"] - LATER_GAIN_MS:
            return (f"later {head['later_median_ms']} ms > base {base['later_median_ms']}"
                    f" - {LATER_GAIN_MS}")
    return None


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", default=str(ROOT / "target" / "debug" / "yi"))
    parser.add_argument("--base-binary")
    parser.add_argument("--repeat", type=int, default=3)
    parser.add_argument("--out")
    parser.add_argument("--check", choices=["first", "later", "bang"])
    args = parser.parse_args()
    head_runs, base_runs = [], []
    for _ in range(max(args.repeat, 1)):
        if args.base_binary:
            base_runs.append(once(args.base_binary))
        head_runs.append(once(args.binary))
    numbers = {"head": best(head_runs), "runs": len(head_runs)}
    if base_runs:
        numbers["base"] = best(base_runs)
    print(json.dumps(numbers))
    if args.out:
        Path(args.out).parent.mkdir(parents=True, exist_ok=True)
        Path(args.out).write_text(json.dumps(numbers))
    if args.check and (miss := misses(args.check, numbers["head"], numbers.get("base"))):
        sys.exit(f"missed the {args.check} target: {miss}")


if __name__ == "__main__":
    main()
