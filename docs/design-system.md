# CurlForge Design System (Stage 6)

This document records the design tokens, density modes, dialog categories, theme architecture, keyboard navigation model, and interaction invariants for CurlForge's native GPUI interface. Keep all future UI changes consistent with `src/ui/theme.rs`, `src/ui/themes.rs`, `src/ui/components.rs`, and `src/ui/commands.rs`.

## Visual Direction

- **13 built-in themes:** 7 dark (default: **Graphite Dark**) and 6 light — see [docs/themes.md](themes.md) for palettes, sources, and licenses.
- **No decorative clutter:** No gradients, neon glows, glassmorphism, or nested card borders.
- **Accessibility floor (WCAG 2.2):** Text contrast `>= 4.5:1` for normal text, `>= 3.0:1` for non-text borders/focus rings/line numbers (automated in `src/ui/themes.rs::tests`). Interactive hit targets stay `>= 28×28 px` even in `Compact` mode (above SC 2.5.8 `24×24 px`). State is never communicated by color alone (badges and diffs pair color with icons or symbols such as `+`, `-`, `~`, `↑`, `↓`, `⇄`).

## Token Structure (`src/ui/theme.rs`)

1. **Color Tokens (`SurfaceColors`):** surfaces (`app_bg`, `sidebar_bg`, `editor_bg`, `panel_header_bg`, `elevated_bg`, `input_bg`, `backdrop`), borders (`border`, `separator`, `border_strong`), interactive (`active_row`, `hover_row`, `pressed_row`, `focus_ring`), text (`text_primary`, `text_secondary`, `text_muted`, `text_disabled`), accent (`accent`, `accent_fg`, `accent_text`, `accent_hover`, `accent_active`, `accent_soft`), semantic (`danger*`, `warning*`, `success*`), editor (`editor_active_line`, `editor_line_number`, `editor_active_line_number`, `editor_selection`, `editor_caret`, `editor_invisible`), and diff (`diff_added_bg`, `diff_removed_bg`).
2. **Layout & Component Tokens (`DensityMetrics` + `Metrics`):** 4 px base spacing grid (`4 / 8 / 12 / 16 / 24 / 32 px`), radii (`4 / 6 / 8 / 10 px`), icon sizes (`16 / 18 / 20 px`).
3. **Typography Tokens:** density-aware UI font sizes + **independent** `editor_font_size` (`11–22 px`, default `14 px`) applied via `Theme::mono_font_size` (`1.5×` proportional line height).
4. **Syntax Tokens (`SyntaxPalette`):** cURL, JSON, XML, HTTP headers, and template variable colors read dynamically via `active_syntax_palette()`.

## Interface Density (`InterfaceDensity`)

| Token | Compact | Comfortable (Default) | Spacious |
|---|---:|---:|---:|
| Button height (`btn_h`) | `28 px` | `32 px` | `38 px` |
| Primary button (`primary_btn_h`) | `30 px` | `36 px` | `40 px` |
| Icon button (`icon_btn`) | `28 × 28 px` | `32 × 32 px` | `36 × 36 px` |
| Input height (`input_h`) | `30 px` | `36 px` | `42 px` |
| Tab height (`tab_h`) | `26 px` | `30 px` | `34 px` |
| Tree row (`tree_row_h`) | `26 px` | `32 px` | `38 px` |
| History row (`history_row_h`) | `36 px` | `40 px` | `46 px` |
| Diff row (`diff_row_h` / JSON) | `23 / 28 px` | `26 / 32 px` | `30 / 36 px` |
| Top bar / Editor header | `40 px` | `46 px` | `52 px` |
| Panel header | `36 px` | `44 px` | `48 px` |
| Status bar | `26 px` | `28 px` | `32 px` |
| UI body / secondary / caption | `13 / 12 / 11.5 px` | `14 / 13 / 12 px` | `15 / 14 / 12.5 px` |

## Dialog Categories (`DialogSize` in `src/ui/components.rs`)

