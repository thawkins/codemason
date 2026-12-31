#!/usr/bin/env python3
"""Regenerate the model prices that ship in the binary, from models.dev.

Usage:
    scripts/update-price-snapshot.py [MODELS_DEV_JSON] [--fetched-at YYYY-MM-DD]

Reads a downloaded copy of https://models.dev/api.json, or downloads it when no
file is given, and writes crates/codemason-agent/assets/price-snapshot.json. That
file has the format of the catalog on disk, which `Catalog::to_file` in
crates/codemason-agent/src/cost/catalog.rs writes; the rules for a usable entry
are the same as in `Catalog::from_models_dev`. It has one model per line and is
sorted, so an update shows which prices changed.

After an update, check assets/price-corrections.json: a correction applies only
while models.dev shows the price in its `replaces`.
"""

from __future__ import annotations

import argparse
import datetime
import json
import math
import sys
import urllib.request
from pathlib import Path

URL = "https://models.dev/api.json"
MAX_BYTES = 32 * 1024 * 1024
OUT = Path(__file__).resolve().parent.parent / "crates/codemason-agent/assets/price-snapshot.json"
# The models.dev names in `PROVIDERS` of catalog.rs.
PROVIDERS = [
    "amazon-bedrock",
    "anthropic",
    "azure",
    "github-copilot",
    "google",
    "huggingface",
    "ollama-cloud",
    "openai",
    "openrouter",
    "xai",
]


def rates(cost: dict) -> dict | None:
    """The four rates of a price or a tier, or None if one is unusable."""
    result = {}
    for key in ("input", "output", "cache_read", "cache_write"):
        value = cost.get(key)
        if value is None and key.startswith("cache_"):
            continue
        if isinstance(value, bool) or not isinstance(value, (int, float)):
            return None
        if not math.isfinite(value) or value < 0:
            return None
        result[key] = value
    return result


def list_price(cost: object) -> dict | None:
    """A models.dev `cost` as a ListPrice, or None if it is not usable."""
    if not isinstance(cost, dict):
        return None
    price = rates(cost)
    if price is None:
        return None
    tiers = []
    for entry in cost.get("tiers") or []:
        if entry["tier"]["type"] != "context":
            continue
        tier = rates(entry)
        if tier is None:
            return None
        tiers.append({"above_input_tokens": entry["tier"]["size"], **tier})
    if tiers:
        price["tiers"] = tiers
    return price


def read_source(path: str | None) -> bytes:
    """The models.dev document, from `path` or from the network."""
    if path:
        return Path(path).read_bytes()
    request = urllib.request.Request(URL, headers={"User-Agent": "price-snapshot-script"})
    with urllib.request.urlopen(request, timeout=60) as response:
        body = response.read(MAX_BYTES + 1)
    if len(body) > MAX_BYTES:
        sys.exit(f"error: {URL} is larger than {MAX_BYTES} bytes")
    return body


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("file", nargs="?", help="a downloaded api.json; default: download it")
    parser.add_argument(
        "--fetched-at",
        type=datetime.date.fromisoformat,
        default=datetime.datetime.now(datetime.timezone.utc).date(),
        help="the day the file was downloaded (default: today, UTC)",
    )
    args = parser.parse_args()

    source = json.loads(read_source(args.file))
    providers = []
    count = 0
    for provider in PROVIDERS:
        models = source.get(provider, {}).get("models", {})
        prices = {model: list_price(entry.get("cost")) for model, entry in models.items()}
        lines = [
            f"      {json.dumps(model)}: {json.dumps(price)}"
            for model, price in sorted(prices.items())
            if price is not None
        ]
        if not lines:
            sys.exit(f"error: no usable price for {provider}; the snapshot is unchanged")
        count += len(lines)
        providers.append(f"    {json.dumps(provider)}: {{\n" + ",\n".join(lines) + "\n    }")

    OUT.write_text(
        '{\n  "format": 1,\n'
        f'  "fetched_at": "{args.fetched_at}T00:00:00Z",\n'
        '  "prices": {\n' + ",\n".join(providers) + "\n  }\n}\n",
        encoding="utf-8",
    )
    print(f"{OUT}: {count} prices, {OUT.stat().st_size} bytes")


if __name__ == "__main__":
    main()
