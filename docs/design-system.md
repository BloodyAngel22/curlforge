# CurlForge Design System (Stage 4.2)

This document records the visual tokens, component rules, keyboard navigation model, and interaction invariants for CurlForge's native GPUI interface. Keep all future UI changes consistent with `src/ui/theme.rs`, `src/ui/components.rs`, and `src/ui/commands.rs`.

## Visual Direction

- **Theme:** Neutral Graphite Dark (Wayland-first, tuned for KDE Plasma).
- **No decorative clutter:** No gradients, neon glows, glassmorphism, or nested card borders.
- **Accessibility floor:** Text contrast targets WCAG AA (`>= 4.5:1` for normal text); UI state is never communicated by color alone (badges and diffs pair color with icons or symbols such as `+`, `-`, `~`, `↑`, `↓`, `⇄`).

## Color Tokens (`SurfaceColors` in `src/ui/theme.rs`)

| Token | Hex | Purpose |
|---|---|---|
| `editor_bg` | `#111318` | Code editors (`Template`, `Resolved`, response bodies) |
| `sidebar_bg` | `#15181E` | Requests panel, Variables panel, status bar |
| `app_bg` | `#17191E` | Main workspace surface |
| `panel_header_bg` | `#1B1E26` | Panel toolbars and header strips |
| `elevated_bg` | `#22262E` | Modals, overlays, popovers, dropdowns |
| `border` | `#343840` | Interactive control borders and modal frames |
| `separator` | `#272B34` | Hairline dividers between structural areas |
| `text_primary` | `#E5E7EB` | Main readable text (> 13:1 on `#17191E`) |
| `text_secondary` | `#A6ADB9` | Secondary labels and metadata (> 7.5:1) |
| `text_muted` | `#8891A0` | Muted captions and hints (> 5.2:1, WCAG AA) |
| `accent` / `accent_text` | `#3478D4` / `#6FA8F5` | Primary action fill / high-contrast inline accent |
| `focus_ring` | `#5B9BF0` | Focused control outline (`theme.colors.ring`) |
| `success` | `#79D6A0` | HTTP 2xx / completed success states |
| `warning` | `#F5C451` | Warnings, historical snapshots, empty fields, keyring alerts |
| `danger` | `#F27B7B` | Destructive actions, HTTP/network errors, save failures |

## Sizing & Spacing (`Metrics` in `src/ui/theme.rs`)

- **Typography:** Body/Editor `14 px`, Secondary `13 px`, Caption `12 px`.
- **Interactive targets:**
  - Icon-only buttons (`icon_button`): `32 × 32 px`.
  - Toolbar controls (`toolbar_button`, `segmented_tab`): `32 px` height (`30 px` inner tab).
  - Primary/destructive buttons (`primary_action_button`, `danger_action_button`): `36 px` height.
  - Text inputs: `36 px` height.
  - Tree rows: `32 px`; Response/History tree rows: `30 px`; History list rows: `40 px`.
  - Diff rows: Text `26 px`, JSON `32 px`.
  - Top bar / Editor header: `48 px`; Panel headers: `44 px`; Filter bar: `40 px`; Status bar: `28 px`.
- **Spacing grid:** `4`, `8`, `12`, `16`, `24`, `32 px`.

## Shared Components (`src/ui/components.rs`)

Built directly on `gpui-component` primitives (not a separate UI framework):

- `icon_button`, `toolbar_button`, `primary_action_button`, `danger_action_button`
- `segmented_tab`, `section_header`, `status_badge`, `checkbox_row`
- `empty_state`, `loading_state`, `error_state`
- `modal_shell` (with native `focus_trap`), `toast_banner` (error toasts never auto-dismiss)

## Keyboard, Focus & Escape Contract

1. **Escape closes only the topmost layer:**
   1. Open `PopupMenu` / `DropdownMenu` (handled by `gpui-component`).
   2. Quick Search (`Ctrl+P`) or Command Palette (`Ctrl+Shift+P`).
   3. Active modal / Settings (`Ctrl+,`).
   4. Active editor search bar (`Ctrl+F`).
   5. History detail / comparison view (returns to list preserving filters).
2. **Escape never** closes the main window, confirms a destructive action, or cancels an in-flight HTTP request.
3. **Destructive safety:** `ConfirmDeleteRequest`, `ConfirmDeleteCollection`, and `ConfirmClearHistory` never confirm on `Enter`. Only explicit button click confirms deletion.
4. **Blocking context:** `Ctrl+Enter` (`SendRequestAction`) is ignored when a modal or navigation overlay is open.
5. **Focus return:** Opening a modal/overlay captures `window.focused(cx)` and restores it on close. Every modal uses `FocusTrapElement::focus_trap`.
6. **Single command registry:** `src/ui/commands.rs` defines `COMMANDS` (powering `Ctrl+Shift+P`), `SHORTCUTS` (powering Settings → Keyboard shortcuts), and `command_availability`.
