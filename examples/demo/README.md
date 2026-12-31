# Recording CurlForge Demo GIFs

This directory provides a completely isolated, synthetic demo environment for recording
real CurlForge screen captures without touching your personal database, history, or keyring.

> **Status in v0.1.0:** All 6 demonstration GIFs in `assets/demos/` were recorded live inside an isolated headless **Sway 1.9** (`1280×800`, Ubuntu 24.04 LTS container, separate `dbus-run-session`, isolated `XDG_*` directories) driving the real CurlForge binary against `examples/demo/server.py`. Because no interactive unlock prompt was available in the headless container, `Secret` variables operated in CurlForge's real session-only fallback mode (no fake keyring storage claimed).

## Isolation Warning

Setting only `XDG_DATA_HOME`, `XDG_CONFIG_HOME`, and `XDG_CACHE_HOME` isolates SQLite, history, and adapters — it does **not** isolate your desktop Secret Service (`KWallet` / `GNOME Keyring`). Always run isolated demos inside a dedicated `dbus-run-session`.

## 1. Start the Isolated Demo Environment

Start the local synthetic HTTP server (Python stdlib only):

```bash
python3 examples/demo/server.py --port 8787
```

Launch CurlForge with temporary XDG directories (separate SQLite, history, and adapters):

```bash
DEMO_DIR="$(mktemp -d)"
XDG_DATA_HOME="${DEMO_DIR}/share" \
XDG_CONFIG_HOME="${DEMO_DIR}/config" \
  ./target/release/curlforge
```

Set the window size to **1280 × 800** (or **1440 × 900**) and hide desktop notifications.
Use only synthetic tokens such as `staging-demo-token` or `prod-demo-token`.

## 2. Demo Scenarios

### GIF 1: `assets/demos/quick-start.gif` (10–15 s)
1. Click **New request** (`Ctrl+N`) and name it `List Orders`.
2. Paste:
   ```bash
   curl -X GET 'http://127.0.0.1:8787/v1/orders?status=paid&limit=3' -H 'Accept: application/json'
   ```
3. Click **Format** (`Ctrl+Shift+F`).
4. Click **Send** (`Ctrl+Enter`).
5. View the `200 OK` response in **Pretty** and switch briefly to **Tree**.

### GIF 2: `assets/demos/variables-profiles.gif` (15–25 s)
1. Select `paid` in the URL and click **Variable** (`Ctrl+Shift+E`) → `status` (`Text`).
2. Add `-H 'Authorization: Bearer staging-demo-token'`, select the token, create `apiToken` (`Secret`).
3. Create a second profile named `Production` with `apiToken = prod-demo-token`.
4. Switch between `Default` / `Production`, toggle **Resolved**, and click **Send**.

### GIF 3: `assets/demos/adapter-import.gif` (20–30 s)
1. Install `examples/adapters/python/` via `Ctrl+Shift+P` → **Manage adapters** → **Install adapter**.
2. Open **Import request**.
3. Paste `examples/adapters/python/example-input.json` (with `"endpoint": "http://127.0.0.1:8787/v1/statistics"`).
4. Click **Convert**.
5. Review the formatted cURL and detected variables (`apiToken` as `Secret`).
6. Click **Import request**, then **Send** (`Ctrl+Enter`).

### GIF 4: `assets/demos/history-diff.gif` (10–20 s)
1. Run `POST /v1/statistics` twice (the demo server increments `requests`, `conversion_rate`, and `revenue` on each call).
2. Switch the response pane to **History**.
3. Select the two runs and click **Compare**.
4. Switch to **JSON Diff** and highlight the changed numeric values and percentages.

### GIF 5: `assets/demos/collections.gif` (8–15 s)
1. Create root collection `Demo Store API` and nested collection `Orders`.
2. Drag requests into `Orders` and reorder across collections.
3. Drag a collection under another collection.
4. Type `orders` in the sidebar search box.

### GIF 6: `assets/demos/appearance.gif` (10–20 s)
1. Press `Ctrl+,` and open **Appearance**.
2. Switch through `Graphite Dark`, `Tokyo Night`, and `Nord`.
3. Switch to `Light` mode and preview `GitHub Light` and `Solarized Light`.
4. Change density (`Compact` → `Comfortable` → `Spacious`) and adjust editor font size (`14 px` → `16 px`).

## 3. Convert & Optimize with FFmpeg

Record the CurlForge window region to MP4/MKV (for example with OBS Studio or `wf-recorder`), then convert to an optimized 12 FPS palette GIF (aim for 1–3 MiB each):

```bash
ffmpeg -i input.mp4 \
  -vf "fps=12,scale=1280:-1:flags=lanczos,split[s0][s1];[s0]palettegen=max_colors=128:stats_mode=diff[p];[s1][p]paletteuse=dither=bayer:bayer_scale=3" \
  -loop 0 assets/demos/quick-start.gif
```

If `gifsicle` is installed, you can shrink it further:

```bash
gifsicle -O3 --lossy=40 assets/demos/quick-start.gif -o assets/demos/quick-start.gif
```
