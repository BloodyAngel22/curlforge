# CurlForge External Adapter Protocol (v1)

External adapters are standalone executables that convert arbitrary source text (JSON, XML, YAML, key-value, plain text, etc.) into a single CurlForge cURL template with typed variables.

CurlForge stays completely domain-agnostic: it does **not** run background adapter processes, embed interpreters, use HTTP/IPC servers, or know provider-specific config formats.

## Directory Layout

Each adapter lives in its own directory containing `adapter.json` and its executable:

```text
my-adapter/
├── adapter.json
└── my-adapter          # compiled binary or executable script with shebang
```

Installed adapters are stored under:

- `$XDG_DATA_HOME/curlforge/adapters/<id>/` (when `XDG_DATA_HOME` is absolute)
- `~/.local/share/curlforge/adapters/<id>/` (fallback)

The filesystem is the single source of truth; adapter binaries are never stored in SQLite.

## Manifest (`adapter.json`)

```json
{
  "id": "kv-example",
  "name": "Key-Value Example",
  "version": "1.0.0",
  "protocol_version": 1,
  "description": "Convert key=value lines into a cURL template",
  "command": "./kv-adapter.py",
  "args": [],
  "input_formats": ["text"]
}
```

| Field | Required | Rules |
| --- | --- | --- |
| `id` | yes | Unique stable ID matching `^[a-z0-9][a-z0-9._-]*$` (max 64 chars, no `..` or slashes). Must match the installed directory name. |
| `name` | yes | Non-empty display name. |
| `version` | yes | Non-empty version string (e.g. `1.0.0`). |
| `protocol_version` | yes | Must be `1`. |
| `command` | yes | Relative path inside the adapter directory (no absolute paths, no `..`, no symbolic links). Must point to a regular executable file (`+x`). |
| `description` | no | Short summary shown in the Adapters manager and Import dialog. |
| `args` | no | Array of static string arguments passed directly via exec (never through a shell). |
| `input_formats` | no | Hint list for the Import UI (e.g. `["json", "text"]`). If omitted, plain text is accepted. |

CurlForge never executes an adapter to read or validate its manifest.

## Wire Protocol (v1)

- Transport: **UTF-8 JSON** over `stdin` / `stdout`.
- Lifecycle: one process invocation = one conversion. `stdin` is closed immediately after writing the request message.
- Exit code: return `0` for both `"success"` and structured `"error"` JSON responses. Non-zero exit codes are reported as process failures (raw `stderr` is not dumped to the user by default).

### Request (`stdin`)

```json
{
  "protocol_version": 1,
  "input": {
    "format": "text",
    "content": "method=GET\nurl=https://example.com/api\nitem_id=12345"
  }
}
```

CurlForge passes `content` as an unmodified string and does not parse it as JSON.

### Success Response (`stdout`)

```json
{
  "protocol_version": 1,
  "status": "success",
  "request": {
    "name": "Example request",
    "curl": "curl -G 'https://example.com/api' --data-urlencode 'item_id={{item_id}}'",
    "variables": [
      {
        "name": "item_id",
        "type": "number",
        "value": "12345"
      }
    ]
  },
  "warnings": []
}
```

- Exactly **one** request per response (no batch import in v1).
- `request.curl` is validated using CurlForge's existing static cURL parser (same allowlist and safety checks as the editor). Shell syntax (`|`, `&&`, `$(...)`, etc.) is rejected.
- `variables`:
  - `name` must match `^[a-zA-Z_][a-zA-Z0-9_]*$` (max 64 chars) with no duplicates.
  - `type` must be one of: `"text"`, `"number"`, `"date"`, `"secret"`.
  - `value` is optional (`null` or omitted creates an empty variable).
  - Provided values are validated (`number` = finite decimal, `date` = valid `YYYY-MM-DD`).
  - Every `{{var}}` referenced in `request.curl` must be declared in `variables`.
- **Secrets:** Never embed a known `secret` value literally inside `request.curl`, `request.name`, or non-secret variable values (CurlForge rejects those responses without echoing the secret value). Pass it only through a `"secret"` variable's `value` field. The adapter author is responsible for classifying secret values properly and never putting them into arbitrary text, error, or warning fields. CurlForge stores declared secrets in the system keyring (or memory-only with a warning if the keyring is unavailable) and never writes them to SQLite plaintext or logs.
- `warnings`: optional array of non-blocking string messages shown in the preview. Known secret values are redacted from warnings.

### Error Response (`stdout`)

```json
{
  "protocol_version": 1,
  "status": "error",
  "error": {
    "code": "unsupported_format",
    "message": "The provided input cannot be converted."
  },
  "warnings": []
}
```

## Runtime Limits

| Limit | Default |
| --- | ---: |
| Max `stdin` payload | 2 MiB |
| Max `stdout` read | 4 MiB |
| Max `stderr` read | 256 KiB |
| Execution timeout | 10 seconds |

`stdout` and `stderr` are read independently with streaming size enforcement. On cancel, timeout, or stream overflow, CurlForge kills the adapter's process group (`SIGKILL`) on Linux and cleans up resources.

## Trust Model

Adapters are **trusted local programs**, not sandboxed. When executed, an adapter can access files, network, and other resources available to the current user. CurlForge displays a trust warning before installation and minimizes its own risk by:

- never running adapters on startup, discovery, or install;
- never passing secrets via command-line arguments;
- never logging raw input, full `stdout`, or raw `stderr`;
- never auto-saving source input or auto-executing generated HTTP requests;
- never sharing other requests, profiles, or Secret Service entries with adapters.

## Installation & Removal

- **Install:** Command Palette (`Ctrl+Shift+P`) → `Manage adapters` → `Install adapter` (select an unpacked folder or `adapter.json`). Copies only regular files and directories atomically through a staging directory; rejects **all** symbolic links (self, parent, cyclic, internal, external) and special files (FIFO, socket, device); rejects overlapping source/managed/staging directories; asks before replacing an existing version and keeps the previous working version if replacement fails.
- **Remove:** Deletes only the adapter's managed directory. Previously imported requests are independent CurlForge entities and keep working with their variables, profiles, secrets, and history.

## Runnable Examples

- **Python JSON adapter (stdlib only):** [`examples/adapters/python/`](../examples/adapters/python/)
- **Go JSON adapter (stdlib only):** [`examples/adapters/go/`](../examples/adapters/go/)
- **Minimal Python key=value adapter:** [`examples/adapters/kv-example/`](../examples/adapters/kv-example/)

For a step-by-step tutorial, see [adapter-development.md](adapter-development.md).

To verify compatibility:

1. Build or `chmod +x` your adapter executable.
2. Pipe a sample v1 request JSON into `stdin` and confirm exit code `0` with valid v1 response JSON on `stdout`.
3. Install the directory in CurlForge and test **Convert**, **Cancel**, error responses, and **Import request**.
