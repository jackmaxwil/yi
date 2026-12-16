#!/usr/bin/env python3
import argparse
import json
from pathlib import Path

TARGET = Path(__file__).resolve().parents[1] / "crates" / "ai" / "data" / "codex-reasoning.json"


def build(cache_path):
    source = Path(cache_path)
    data = json.loads(source.read_text())
    models = {}
    for model in data.get("models", []):
        model_id = model.get("slug") or model.get("id")
        effort = model.get("default_reasoning_level")
        if model_id and effort:
            models[model_id] = {"defaultReasoningEffort": effort}
    return {
        "schema": 1,
        "codexVersion": data.get("client_version") or "0.177.4",
        "source": "codex models_cache.json",
        "models": dict(sorted(models.items())),
    }


def rendered(document):
    return json.dumps(document, indent=2) + "\n"


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--from-cache", required=True)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--write", action="store_true")
    action.add_argument("--check", action="store_true")
    args = parser.parse_args()
    expected = rendered(build(args.from_cache))
    if args.write:
        TARGET.write_text(expected)
        return 0
    actual = TARGET.read_text() if TARGET.exists() else ""
    if actual != expected:
        print(f"{TARGET} is stale; run with --write")
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
