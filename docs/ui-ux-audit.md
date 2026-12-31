# CurlForge — UI/UX Audit (Stage 6.1)

This document records the research findings, locked GPUI Kit API facts, baseline measurements, and prioritized UI/UX defects found before implementing Stage 6.

> Sources are separated into (a) expert guidelines, (b) observed developer-tool patterns, and (c) CurlForge design decisions.

## 1. Research Summary

### Expert Guidelines

| Source | Key Principles Applied to Desktop Developer Tool |
|---|---|
| **KDE HIG** (`develop.kde.org/hig`) | Align with Plasma/Wayland conventions; keep controls simple by default with advanced options accessible; use adaptive density and clear structural hierarchy tied to a predictable grid (`gridUnit`). |
| **GNOME HIG** (`developer.gnome.org/hig`) | Consistent spacing rhythm; minimal font weights (regular `400`, semibold `600`); scalable logical sizes; header/title clarity; keep dialogs focused on task scope. |
| **Microsoft Windows Design** (`learn.microsoft.com/windows/apps/design`) | 4/8 px spacing grid; adaptive compact vs standard density for data-heavy apps; dimmed modal backdrops with bottom-right primary/secondary action order. |
| **Apple HIG** (`developer.apple.com/design/human-interface-guidelines`) | Calm desktop chrome (13–14 px UI text, 1–3 ft viewing distance); unified toolbars; resizable split views instead of nested modal clutter. |
| **WCAG 2.2** (`w3.org/TR/WCAG22`) | Text contrast `>= 4.5:1` (normal) / `>= 3:1` (large); non-text UI contrast `>= 3:1` (SC 1.4.11); minimum interactive target `>= 24×24 px` (SC 2.5.8); visible focus indicator (SC 2.4.7 / 2.4.13); never rely on color alone. |
| **Nielsen Norman Group** (`nngroup.com`) | Clear visual hierarchy, consistent action placement, concise empty states without orphan words, persistent actionable error feedback. |
| **Material Design 3** (`m3.material.io`) | Semantic surface elevation roles (canvas / sidebar / header / elevated modal) instead of heavy nested borders. |

### Observed Patterns in Developer Tools

- **Zed / VS Code:** Minimal chrome, unified semantic theme tokens covering both UI and code editor gutters, fast keyboard-first command palette (`Ctrl+Shift+P`) and quick search (`Ctrl+P`), distinct active-line highlight and line-number contrast.
- **Bruno / Insomnia / Postman:** Split-pane request/response layouts (both vertical and horizontal), clear environment/profile selector, explicit status badges with code + duration + size.
- **Linear:** High-density scannable rows with clear active-row indicator, restrained borders, strong muted-text readability, and crisp segmented controls.
- **DataGrip / Kate:** Independent editor font sizing decoupled from UI chrome density; monospace alignment for tabular numbers and diffs.

### CurlForge Design Decisions

- Keep a **4 px base grid** (`4 / 8 / 12 / 16 / 24 / 32 px`) matching Windows/Zed/Linear density while preserving calm Linux desktop proportions.
- Support **3 density levels** (`Compact`, `Comfortable`, `Spacious`) where even `Compact` keeps all clickable targets `>= 26 px` (above WCAG 2.2 SC 2.5.8 `24 px` floor).
- Keep **editor font size independent** (`11–22 px`, default `14 px`) across all code editors and monospace previews/diffs.
- Use **zero decorative gradients, blur/glassmorphism, or background polling**.

## 2. Locked GPUI / GPUI Kit Facts (`Cargo.lock`)

- `gpui-kit 1.2.0`, `gpui-component 1.2.0`, `gpui-base 1.2.0`, `gpui-fast 0.1.25`, `gpui-fast-linux 0.1.25`.
- **System Dark/Light detection:** `gpui-fast-linux` listens natively to XDG Desktop Portal `XDPEvent::WindowAppearance`. `window.appearance()` + `cx.observe_window_appearance(window, ...)` work on Wayland without spawning external commands or polling.
- **Editor theming:** `gpui-component`'s `Editor::render` reads:
  - `cx.theme().editor_background()` -> **`theme.highlight_theme.style.editor_background`** (previously not populated by CurlForge!).
  - `editor_active_line`, `editor_gutter_background`, `editor_line_number`, `editor_active_line_number`, `editor_invisible`, `status.*` from `theme.highlight_theme`.
  - `foreground`, `muted_foreground`, `selection`, `caret`, `border`, `ring` from `theme.colors`.
- **Editor font size:** `Editor::render` applies `.font_family(cx.theme().mono_font_family.clone()).text_size(cx.theme().mono_font_size).line_height(relative(1.5))`. Updating `theme.mono_font_size` updates all `Editor` instances proportionally without recreating editor state or losing cursor/selection/scroll.
- **Highlighters:** `InputHighlighter::styles(range, resolver)` receives `resolver: &dyn HighlightStyleResolver`, backed by `theme.highlight_theme`. Switching to shared/dynamic palette lookup updates all highlighters live when the theme changes.
- **Icon assets:** `gpui-kit-assets::Assets` does **not** bundle `Download`, `Puzzle`, or `Monitor`. Missing icons render silently as blank empty gaps.