- **Small Dialog (`<= 440 px`):** rename, delete confirmation, unsaved close, restore choices. Content-sized.
- **Medium Dialog (`<= 720 px`):** Create/Define variable, Install adapter, Adapters manager.
- **Large Workspace Dialog (`86–90%` viewport):** Import Request (two-pane Source Data | Generated cURL, stacking below `960 px`), Settings (`Ctrl+,`, fixed header + scrollable tab body).

## Shared Components (`src/ui/components.rs`)

Built directly on `gpui-component` primitives (not a separate UI framework):

- `icon_button`, `icon_button_d`, `toolbar_button`, `toolbar_button_d`, `primary_action_button`, `danger_action_button`
- `segmented_tab`, `segmented_tab_d`, `section_header`, `status_badge`, `warning_banner`, `checkbox_row`
- `empty_state`, `loading_state`, `error_state`
- `modal_shell` (with native `focus_trap`), `toast_banner` (error toasts never auto-dismiss)

## Keyboard, Focus & Escape Contract

1. **Escape closes only the topmost layer:**
   1. Open `PopupMenu` / `DropdownMenu` (handled by `gpui-component`).
   2. Active Request Tree Drag & Drop (also captured in root `capture_key_down` so focus inside an input cannot swallow it).
   3. Quick Search (`Ctrl+P`) or Command Palette (`Ctrl+Shift+P`).
   4. Active modal / Settings (`Ctrl+,`).
   5. Active editor search bar (`Ctrl+F`).
   6. History detail / comparison view (returns to list preserving filters).
2. **Escape never** closes the main window, confirms a destructive action, or cancels an in-flight HTTP request.
3. **Destructive safety:** `ConfirmDeleteRequest`, `ConfirmDeleteCollection`, `ConfirmClearHistory`, and `ConfirmRemoveAdapter` never confirm on `Enter`. Only explicit button click confirms deletion.
4. **Blocking context:** `Ctrl+Enter` (`SendRequestAction`) is ignored when a modal or navigation overlay is open.
5. **Focus return:** Opening a modal/overlay captures `window.focused(cx)` and restores it on close. Every modal uses `FocusTrapElement::focus_trap`.
6. **Single command registry:** `src/ui/commands.rs` defines `COMMANDS` (powering `Ctrl+Shift+P`), `SHORTCUTS` (powering Settings → Keyboard shortcuts), and `command_availability`.

## Request Tree Drag & Drop (Stage 6.1)

- Built on native GPUI `on_drag`, `on_drag_move`, `can_drop`, `drag_over`, and `on_drop` (no custom global mouse loop).
- `TreeDragPreview`, valid drop highlights (`accent` / `accent_soft`), blocked cyclic targets (`danger_border` / `danger_bg` + `Ban` icon + `"Blocked"` badge), and the active-drag Root drop zone (`"Drop here to move to Root"`) all use semantic `SurfaceColors` and `DensityMetrics` tokens across all 13 themes and 3 densities.
- Hovering a collapsed valid collection for `600 ms` expands it automatically; dragging within `36 px` of the top/bottom viewport edge auto-scrolls smoothly. Both timers run strictly while dragging and stop immediately on drop, cancel, or `Escape`.
- Drops reuse existing `move_request` / `move_collection` logic and SQLite foreign-key / cycle validation, keeping the context-menu `Move to…` action unchanged.

## Known GPUI Kit 1.2.0 Constraints

- `gpui-fast 0.1.25` uses a fixed `DRAG_THRESHOLD = 2.0 px` for `on_drag`; slightly jittery clicks beyond `2 px` can initiate a drag (same-parent drops are treated as clean no-ops).
- In `gpui-fast 0.1.25`, returning `false` from `can_drop` on `MouseUp` still consumes `cx.active_drag` without stopping propagation. Tree drop targets therefore return `true` from `can_drop` and enforce validation inside `drag_over` and `handle_tree_drop` so invalid cyclic drops never fall through to the Root drop zone.
- `HighlightThemeStyle.status` fields are private, so CurlForge updates `editor_*` fields on `HighlightTheme` and semantic colors on `Theme::colors` directly.
- `gpui-kit-assets::Assets` omits several Lucide icons (`Download`, `Puzzle`, `Monitor`, etc.); any new icon used in `src/ui/` must be added to `ExtraIcons` in `src/main.rs` and covered by `asset_tests`.
