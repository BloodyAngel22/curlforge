//! Точка входа нативного десктопного приложения CurlForge.

mod model;
mod ui;

use std::borrow::Cow;
use std::sync::Arc;

use gpui_kit::{
    AppContext as _, AssetSource, KeyBinding, Result, SharedString, TaskExt as _, WindowBounds,
    WindowOptions, application,
    assets::{Assets, icon_assets},
    bounds, init, open_window, px, size,
};

use model::{OsSecretBackend, SqliteStorage, default_db_path};
use ui::{
    ApplyFind, CopyCurrent, CreateVariableAction, CurlForgeApp, CyclePaneFocusAction,
    FormatCurlAction, NewRequestAction, OpenCommandPalette, OpenContextMenuAction, OpenQuickSearch,
    OpenSettingsAction, RenameSelectedAction, SaveNowAction, SendRequestAction, ToggleLeftPanel,
    ToggleRightPanel,
};

// Добавляем только те Lucide-иконки, которых нет в базовом наборе `Assets`,
// чтобы не раздувать размер бинарного файла.
icon_assets!(
    ExtraIcons,
    [
        Braces,
        Pencil,
        Lock,
        Hash,
        Type,
        Send,
        Trash,
        WandSparkles,
        Square,
        ChevronRight,
        ChevronDown,
        LoaderCircle,
        Ban,
        Folder,
        FolderOpen,
        FolderPlus,
        FolderInput,
        Ellipsis,
        CopyPlus,
        Layers,
        Save,
        ShieldAlert,
        RotateCw,
        RotateCcw,
        Columns2,
        Rows2,
        Command,
        Keyboard,
        Info,
        CalendarClock,
        GitCompareArrows,
        Settings2,
        Pin,
        ArrowLeft,
        Check,
        Download,
        Puzzle,
        Monitor
    ]
);

/// Идентификатор приложения в freedesktop.org / Wayland / AppStream / hicolor icon theme.
pub const APP_ID: &str = "io.github.bloodyangel22.curlforge";

const BRAND_ICON_SVG: &[u8] = include_bytes!("../assets/branding/curlforge.svg");
const BRAND_ICON_PNG_128: &[u8] = include_bytes!("../assets/branding/icons/128x128.png");

/// Объединяет стандартный набор иконок GPUI Kit, дополнительные Lucide-иконки и логотип CurlForge.
struct CurlForgeAssets;

impl AssetSource for CurlForgeAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match path {
            "branding/curlforge.svg" => return Ok(Some(Cow::Borrowed(BRAND_ICON_SVG))),
            "branding/curlforge-128.png" => return Ok(Some(Cow::Borrowed(BRAND_ICON_PNG_128))),
            _ => {}
        }
        if let Some(bytes) = ExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut items = Assets.list(path)?;
        items.extend(ExtraIcons.list(path)?);
        if path == "branding" || path.is_empty() {
            items.push("branding/curlforge.svg".into());
            items.push("branding/curlforge-128.png".into());
        }
        Ok(items)
    }
}

fn main() {
    application().with_assets(CurlForgeAssets).run(|cx| {
        cx.set_app_identity(APP_ID, "CurlForge");
        init(cx);

        cx.bind_keys([
            KeyBinding::new("ctrl-shift-e", CreateVariableAction, None),
            KeyBinding::new("ctrl-shift-c", CopyCurrent, None),
            KeyBinding::new("ctrl-n", NewRequestAction, None),
            KeyBinding::new("ctrl-s", SaveNowAction, None),
            KeyBinding::new("ctrl-b", ToggleLeftPanel, None),
            KeyBinding::new("ctrl-shift-b", ToggleRightPanel, None),
            KeyBinding::new("ctrl-f", ApplyFind, None),
            KeyBinding::new("ctrl-enter", SendRequestAction, None),
            KeyBinding::new("ctrl-shift-f", FormatCurlAction, None),
            KeyBinding::new("ctrl-p", OpenQuickSearch, None),
            KeyBinding::new("ctrl-shift-p", OpenCommandPalette, None),
            KeyBinding::new("ctrl-,", OpenSettingsAction, None),
            KeyBinding::new("f2", RenameSelectedAction, None),
            KeyBinding::new("f6", CyclePaneFocusAction, None),
            KeyBinding::new("shift-f10", OpenContextMenuAction, None),
        ]);

        let secrets = Arc::new(OsSecretBackend::new());
        let storage_init = default_db_path().and_then(|path| {
            let storage = SqliteStorage::open_at(&path, secrets)?;
            Ok((path, storage))
        });

        let window_bounds = WindowBounds::Windowed(bounds(
            gpui_kit::point(px(120.0), px(80.0)),
            size(px(1400.0), px(860.0)),
        ));
        let options = WindowOptions {
            window_bounds: Some(window_bounds),
            window_min_size: Some(size(px(1024.0), px(640.0))),
            app_id: Some(APP_ID.to_string()),
            ..Default::default()
        };

        open_window(options, cx, move |window, cx| {
            window.set_window_title("CurlForge");
            window.set_app_id(APP_ID);
            cx.new(|cx| CurlForgeApp::new_with_storage(storage_init, window, cx))
        })
        .detach_and_log_err(cx);
    });
}

#[cfg(test)]
mod asset_tests {
    use super::*;

    #[test]
    fn all_custom_and_appearance_icons_load_from_curlforge_assets() {
        let required = [
            "icons/download.svg",
            "icons/puzzle.svg",
            "icons/monitor.svg",
            "icons/sun.svg",
            "icons/moon.svg",
            "icons/palette.svg",
            "icons/calendar.svg",
            "icons/calendar-clock.svg",
            "icons/git-compare-arrows.svg",
            "icons/settings-2.svg",
            "icons/pin.svg",
            "icons/arrow-left.svg",
            "icons/check.svg",
            "icons/braces.svg",
            "icons/send.svg",
            "icons/trash.svg",
            "icons/wand-sparkles.svg",
            "icons/folder-plus.svg",
            "icons/lock.svg",
            "icons/shield-alert.svg",
            "icons/command.svg",
            "icons/keyboard.svg",
            "icons/info.svg",
            "icons/layers.svg",
            "icons/columns-2.svg",
            "icons/rows-2.svg",
            "branding/curlforge.svg",
            "branding/curlforge-128.png",
        ];
        for path in required {
            let loaded = CurlForgeAssets
                .load(path)
                .unwrap_or_else(|e| panic!("failed loading {path}: {e}"));
            assert!(
                loaded.is_some(),
                "icon asset '{path}' is missing from CurlForgeAssets (add to ExtraIcons in src/main.rs)"
            );
        }
    }
}
