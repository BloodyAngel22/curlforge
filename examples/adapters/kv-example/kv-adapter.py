#!/usr/bin/env python3
"""Minimal synthetic CurlForge Protocol v1 adapter example.

Converts lines like:
    method=GET
    url=https://example.com/api
    item_id=12345
into a cURL template with a typed `item_id` variable.
"""

import json
import sys


def respond(payload: dict) -> None:
    json.dump(payload, sys.stdout, ensure_ascii=False)
    sys.stdout.write("\n")


def main() -> None:
    try:
        msg = json.load(sys.stdin)
    except Exception:
        respond({
            "protocol_version": 1,
            "status": "error",
            "error": {
                "code": "invalid_protocol_input",
                "message": "Input is not valid protocol JSON.",
            },
            "warnings": [],
        })
        return

    if msg.get("protocol_version") != 1:
        respond({
            "protocol_version": 1,
            "status": "error",
            "error": {
                "code": "unsupported_protocol",
                "message": "Only protocol_version 1 is supported.",
            },
            "warnings": [],
        })
        return

    content = (msg.get("input") or {}).get("content") or ""
    pairs: dict[str, str] = {}
    for raw_line in content.splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        key, val = line.split("=", 1)
        pairs[key.strip()] = val.strip()

    url = pairs.get("url", "")
    method = pairs.get("method", "GET").upper()
    if not url or url.startswith("-"):
        respond({
            "protocol_version": 1,
            "status": "error",
            "error": {
                "code": "missing_url",
                "message": "Provide a valid 'url=https://...' line.",
            },
            "warnings": [],
        })
        return

    if method not in ("GET", "POST"):
        respond({
            "protocol_version": 1,
            "status": "error",
            "error": {
                "code": "unsupported_method",
                "message": f"Method '{method}' is not supported (use GET or POST).",
            },
            "warnings": [],
        })
        return

    safe_url = url.replace("'", "'\"'\"'")
    variables = []
    if "item_id" in pairs:
        item_id = pairs["item_id"]
        if method == "GET":
            curl = f"curl -G --url '{safe_url}' --data-urlencode 'item_id={{{{item_id}}}}'"
        else:
            curl = f"curl -X POST --url '{safe_url}' --data-urlencode 'item_id={{{{item_id}}}}'"
        var_entry = {"name": "item_id", "type": "number"}
        if item_id:
            var_entry["value"] = item_id
        variables.append(var_entry)
    else:
        curl = (
            f"curl --url '{safe_url}'"
            if method == "GET"
            else f"curl -X POST --url '{safe_url}'"
        )

    respond({
        "protocol_version": 1,
        "status": "success",
        "request": {
            "name": pairs.get("name", "Key-Value Request"),
            "curl": curl,
            "variables": variables,
        },
        "warnings": [],
    })


if __name__ == "__main__":
    main()
