# External Adapter Development Guide

External adapters are standalone local programs that convert arbitrary source formats
(JSON, YAML, XML, key-value text, etc.) into a single CurlForge request template.

```text
Custom source data
        |
        v
External adapter (Protocol v1 JSON over stdin/stdout)
        |
        v
cURL template + typed variable definitions
        |
        v
CurlForge request (profiles, secrets, execution, history, diff)
```

Adapters are **not** background services, network plugins, or MCP servers.
Each conversion runs one process invocation, reads one JSON object from `stdin`, writes one
JSON response to `stdout`, and exits. Your adapter does **not** need to execute HTTP requests.

For the exact wire specification and field rules, see [adapter-protocol.md](adapter-protocol.md).

## Ready-to-Run Examples

- **Python (JSON config, stdlib only):** [`examples/adapters/python/`](../examples/adapters/python/)
- **Go (JSON config, stdlib only):** [`examples/adapters/go/`](../examples/adapters/go/)
- **Python (key=value text, minimal):** [`examples/adapters/kv-example/`](../examples/adapters/kv-example/)

## Step-by-Step: Build Your Own Adapter

### 1. Create the adapter directory

Choose a unique lowercase ID matching `^[a-z0-9][a-z0-9._-]*$` (max 64 chars):

```text
my-json-adapter/
├── adapter.json
└── my-adapter          # script with shebang or compiled binary
```

Do not include symbolic links or special files (FIFO, socket, device) inside the directory.

### 2. Write `adapter.json`

```json
{
  "id": "my-json-adapter",
  "name": "My JSON Adapter",
  "version": "1.0.0",
  "protocol_version": 1,
  "description": "Convert custom JSON configs into CurlForge requests",
  "command": "./my-adapter",
  "args": [],
  "input_formats": ["json"]
}
```

`command` must be a relative path inside the adapter directory pointing to a regular executable file (`chmod +x`).

### 3. Read the Protocol v1 envelope from `stdin`

CurlForge sends:

```json
{
  "protocol_version": 1,
  "input": {
    "format": "json",
    "content": "{ \"endpoint\": \"https://api.example.com/v1/statistics\", \"method\": \"POST\", \"token\": \"{{apiToken}}\", \"resource_id\": 1042 }"
  }
}
```

Check `protocol_version == 1`. If unsupported, return a structured `"error"` response with exit code `0`.

### 4. Build the cURL template and declare variables

- Escape literal values safely with single quotes (`'` → `'"'"'`).
- Reject endpoints starting with `-`.
- Use `{{varName}}` placeholders for reusable and sensitive fields.
- Declare every referenced placeholder in `request.variables` using types `"text"`, `"number"`, `"date"`, or `"secret"`.
- **Never** put real secret values directly in `request.curl`, `request.name`, non-secret variable values, `warnings`, or `error.message`. Put them only in a `"secret"` variable's `value` field (or omit `value` to leave it empty).

### 5. Write the JSON response to `stdout`

Success example (exit code `0`):

```json
{
  "protocol_version": 1,
  "status": "success",
  "request": {
    "name": "Daily Metrics Report",
    "curl": "curl -X POST --url 'https://api.example.com/v1/statistics' -H 'Authorization: Bearer {{apiToken}}' -H 'Content-Type: application/json' --data-raw '{\"resource_id\":{{resourceId}}}'",
    "variables": [
      { "name": "apiToken", "type": "secret" },
      { "name": "resourceId", "type": "number", "value": "1042" }
    ]
  },
  "warnings": []
}
```

Error example (exit code `0`):

```json
{
  "protocol_version": 1,
  "status": "error",
  "error": {
    "code": "missing_endpoint",
    "message": "Required field 'endpoint' is missing."
  },
  "warnings": []
}
```

Note: CurlForge also automatically elevates variable names detected as sensitive (such as `token`, `apiKey`, `password`, `email`, `secret`) from `"text"` to `"secret"`. Still, always declare secrets explicitly as `"secret"`.

### 6. Test manually from the terminal

```bash
chmod +x ./my-adapter
printf '%s\n' '{"protocol_version":1,"input":{"format":"json","content":"{\"endpoint\":\"https://api.example.com/v1/statistics\",\"resource_id\":1042}"}}' | ./my-adapter
```

Verify:
- Exit code is `0` for both valid and invalid inputs.
- Output is valid UTF-8 JSON on `stdout` (do not print debug logs to `stdout`).
- Invalid input, missing fields, and unsupported `protocol_version` return `"status": "error"`.
- No secret plaintext appears in `request.curl` or `request.name`.

### 7. Install and test in CurlForge

1. Click **Adapters** in the bottom-left sidebar (or press `Ctrl+Shift+P` → **Manage adapters**).
2. Click **Install adapter** and select your adapter folder (or its `adapter.json`).
3. Confirm the trust warning.
4. Click **Import request**, pick your adapter, paste sample input, and click **Convert**.
5. Inspect the auto-formatted cURL and detected variables (secrets are masked), then click **Import request**.
6. Fill in any empty values (like `apiToken`) and execute with `Ctrl+Enter`.

To update an adapter later, install the new version over the same `id` and confirm replacement. If replacement fails, CurlForge keeps the previous working version intact.