## 3. Baseline Measurements (Before Stage 6)

Captured on Linux Wayland inside an isolated `kwin_wayland --virtual --width 1440 --height 900` session with a temporary `XDG_DATA_HOME` (never touching user desktop or data):

- **Baseline commit:** `c73cc838abd125aa18514b30de6a9b20f1b29657` (`main`)
- **Release binary size:** `72,290,064` bytes (`69 MiB`)
- **RSS / PSS:** `125,140 kB` RSS / `92,135 kB` PSS
- **Threads:** `26`
- **Idle CPU (4 s window after startup settle):** `0.00%`
- **Baseline screenshot:** `docs/screenshots/before-empty-workspace.png`

## 4. Prioritized Audit Findings

### P0 — Broken / Visual Bugs (Confirmed in Screenshot & Source)

| ID | Area | Issue | Location | Fix Stage |
|---|---|---|---|---|
| **A-01** | Icons | `LucideIcon::Download` and `LucideIcon::Puzzle` are missing from `ExtraIcons`, leaving invisible blank gaps in sidebar header, Import buttons, empty states, and Adapters footer row. | `src/main.rs:26-65`, `src/ui/sidebar.rs`, `src/ui/app.rs`, `src/ui/import_modal.rs`, `src/ui/adapters_view.rs` | 6.2 |
| **A-02** | Highlighters | `CurlHighlighter` and `ResponseHighlighter` hardcode `SyntaxPalette::dark()` at creation time; switching themes leaves editors dark-styled. | `src/ui/highlighter.rs:38`, `src/ui/response_highlighter.rs:56` | 6.4 |
| **A-03** | Tree views | `response_view::render_tree_body` and `history_view::render_history_response_body` call `SyntaxPalette::dark()` directly. | `src/ui/response_view.rs:817`, `src/ui/history_view.rs:1008` | 6.4 |
| **A-04** | Theme binding | `CurlForgeApp::render` hardcodes `SurfaceColors::dark()` and never sets `theme.highlight_theme` (so editor bg/gutter/active line/line numbers do not match active theme). | `src/ui/app.rs:4911`, `src/ui/theme.rs:190` | 6.4 |
| **A-05** | Hardcoded colors | Hardcoded `rgb(...)` warning/accent/variable colors break light themes (`0x1f1c14`, `0x3f3620`, `0x2a2314`, `0x7aa2f7`, `0x67e8f9`). | `src/ui/response_view.rs:638,640,748,750,1107`, `src/ui/history_view.rs:1194,1508`, `src/ui/variables_panel.rs:435` | 6.4 |
| **A-06** | Border bug | In history rows, calling `.border_b_1().border_color(sep).border_l_2().border_color(accent)` overwrites the bottom separator color with the accent color. | `src/ui/history_view.rs:385-393` | 6.2 |

### P1 — Sizing, Consistency & Dialog System

| ID | Area | Issue | Location | Fix Stage |
|---|---|---|---|---|
| **A-07** | Sidebar clutter | `Import request` appears 4 times on the empty workspace screen (header icon, full-width button below search, sidebar empty state, center empty state). Remove redundant full-width button under search input; keep crisp icon button + empty-state actions + command palette. | `src/ui/sidebar.rs:122-133` | 6.2 |
| **A-08** | Component heights | `history_view.rs:1372` uses forbidden `.xsmall()` button; `variables_panel.rs:448` uses `h(24)` next to `32×32` icon button; `adapters_view.rs:648` uses `h(28)`; `history_view.rs:684,713,1132` use `h(32)`/`h(26)` custom bars and ad-hoc tabs instead of `segmented_tab`. | Multiple UI files | 6.2 |
| **A-09** | Typography | Extensive use of `.text_xs()` and hardcoded `10 px`/`11 px` text instead of density-aware typography tokens. | `src/ui/response_view.rs`, `src/ui/history_view.rs`, `src/ui/sidebar.rs`, `src/ui/variables_panel.rs`, `src/ui/settings_view.rs`, `src/ui/overlays.rs` | 6.2 |
| **A-10** | Settings dialog | Fixed `720×500 px` is too small for the Appearance tab (13 theme previews, mode selector, density, editor font size). Promote Settings to a responsive Large Workspace Dialog (`~85%` width/height with sensible max bounds) with scrollable body and fixed header/footer. | `src/ui/settings_view.rs:161-165`, `src/ui/app.rs:4662` | 6.3 |
| **A-11** | Adapters dialog | `Adapters` modal uses fixed `740 px` width and `max_h(380 px)` inner list; promote to responsive Medium/Large adaptive dialog. | `src/ui/adapters_view.rs:492,754-767` | 6.3 |
| **A-12** | CreateVariable modal | Duplicates dialog chrome manually instead of reusing `modal_shell`. | `src/ui/app.rs:4159-4316` | 6.3 |
| **A-13** | Modal categories | Standardize `Small Dialog`, `Medium Dialog`, and `Large Workspace Dialog` sizes via `DialogSize` in `components.rs` so dialogs adapt smoothly across `1024×768` to `2560×1600`. | `src/ui/components.rs`, `src/ui/app.rs`, `src/ui/adapters_view.rs`, `src/ui/import_modal.rs`, `src/ui/settings_view.rs` | 6.3 |
| **A-14** | Workspace splits | `ResponseLayoutMode::Bottom` response min height is only `90 px`; `ResponseLayoutMode::Right` left editor/variables split lacks persistent `ResizableState`; `main_split` uses hardcoded initial center widths. | `src/ui/app.rs:4984-5076` | 6.3 |
| **A-15** | Appearance settings | Currently a static text label `"Graphite Dark (default)"`. Needs System/Light/Dark mode, 13-theme visual preview picker, 3 density modes, independent editor font size (`11–22 px`), and Reset Appearance Settings. | `src/ui/settings_view.rs:228-257`, `src/model/storage.rs` | 6.5–6.6 |

