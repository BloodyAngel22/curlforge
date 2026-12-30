//! Компоненты интерфейса CurlForge на базе GPUI и GPUI Kit.

pub mod app;
mod app_history;
pub mod highlighter;
pub mod history_view;
pub mod response_highlighter;
pub mod response_view;
pub mod sidebar;
pub mod theme;
pub mod variables_panel;

pub use app::{
    ApplyFind, CopyCurrent, CreateVariableAction, CurlForgeApp, FormatCurlAction, NewRequestAction,
    SaveNowAction, SendRequestAction, ToggleLeftPanel, ToggleRightPanel,
};
