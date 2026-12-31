# JSON Report Example Adapter (Go)

A compiled CurlForge Protocol v1 adapter using only the Go standard library.

## Build

Build the binary inside this directory so the filename matches `"command": "./go-report-adapter"` in `adapter.json`:

```bash
go build -o go-report-adapter .
```

Run the unit tests:

```bash
go test ./...
```

Do not commit the compiled `go-report-adapter` binary to Git (it is ignored in `.gitignore`).

## Manual Test

```bash
python3 -c 'import json; print(json.dumps({"protocol_version": 1, "input": {"format": "json", "content": open("example-input.json").read()}}))' | ./go-report-adapter
```

Expected exit code: `0`, with `"status": "success"` JSON on `stdout`.

## Install in CurlForge

1. Build `go-report-adapter` first.
2. Open CurlForge and press `Ctrl+Shift+P`.
3. Run **Manage adapters** → **Install adapter**.
4. Select this directory (`examples/adapters/go/`).
5. Review the trust warning and confirm.
6. Open **Import request**, select **JSON Report Example (Go)**, paste `example-input.json`, click **Convert**, and then **Import request**.