### P2 — Polish & Readability

| ID | Area | Issue | Location | Fix Stage |
|---|---|---|---|---|
| **A-16** | Empty workspace | Card subtitle wraps to 3 lines with orphan word `locally.`. Refine copy and card width (`500 px`), add clear visual hierarchy, and avoid repeating identical `"No request selected"` text awkwardly in Variables panel. | `src/ui/app.rs:3589-3605`, `src/ui/variables_panel.rs:59-64` | 6.2 |
| **A-17** | Status bar | Shows `Ln 1, Col 1` even when no request is selected. | `src/ui/app.rs:4083-4087` | 6.2 |
| **A-18** | About tab | Still displays outdated `"0.1.0 (Stage 4.2 UI/UX Redesign)"` text. | `src/ui/settings_view.rs:565` | 6.6 |
| **A-19** | Import modal | Ensure collection selector scales gracefully when many collections exist (avoid overflowing footer wrap), and use theme-aware `warning_border` / `danger_border` instead of raw `colors.warning` / `colors.danger` borders on banners. | `src/ui/import_modal.rs:1070,1103,1135,1267-1304` | 6.3–6.4 |
| **A-20** | History detail/diff | History response text preview and text diff should respect editor font size (`mono_font_size`) and line height; use `segmented_tab` consistently across detail and diff toggles. | `src/ui/history_view.rs:746,899,1166,1317,1464` | 6.2, 6.6 |

## 5. Implementation Plan

1. **Stage 6.2 (Design System & Components):** Add missing icons (`Download`, `Puzzle`, `Monitor`) to `ExtraIcons`, refactor `theme.rs` tokens into clean sections (`Color Tokens`, `Layout Tokens`, `Typography Tokens`, `Component Tokens`, `Syntax Tokens`) with `DensityMetrics`, refine `components.rs` (`DialogSize`, consistent button/tab/badge/banner/checkbox helpers), fix sidebar clutter, history row border bug, and `.xsmall()` / `.text_xs()` inconsistencies.
2. **Stage 6.3 (Layout & Dialogs):** Promote Settings and Adapters to responsive dialog categories, unify `CreateVariable` on `modal_shell`, improve `ImportRequest` responsiveness and collection picker, and improve workspace split minimums/defaults.
3. **Stage 6.4 (Theme Architecture):** Replace hardcoded `SurfaceColors::dark()` / `SyntaxPalette::dark()` / raw `rgb()` calls everywhere with semantic tokens from the active `ColorTheme`. Wire `theme.highlight_theme` and dynamic `SyntaxPalette` (`Rc<Cell<SyntaxPalette>>`) so live switching updates every UI element, editor, gutter, highlighter, diff, modal, and toast immediately without losing state.
4. **Stage 6.5 (13 Built-in Themes):** Implement 6 dark themes (`One Dark`, `Catppuccin Mocha`, `Tokyo Night`, `Nord`, `Gruvbox Dark`, `GitHub Dark`), 6 light themes (`GitHub Light`, `Catppuccin Latte`, `Solarized Light`, `Rosé Pine Dawn`, `Gruvbox Light`, `Light Owl`), and preserve `Graphite Dark` as default for existing users. Document origins/licenses in `docs/themes.md` and add automated WCAG 2.2 contrast tests.
5. **Stage 6.6 (Appearance Settings & Persistence):** Add safe SQLite migration v3 adding appearance columns to `workspace_state` with `Graphite Dark` defaults for backward compatibility. Wire `AppearanceMode` (System/Light/Dark via native Wayland `observe_window_appearance`), light/dark theme pickers with live color-swatch mini-previews, `InterfaceDensity` (Compact/Comfortable/Spacious), independent `editor_font_size` (11–22 px), and `Reset Appearance Settings`.
6. **Stage 6.7 (Visual Regression, Perf & Verification):** Capture real before/after screenshots across themes, densities, dialogs, and scenarios in isolated virtual KWin; run full regression test suite and performance comparison; run all required `cargo` checks at 75% CPU (`-j 6`).
