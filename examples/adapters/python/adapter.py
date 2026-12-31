#!/usr/bin/env python3
"""CurlForge Protocol v1 example adapter (Python stdlib only).

Converts a JSON configuration describing a synthetic reporting endpoint into a
CurlForge cURL template with typed variables (including a Secret API token).

Does NOT make network requests or embed secret values inside the cURL template.
"""

from __future__ import annotations

import json
import re
import sys
from typing import Any

DATE_RE = re.compile(r"^\d{4}-\d{2}-\d{2}$")
VAR_REF_RE = re.compile(r"^\{\{([a-zA-Z_][a-zA-Z0-9_]*)\}\}$")
ALLOWED_METHODS = {"GET", "POST"}


def respond(payload: dict[str, Any]) -> None:
    json.dump(payload, sys.stdout, ensure_ascii=False)
    sys.stdout.write("\n")


def fail(code: str, message: str) -> None:
    respond(
        {
            "protocol_version": 1,
            "status": "error",
            "error": {"code": code, "message": message},
            "warnings": [],
        }
    )


def shell_single_quote(value: str) -> str:
    return "'" + value.replace("'", "'\"'\"'") + "'"


def is_placeholder(value: str) -> bool:
    return bool(VAR_REF_RE.match(value))


def main() -> None:
    try:
        envelope = json.load(sys.stdin)
    except json.JSONDecodeError:
        fail("invalid_protocol_input", "Standard input is not valid Protocol v1 JSON.")
        return

    if not isinstance(envelope, dict):
        fail("invalid_protocol_input", "Protocol input must be a JSON object.")
        return

    if envelope.get("protocol_version") != 1:
        fail(
            "unsupported_protocol",
            "Only protocol_version 1 is supported by this adapter.",
        )
        return

    inp = envelope.get("input")
    if not isinstance(inp, dict) or not isinstance(inp.get("content"), str):
        fail("invalid_protocol_input", "Missing string field 'input.content'.")
        return

    raw_content = inp["content"].strip()
    if not raw_content:
        fail("empty_input", "Paste a JSON configuration object before converting.")
        return

    try:
        config = json.loads(raw_content)
    except json.JSONDecodeError as exc:
        fail("invalid_json", f"Source content is not valid JSON: {exc.msg}.")
        return

    if not isinstance(config, dict):
        fail("invalid_config", "Source JSON must be an object.")
        return

    endpoint = config.get("endpoint")
    if not isinstance(endpoint, str) or not endpoint.strip():
        fail("missing_endpoint", "Required string field 'endpoint' is missing.")
        return
    endpoint = endpoint.strip()
    if endpoint.startswith("-") or not endpoint.startswith(("http://", "https://")):
        fail(
            "invalid_endpoint",
            "Field 'endpoint' must start with http:// or https://.",
        )
        return

    method = str(config.get("method", "POST")).strip().upper()
    if method not in ALLOWED_METHODS:
        fail(
            "unsupported_method",
            f"HTTP method '{method}' is not supported (use GET or POST).",
        )
        return

    name = str(config.get("name", "JSON Report Request")).strip() or "JSON Report Request"

    variables: list[dict[str, Any]] = []
    warnings: list[str] = []

    def add_var(var_name: str, var_type: str, raw_value: Any) -> None:
        entry: dict[str, Any] = {"name": var_name, "type": var_type}
        if raw_value is not None:
            text = str(raw_value).strip()
            if text and not is_placeholder(text):
                entry["value"] = text
        variables.append(entry)

    # Always classify authentication tokens as "secret" so CurlForge stores them
    # in the system keyring instead of SQLite plaintext.
    token_raw = config.get("token")
    if token_raw is not None:
        add_var("apiToken", "secret", token_raw)
    else:
        add_var("apiToken", "secret", None)
        warnings.append("No 'token' field found; fill in 'apiToken' before sending.")

    resource_raw = config.get("resource_id")
    if resource_raw is None:
        fail("missing_resource_id", "Required field 'resource_id' is missing.")
        return
    resource_text = str(resource_raw).strip()
    if not resource_text:
        fail("missing_resource_id", "Field 'resource_id' must not be empty.")
        return
    if not is_placeholder(resource_text) and not re.fullmatch(r"-?\d+(\.\d+)?", resource_text):
        fail("invalid_resource_id", "Field 'resource_id' must be numeric or '{{resourceId}}'.")
        return
    add_var("resourceId", "number", resource_raw)

    date_from = config.get("date_from")
    date_to = config.get("date_to")
    if date_from is not None:
        df_text = str(date_from).strip()
        if df_text and not is_placeholder(df_text) and not DATE_RE.match(df_text):
            fail("invalid_date", "Field 'date_from' must use YYYY-MM-DD format.")
            return
        add_var("dateFrom", "date", df_text)
    if date_to is not None:
        dt_text = str(date_to).strip()
        if dt_text and not is_placeholder(dt_text) and not DATE_RE.match(dt_text):
            fail("invalid_date", "Field 'date_to' must use YYYY-MM-DD format.")
            return
        add_var("dateTo", "date", dt_text)

    if method == "POST":
        body: dict[str, Any] = {"resource_id": 0}
        if date_from is not None:
            body["date_from"] = "{{dateFrom}}"
        if date_to is not None:
            body["date_to"] = "{{dateTo}}"
        extra = config.get("extra_params")
        if isinstance(extra, dict):
            for key, value in extra.items():
                if isinstance(key, str) and key:
                    body[key] = value
        # Replace placeholder 0 with bare numeric {{resourceId}} template token.
        body_json = json.dumps(body, ensure_ascii=False).replace(
            '"resource_id": 0', '"resource_id": {{resourceId}}', 1
        )
        curl_cmd = (
            f"curl -X POST --url {shell_single_quote(endpoint)}"
            " -H 'Authorization: Bearer {{apiToken}}'"
            " -H 'Content-Type: application/json'"
            " -H 'Accept: application/json'"
            f" --data-raw {shell_single_quote(body_json)}"
        )
    else:
        parts = [
            f"curl -G --url {shell_single_quote(endpoint)}",
            "-H 'Authorization: Bearer {{apiToken}}'",
            "-H 'Accept: application/json'",
            "--data-urlencode 'resource_id={{resourceId}}'",
        ]
        if date_from is not None:
            parts.append("--data-urlencode 'date_from={{dateFrom}}'")
        if date_to is not None:
            parts.append("--data-urlencode 'date_to={{dateTo}}'")
        extra = config.get("extra_params")
        if isinstance(extra, dict):
            for key, value in extra.items():
                if isinstance(key, str) and key:
                    pair = f"{key}={value}"
                    parts.append(f"--data-urlencode {shell_single_quote(pair)}")
        curl_cmd = " ".join(parts)

    respond(
        {
            "protocol_version": 1,
            "status": "success",
            "request": {
                "name": name,
                "curl": curl_cmd,
                "variables": variables,
            },
            "warnings": warnings,
        }
    )


if __name__ == "__main__":
    main()
