//! Точка входа нативного десктопного приложения CurlForge.

mod model;
mod ui;

use std::borrow::Cow;

use gpui_kit::{
    AppContext as _, AssetSource, KeyBinding, Result, SharedString, TaskExt as _, WindowBounds,
    WindowOptions, application,
    assets::{Assets, icon_assets},
    bounds, init, open_window, px, size,
};

use ui::{
    ApplyFind, CopyCurrent, CreateVariableAction, CurlForgeApp, FormatCurlAction, NewRequestAction,
    SendRequestAction, ToggleLeftPanel, ToggleRightPanel,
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
        Ban
    ]
);

/// Объединяет стандартный набор иконок GPUI Kit с несколькими дополнительными иконками CurlForge.
struct CurlForgeAssets;

impl AssetSource for CurlForgeAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = ExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut items = Assets.list(path)?;
        items.extend(ExtraIcons.list(path)?);
        Ok(items)
    }
}

fn main() {
    application().with_assets(CurlForgeAssets).run(|cx| {
        init(cx);

        cx.bind_keys([
            KeyBinding::new("ctrl-shift-e", CreateVariableAction, None),
            KeyBinding::new("ctrl-shift-c", CopyCurrent, None),
            KeyBinding::new("ctrl-n", NewRequestAction, None),
            KeyBinding::new("ctrl-b", ToggleLeftPanel, None),
            KeyBinding::new("ctrl-shift-b", ToggleRightPanel, None),
            KeyBinding::new("ctrl-f", ApplyFind, None),
            KeyBinding::new("ctrl-enter", SendRequestAction, None),
            KeyBinding::new("ctrl-shift-f", FormatCurlAction, None),
        ]);

        let window_bounds = WindowBounds::Windowed(bounds(
            gpui_kit::point(px(120.0), px(80.0)),
            size(px(1280.0), px(760.0)),
        ));
        let options = WindowOptions {
            window_bounds: Some(window_bounds),
            window_min_size: Some(size(px(860.0), px(520.0))),
            ..Default::default()
        };

        open_window(options, cx, |window, cx| {
            window.set_window_title("CurlForge");
            cx.new(|cx| CurlForgeApp::new(window, cx))
        })
        .detach_and_log_err(cx);
    });
}
