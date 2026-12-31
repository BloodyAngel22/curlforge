# JSON Report Example Adapter (Python)

A complete, runnable CurlForge Protocol v1 adapter using only the Python standard library.

## What It Converts

Input JSON (example in `example-input.json`):

```json
{
  "name": "Daily Metrics Report",
  "endpoint": "https://api.example.com/v1/statistics",
  "method": "POST",
  "token": "demo-token-replace-me",
  "resource_id": 1042,
  "date_from": "2026-12-01",
  "date_to": "2026-12-31",
  "extra_params": {
    "group_by": "day"
  }
}
```

Output: a CurlForge cURL template referencing:

- `{{apiToken}}` (`secret` — stored in your system keyring, never embedded literally in `curl`)
- `{{resourceId}}` (`number`)
- `{{dateFrom}}` (`date`)
- `{{dateTo}}` (`date`)

## Manual Test

Make sure `adapter.py` is executable:

```bash
chmod +x adapter.py
```

Run it directly with a Protocol v1 request envelope:

```bash
python3 -c 'import json; print(json.dumps({"protocol_version": 1, "input": {"format": "json", "content": open("example-input.json").read()}}))' | ./adapter.py
```

Expected exit code: `0`, with `"status": "success"` JSON on `stdout`.

## Install in CurlForge

1. Open CurlForge and press `Ctrl+Shift+P`.
2. Run **Manage adapters** → **Install adapter**.
3. Select this folder (`examples/adapters/python/`).
4. Review the trust warning and confirm.
5. Open **Import request** (`Ctrl+Shift+P` → `Import request`), choose **JSON Report Example (Python)**, paste `example-input.json`, click **Convert**, and then **Import request**.
