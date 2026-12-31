//! Прикладная модель данных CurlForge, не зависящая от GPUI.

pub mod adapter_manager;
pub mod adapter_protocol;
pub mod adapter_runner;
pub mod curl_parser;
pub mod curl_tokens;
pub mod diff;
pub mod executor;
pub mod formatters;
pub mod history;
pub mod history_storage;
pub mod ids;
pub mod prepared_request;
pub mod request;
pub mod response;
pub mod secrets;
pub mod storage;
pub mod storage_worker;
pub mod template;
pub mod variable;

#[cfg(test)]
mod adapter_integration_tests;
#[cfg(test)]
mod integration_tests;

pub use curl_tokens::{TokenKind, tokenize_curl};
pub use executor::{CancellationHandle, execute_prepared_request};
pub use formatters::{
    BodyFormat, ResponseTokenKind, ResponseTree, TreeValueKind, parse_json_doc, parse_xml,
    pretty_print_json_with_info, pretty_print_xml, tokenize_json_slice, tokenize_xml_slice,
};
pub use ids::{CollectionId, ProfileId, RequestId, VariableId};
pub use prepared_request::{prepare_request, redact_text};
pub use request::{
    AppearanceMode, AppearanceSettings, CollectionMeta, CreateVariableOutcome,
    DEFAULT_DARK_THEME_ID, DEFAULT_LIGHT_THEME_ID, HistoryDirection, InterfaceDensity,
    MAX_EDITOR_FONT_SIZE, MIN_EDITOR_FONT_SIZE, RequestMeta, RequestTemplate, ResponseLayoutMode,
    TreeRow, WorkspaceStore, clamp_editor_font_size, unique_copy_name,
};
pub use response::{
    ExecutionError, ExecutionErrorKind, HttpResponse, format_byte_size, format_duration_display,
};
#[cfg(test)]
pub use secrets::MockSecretBackend;
pub use secrets::{OsSecretBackend, SecretStoreStatus};
pub use storage::{
    RequestSavePayload, SecretSyncOutcome, SqliteStorage, StorageError,
    apply_secret_sync_to_request, default_db_path,
};
pub use storage_worker::StorageWorker;
pub use variable::{VariableType, validate_variable_name};
