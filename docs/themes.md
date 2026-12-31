# CurlForge Color Themes (Stage 6)

CurlForge ships **13 built-in color themes** (7 dark, 6 light). Every theme drives the entire native GPUI interface: window surfaces, sidebars, toolbars, inputs, modals, buttons, semantic banners, code editor backgrounds, gutters, line numbers, active line, selection, caret, syntax highlighting, variables, JSON/XML trees, headers, and diff views.

> **Backward compatibility:** Existing installations default to **Graphite Dark** (`dark` mode, `Comfortable` density, `14 px` editor font) so upgrading never changes the appearance without user consent.

## Built-in Themes & Attribution

### Dark Themes (7)

| ID | Name | Character | Author / Project | License | Primary Source |
|---|---|---|---|---|---|
| `graphite-dark` | Graphite Dark | Neutral (Default) | CurlForge | MIT | Built-in default |
| `one-dark` | One Dark | Balanced | Atom / GitHub Inc. | MIT | https://github.com/atom/one-dark-syntax |
| `catppuccin-mocha` | Catppuccin Mocha | Pastel | Catppuccin | MIT | https://github.com/catppuccin/palette |
| `tokyo-night` | Tokyo Night | Cool Indigo | enkia / tokyo-night | MIT | https://github.com/tokyo-night/tokyo-night-vscode-theme |
| `nord` | Nord | Arctic | Arctic Ice Studio / Sven Greb | MIT | https://github.com/nordtheme/nord |
| `gruvbox-dark` | Gruvbox Dark | Warm Retro | Pavel Pertsev (morhetz) | MIT/X11 | https://github.com/morhetz/gruvbox |
| `github-dark` | GitHub Dark | High Contrast | GitHub (Primer) | MIT | https://github.com/primer/github-vscode-theme |

### Light Themes (6)

| ID | Name | Character | Author / Project | License | Primary Source |
|---|---|---|---|---|---|
| `github-light` | GitHub Light | Crisp Neutral (Default Light) | GitHub (Primer) | MIT | https://github.com/primer/github-vscode-theme |
| `catppuccin-latte` | Catppuccin Latte | Soft Pastel | Catppuccin | MIT | https://github.com/catppuccin/palette |
| `solarized-light` | Solarized Light | Cream Warm | Ethan Schoonover | MIT | https://github.com/altercation/solarized |
| `rose-pine-dawn` | Rosé Pine Dawn | Warm Muted | Rosé Pine | MIT | https://github.com/rose-pine/rose-pine-theme |
| `gruvbox-light` | Gruvbox Light | Warm Paper | Pavel Pertsev (morhetz) | MIT/X11 | https://github.com/morhetz/gruvbox |
| `light-owl` | Light Owl | Daytime Vivid | Sarah Drasner | MIT | https://github.com/sdras/night-owl-vscode-theme |

## Adaptation & Contrast Notes

- All themes preserve the recognizable character and core surface/accent palette of their original upstream projects.
- Where upstream muted text, comments, control borders, or syntax accents fell below **WCAG 2.2 AA** thresholds (`>= 4.5:1` for text, `>= 3.0:1` for non-text UI borders, focus rings, and editor line numbers), those specific tokens were subtly adjusted in luminance while keeping the original hue.
- In particular, light themes (`Solarized Light`, `Catppuccin Latte`, `Rosé Pine Dawn`, `Gruvbox Light`, `Light Owl`) darken secondary/comment/syntax tones slightly for reliable desktop legibility, and `Nord` / `One Dark` / `Tokyo Night` brighten muted/comment/border tones slightly on dark canvases.
- Popularity among developers is treated only as a selection signal — CurlForge does not claim that any color theme is scientifically proven to reduce eye strain.
- Automated contrast tests in `src/ui/themes.rs` (`all_themes_meet_wcag_22_contrast_targets`) verify **25 key color pairs across all 13 themes** (325 checks total).

## Adding a New Theme

1. Add a constructor function returning `ThemeSpec` in `src/ui/themes.rs`.
2. Populate all semantic `SurfaceColors` and `SyntaxPalette` tokens (do not leave placeholders).
3. Register the theme in `all_themes()` and `THEMES` (with a unique kebab-case `id`, `name`, `is_dark`, `character`, `author`, `license`, and `source_url`).
4. Update the array length of `all_themes()` / `cached_themes()` and document the source/license in this file.
5. Run `cargo test --locked themes::tests` to verify uniqueness, metadata completeness, fallback behavior, and WCAG 2.2 contrast ratios.

## Appearance Switching & System Mode

- **Live switching:** Themes, density, and editor font size apply immediately via `apply_theme` without recreating windows, editors, or losing unsaved edits, selection, scroll position, active profile, response, history state, or in-flight HTTP requests.
- **System mode:** Uses `window.appearance()` and `cx.observe_window_appearance(window, ...)`, backed natively on Linux Wayland by XDG Desktop Portal (`org.freedesktop.appearance` `color-scheme`) in `gpui-fast-linux`. No shell commands or background polling are used.
- **Syntax highlighters:** `CurlHighlighter` and `ResponseHighlighter` read `active_syntax_palette()` dynamically on render via a thread-local `Cell<SyntaxPalette>`, so already-open editors recolor immediately.
- **Fallback:** Unknown theme IDs or polarity mismatches (e.g. a dark theme ID saved in the light slot) fall back safely to `graphite-dark` (dark) or `github-light` (light).

## Approved Color Exceptions

- `src/ui/components.rs` (`status_badge`) derives translucent fill (`alpha = 0.14`) and border (`alpha = 0.34`) dynamically from the semantic foreground color passed by the active theme.
- `src/ui/themes.rs` uses hex literals exclusively inside theme definitions, which is the single source of truth for colors.
- No hardcoded `rgb(...)` literals remain in any UI component or view outside `src/ui/theme.rs` and `src/ui/themes.rs`.
