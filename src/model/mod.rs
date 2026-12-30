//! Прикладная модель данных CurlForge, не зависящая от GPUI.

pub mod curl_parser;
pub mod curl_tokens;
pub mod executor;
pub mod formatters;
pub mod prepared_request;
pub mod request;
pub mod response;
pub mod template;
pub mod variable;

#[cfg(test)]
mod integration_tests;

pub use curl_tokens::{TokenKind, tokenize_curl};
pub use executor::{CancellationHandle, execute_prepared_request};
pub use formatters::{
    BodyFormat, ResponseTokenKind, ResponseTree, TreeValueKind, parse_json, parse_xml,
    pretty_print_json, pretty_print_xml, tokenize_json_slice, tokenize_xml_slice,
};
pub use prepared_request::{prepare_request, redact_text};
pub use request::{CreateVariableOutcome, HistoryDirection, RequestId, WorkspaceStore};
pub use response::{
    ExecutionError, ExecutionErrorKind, HttpResponse, format_byte_size, format_duration_display,
};
pub use variable::{VariableType, validate_variable_name};
