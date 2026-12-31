//! Компоненты интерфейса CurlForge на базе GPUI и GPUI Kit.

pub mod adapters_view;
pub mod app;
mod app_history;
mod app_nav;
pub mod commands;
pub mod components;
pub mod highlighter;
pub mod history_view;
pub mod import_modal;
pub mod overlays;
pub mod response_highlighter;
pub mod response_view;
pub mod settings_view;
pub mod sidebar;
pub mod theme;
pub mod themes;
pub mod variables_panel;

pub use app::CurlForgeApp;
pub use commands::{
    ApplyFind, CopyCurrent, CreateVariableAction, CyclePaneFocusAction, FormatCurlAction,
    NewRequestAction, OpenCommandPalette, OpenContextMenuAction, OpenQuickSearch,
    OpenSettingsAction, RenameSelectedAction, SaveNowAction, SendRequestAction, ToggleLeftPanel,
    ToggleRightPanel,
};
