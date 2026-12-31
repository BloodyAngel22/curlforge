#!/usr/bin/env python3
"""Local synthetic HTTP demo server for CurlForge screenshots and GIF recordings.

Uses only the Python standard library. No external network calls, no real data.
Starts on http://127.0.0.1:8787 (override with --port).
"""

from __future__ import annotations

import argparse
import json
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import parse_qs, urlparse

COUNTERS: dict[str, int] = {"stats_calls": 0, "orders_calls": 0}


class DemoHandler(BaseHTTPRequestHandler):
    def _send_json(self, status: int, payload: dict) -> None:
        raw = json.dumps(payload, indent=2).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(raw)))
        self.send_header("X-Demo-Server", "curlforge-demo")
        self.end_headers()
        self.wfile.write(raw)

    def _profile_name(self) -> str:
        auth = self.headers.get("Authorization", "")
        if "prod" in auth.lower():
            return "production"
        if "stag" in auth.lower():
            return "staging"
        return "development"

    def do_GET(self) -> None:
        parsed = urlparse(self.path)
        query = parse_qs(parsed.query)
        profile = self._profile_name()

        if parsed.path == "/health":
            self._send_json(
                200,
                {
                    "status": "ok",
                    "service": "demo-store-api",
                    "profile": profile,
                    "timestamp": datetime.now(timezone.utc).isoformat(),
                },
            )
            return

        if parsed.path == "/v1/orders":
            COUNTERS["orders_calls"] += 1
            run = COUNTERS["orders_calls"]
            status_filter = query.get("status", ["paid"])[0]
            limit = int(query.get("limit", ["3"])[0] or 3)
            items = [
                {"id": 1001, "status": status_filter, "total": 49.50 + run, "currency": "USD"},
                {"id": 1002, "status": status_filter, "total": 120.00, "currency": "USD"},
                {"id": 1003, "status": status_filter, "total": 18.25 + (run * 2.5), "currency": "USD"},
            ][: max(1, min(limit, 3))]
            self._send_json(
                200,
                {
                    "profile": profile,
                    "run": run,
                    "count": len(items),
                    "revenue_total": round(sum(x["total"] for x in items), 2),
                    "items": items,
                },
            )
            return

        if parsed.path == "/v1/error":
            self._send_json(
                404,
                {"error": "not_found", "message": "Requested resource does not exist."},
            )
            return

        self._send_json(404, {"error": "unknown_route", "path": parsed.path})

    def do_POST(self) -> None:
        parsed = urlparse(self.path)
        length = int(self.headers.get("Content-Length", "0") or 0)
        body_raw = self.rfile.read(length) if length > 0 else b"{}"
        try:
            body = json.loads(body_raw.decode("utf-8"))
        except Exception:
            self._send_json(400, {"error": "invalid_json", "message": "Body must be valid JSON."})
            return

        if parsed.path == "/v1/statistics":
            COUNTERS["stats_calls"] += 1
            run = COUNTERS["stats_calls"]
            self._send_json(
                200,
                {
                    "profile": self._profile_name(),
                    "run": run,
                    "resource_id": body.get("resource_id", 1042),
                    "date_from": body.get("date_from", "2026-12-01"),
                    "date_to": body.get("date_to", "2026-12-31"),
                    "metrics": {
                        "requests": 12400 + (run * 350),
                        "errors": max(0, 18 - run),
                        "conversion_rate": round(3.42 + (run * 0.14), 2),
                        "revenue": round(842.50 + (run * 27.25), 2),
                    },
                },
            )
            return

        self._send_json(404, {"error": "unknown_route", "path": parsed.path})

    def log_message(self, format: str, *args) -> None:
        print(f"[demo-server] {self.address_string()} - {format % args}")


def main() -> None:
    parser = argparse.ArgumentParser(description="CurlForge synthetic demo HTTP server")
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=8787)
    args = parser.parse_args()
    server = HTTPServer((args.host, args.port), DemoHandler)
    print(f"CurlForge demo server listening on http://{args.host}:{args.port}")
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        print("\nStopped.")


if __name__ == "__main__":
    main()
