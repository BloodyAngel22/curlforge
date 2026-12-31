# Security & Data Storage

CurlForge is designed as a **local-only** Linux desktop tool. There is no telemetry, no analytics,
no user account, and no cloud sync.

## Local Data Storage

CurlForge follows the XDG Base Directory Specification (`~/.local/share` when `XDG_DATA_HOME` is unset or relative):

| Data | Path | Permissions |
| --- | --- | --- |
| SQLite database (requests, collections, profiles, settings, history metadata) | `$XDG_DATA_HOME/curlforge/curlforge.sqlite3` | dir `0700`, file `0600` |
| Saved raw HTTP response bodies | `$XDG_DATA_HOME/curlforge/history/<run_id>.body` | dir `0700`, file `0600` |
| Installed external adapters | `$XDG_DATA_HOME/curlforge/adapters/<id>/` | dir `0700` |

> **Important:** The SQLite database and history body files are **not encrypted**. They rely on Unix filesystem permissions (`0700` / `0600`) and your OS user account / disk encryption.

Database schema migrations run inside transactions (`PRAGMA user_version = 3`). If a database has a newer schema version or cannot be opened cleanly, CurlForge reports an error and **never** deletes the file automatically.

## Secret Variables & System Keyring

- Variables of type **`Secret`** never store their values in SQLite plaintext (`plain_value` remains `NULL`).
- SQLite stores only an opaque reference (`curlforge:secret:<uuid>`).
- Actual secret values are stored in the Linux system keyring via D-Bus (`org.freedesktop.secrets`) using `oo7::dbus::Service` (KDE `ksecretd`/KWallet6 or GNOME Keyring).
- When updating a secret, CurlForge writes the new value under a new reference, commits SQLite, and removes the old keyring entry only **after** commit. If SQLite fails, the new keyring entry is deleted as compensation.
- **If the keyring is unavailable:** CurlForge keeps `Secret` values in memory for the current session only, shows a warning banner in the **Variables** panel, warns before closing the window, and **never** falls back to plaintext in SQLite.

## Automatic Secret Detection Limits

When creating a variable or importing via an adapter, CurlForge checks variable names by word boundaries (`camelCase`, `PascalCase`, `snake_case`, `kebab-case`, `UPPER_SNAKE_CASE`) for sensitive tokens such as `key`, `token`, `email`, `password`, `passwd`, `pwd`, `secret`, `authorization`, `auth`, `login`, `username`, `cookie`, `credential`, `credentials`, and pairs like `api_key`, `access_token`, `refresh_token`, `client_secret`, and `session_id`.

Automatic detection **cannot catch every possible secret**. Always verify variable types manually:

- Plain tokens pasted directly into the cURL **Template** editor are stored as plain text in SQLite.
- Variables marked as **`Text`**, **`Number`**, or **`Date`** are stored as plain text in SQLite.
- Copying **`Resolved`** places the final cURL command—including real secret values—onto your system clipboard.

## HTTP Execution Safety

- CurlForge **never** executes commands through `sh -c` or `bash -c`.
- Requests are parsed and validated through a single `PreparedRequest` pipeline with an explicit option allowlist.
- URLs starting with `-` are rejected; `Resolved` always emits explicit `--url`.
- Execution invokes the system `curl` binary directly as:
  `curl -q --globoff --proto =http,https --proto-redir =http,https --config -`
- Parameters and secret values are passed via stdin (`--config -`), not command-line arguments (`argv`).
- Temporary files for headers and metrics use mode `0600` and are deleted automatically when execution finishes, fails, or is cancelled.
- Response body reading enforces a streaming **20 MiB** limit. Default timeouts are **10 s** connect and **60 s** total.
- Minimum required system `curl` version: **`8.3.0`** (for `--write-out %output{...}`).

## Execution History & Privacy

- `Secret` variable values and full `Resolved` commands are **never** stored in history.
- Known secret values from the launched request snapshot (raw and URL-encoded) are redacted from stored metadata (`final_url`, `status_text`, `content_type`, headers, diagnostics, errors).
- Known sensitive response headers (`Authorization`, `Cookie`, `Set-Cookie`, `X-API-Key`, etc.) are masked as `[REDACTED]` in history metadata.
- **Raw response bodies** are saved byte-for-byte unmodified on disk (mode `0600`) so **Raw**, **Pretty**, **Tree**, and diffs stay accurate. Server responses are **not** automatically scrubbed for secrets.
- Disable saving response bodies (or all history) anytime in **Settings → History & Storage**.

## External Adapter Trust Model

External adapters are **trusted local programs**, not sandboxed. When you click **Convert**, an adapter runs with your current user permissions (it can access files and the network).

CurlForge reduces risk by:

- never executing adapters on startup, discovery, manifest validation, or installation;
- validating manifests safely and rejecting symbolic links, special files, path traversal, and overlapping directories during install;
- passing data via JSON on `stdin`/`stdout` (never via shell or command-line arguments);
- enforcing streaming limits (`2 MiB` stdin, `4 MiB` stdout, `256 KiB` stderr, `10 s` timeout) and killing the adapter's Linux process group on cancel, timeout, or overflow;
- rejecting responses that embed known `Secret` values literally in `request.curl`, `request.name`, or non-secret variable values;
- never sharing other requests, profiles, or Secret Service entries with adapters;
- never logging raw adapter input, `stdout`, or `stderr`.

Only install adapters from sources you trust and inspect.

## Removing User Data Completely

Running `./uninstall.sh` preserves all user data. To remove your local data manually:

```bash
rm -rf "${XDG_DATA_HOME:-$HOME/.local/share}/curlforge"
```

To remove stored secrets, open your keyring manager (KWalletManager or Seahorse) and delete entries whose key starts with `curlforge:secret:`.
