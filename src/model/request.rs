//! Модель запроса и рабочего пространства CurlForge (хранение в памяти для этапа 1).

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::ops::Range;

use super::curl_parser::{ParseError, format_curl_command};
use super::prepared_request::{PrepareIssue, PreparedRequest, RequestSnapshot, prepare_request};
use super::template::{
    ResolveResult, find_invalid_placeholders, find_unclosed_quote, referenced_variable_names,
    rename_placeholder_edits, resolve_template,
};
use super::variable::{
    NameValidationError, VariableDefinition, VariableType, VariableValue, validate_variable_name,
};

/// Демонстрационный cURL-запрос, загружаемый при первом запуске приложения.
pub const DEFAULT_DEMO_CURL: &str = "\
curl -G 'https://api.example.com/stats' \\
  -H 'Authorization: Bearer abc123xyz' \\
  --data-urlencode 'feed=12345' \\
  --data-urlencode 'date_from=2026-12-25'";

/// Уникальный идентификатор запроса внутри текущей сессии.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RequestId(pub u64);

/// Один атомарный шаг замены диапазона текста шаблона.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RangeEdit {
    pub range: Range<usize>,
    pub replacement: String,
}

/// Результат попытки создать новую переменную из выделенного фрагмента.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreateVariableOutcome {
    Created {
        name: String,
        edit: RangeEdit,
    },
    AlreadyExists {
        name: String,
        existing_type: VariableType,
    },
}

/// Направление изменения при синхронизации шаблона с историей редактора.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryDirection {
    Edit,
    Undo,
    Redo,
}

/// Ошибка валидации, блокирующая копирование Resolved-команды.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedIssue {
    UndefinedVariable {
        name: String,
    },
    InvalidVariableValue {
        name: String,
        var_type: VariableType,
        reason: String,
    },
    InvalidPlaceholderSyntax {
        raw: String,
        reason: String,
    },
    UnclosedQuote {
        quote: char,
    },
    RequestError {
        message: String,
    },
}

impl ResolvedIssue {
    /// Возвращает короткое сообщение для отображения пользователю (без значений секретов).
    pub fn message(&self) -> String {
        match self {
            Self::UndefinedVariable { name } => {
                format!("Undefined variable '{{{{{name}}}}}' in template.")
            }
            Self::InvalidVariableValue {
                name,
                var_type,
                reason,
            } => format!("Variable '{name}' ({var_type}): {reason}"),
            Self::InvalidPlaceholderSyntax { raw, reason } => {
                format!("Invalid placeholder '{raw}': {reason}")
            }
            Self::UnclosedQuote { quote } => {
                format!("Unclosed quote ({quote}) in cURL template.")
            }
            Self::RequestError { message } => message.clone(),
        }
    }
}

/// Результат проверки готовности команды Resolved к копированию.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedValidation {
    pub issues: Vec<ResolvedIssue>,
    pub invalid_variables: HashSet<String>,
    pub secret_variables: Vec<String>,
}

impl ResolvedValidation {
    /// Возвращает `true`, если команду Resolved можно безопасно скопировать.
    pub fn can_copy(&self) -> bool {
        self.issues.is_empty()
    }

    /// Возвращает `true`, если в итоговой команде участвует хотя бы один активный секрет.
    pub fn contains_secrets(&self) -> bool {
        !self.secret_variables.is_empty()
    }
}

/// Запись об одном переименовании для согласованного Undo / Redo с редактором.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RenameStep {
    old_name: String,
    new_name: String,
    before_template: String,
    after_template: String,
}

/// Ошибка операции над моделью запроса или переменной.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelError {
    InvalidName(NameValidationError),
    InvalidSelection,
    VariableNotFound(String),
    VariableAlreadyExists {
        name: String,
        existing_type: VariableType,
    },
    VariableInUse(String),
    RequestNotFound(RequestId),
    EmptyRequestName,
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName(err) => write!(f, "{err}"),
            Self::InvalidSelection => f.write_str(
                "Selected range is empty or invalid. Select a value in the editor first.",
            ),
            Self::VariableNotFound(name) => write!(f, "Variable '{name}' does not exist."),
            Self::VariableAlreadyExists {
                name,
                existing_type,
            } => write!(
                f,
                "Variable '{name}' already exists with type {existing_type}."
            ),
            Self::VariableInUse(name) => {
                write!(f, "Variable '{name}' is still used in the template.")
            }
            Self::RequestNotFound(id) => write!(f, "Request {} was not found.", id.0),
            Self::EmptyRequestName => f.write_str("Request name cannot be empty."),
        }
    }
}

/// Шаблон cURL-запроса с определениями и текущими значениями переменных.
/// Изменение значений в `values` никогда не меняет строку `template`.
#[derive(Debug, Clone)]
pub struct RequestTemplate {
    pub id: RequestId,
    pub name: String,
    pub template: String,
    /// Определения хранятся в памяти даже если Undo временно убрал `{{name}}` из текста,
    /// чтобы Redo мог восстановить переменную с исходным типом и значением.
    definitions: Vec<VariableDefinition>,
    values: BTreeMap<String, VariableValue>,
    /// Независимые стеки переименований запроса для точной синхронизации с Undo / Redo редактора.
    undo_renames: Vec<RenameStep>,
    redo_renames: Vec<RenameStep>,
}

impl RequestTemplate {
    /// Создаёт новый запрос с заданным именем и исходным cURL-шаблоном.
    pub fn new(id: RequestId, name: impl Into<String>, template: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            template: template.into(),
            definitions: Vec::new(),
            values: BTreeMap::new(),
            undo_renames: Vec::new(),
            redo_renames: Vec::new(),
        }
    }

    /// Проверяет наличие переменной по имени и возвращает её определение.
    pub fn definition(&self, name: &str) -> Option<&VariableDefinition> {
        self.definitions.iter().find(|d| d.name == name)
    }

    /// Возвращает текущее значение переменной по имени.
    #[cfg(test)]
    pub fn value(&self, name: &str) -> Option<&VariableValue> {
        self.values.get(name)
    }

    /// Возвращает список переменных, которые сейчас реально используются в `template`,
    /// в порядке их первого появления.
    pub fn active_variables(&self) -> Vec<(&VariableDefinition, &VariableValue)> {
        referenced_variable_names(&self.template)
            .into_iter()
            .filter_map(|name| {
                let def = self.definitions.iter().find(|d| d.name == name)?;
                let val = self.values.get(&name)?;
                Some((def, val))
            })
            .collect()
    }

    /// Возвращает переменные, сохранённые в памяти, но временно отсутствующие в тексте
    /// (например, после Undo или ручного удаления плейсхолдера).
    pub fn unused_variables(&self) -> Vec<(&VariableDefinition, &VariableValue)> {
        let used: HashSet<String> = referenced_variable_names(&self.template)
            .into_iter()
            .collect();
        self.definitions
            .iter()
            .filter(|def| !used.contains(&def.name))
            .filter_map(|def| {
                let val = self.values.get(&def.name)?;
                Some((def, val))
            })
            .collect()
    }

    /// Возвращает имена плейсхолдеров из текста, для которых ещё нет определения переменной.
    pub fn undefined_placeholders(&self) -> Vec<String> {
        referenced_variable_names(&self.template)
            .into_iter()
            .filter(|name| self.definition(name).is_none())
            .collect()
    }

    /// Создаёт неизменяемый снимок шаблона, определений и текущих значений переменных
    /// для безопасного фонового выполнения HTTP-запроса.
    pub fn snapshot(&self) -> RequestSnapshot {
        RequestSnapshot {
            template: self.template.clone(),
            definitions: self.definitions.clone(),
            values: self.values.clone(),
        }
    }

    /// Подготавливает единую провалидированную модель запроса для выполнения и `Resolved`.
    pub fn prepare_request(&self) -> Result<PreparedRequest, Vec<PrepareIssue>> {
        prepare_request(&self.template, &self.definitions, &self.values)
    }

    /// Форматирует текущий шаблон cURL в многострочный вид без изменения семантики.
    pub fn formatted_template(&self) -> Result<String, ParseError> {
        format_curl_command(&self.template)
    }

    /// Проверяет все условия перед копированием команды `Resolved` и отправкой запроса.
    pub fn validate_resolved(&self) -> ResolvedValidation {
        let mut issues = Vec::new();
        let mut invalid_variables = HashSet::new();
        let mut secret_variables = Vec::new();

        for invalid in find_invalid_placeholders(&self.template) {
            issues.push(ResolvedIssue::InvalidPlaceholderSyntax {
                raw: invalid.raw,
                reason: invalid.reason,
            });
        }

        if let Some(quote) = find_unclosed_quote(&self.template) {
            issues.push(ResolvedIssue::UnclosedQuote { quote });
        }

        for name in referenced_variable_names(&self.template) {
            let Some(def) = self.definition(&name) else {
                invalid_variables.insert(name.clone());
                issues.push(ResolvedIssue::UndefinedVariable { name });
                continue;
            };
            if def.var_type == VariableType::Secret {
                secret_variables.push(def.name.clone());
            }
            let raw = self.values.get(&name).map_or("", VariableValue::as_str);
            if let Err(reason) = def.var_type.validate_value(raw) {
                invalid_variables.insert(name.clone());
                issues.push(ResolvedIssue::InvalidVariableValue {
                    name,
                    var_type: def.var_type,
                    reason: reason.to_string(),
                });
            }
        }

        // Дополнительная структурная и security-проверка через единый конвейер PreparedRequest.
        if issues.is_empty()
            && !self.template.trim().is_empty()
            && let Err(prep_issues) = self.prepare_request()
        {
            for pi in prep_issues {
                if let Some(var) = pi.variable {
                    invalid_variables.insert(var);
                }
                issues.push(ResolvedIssue::RequestError {
                    message: pi.message,
                });
            }
        }

        ResolvedValidation {
            issues,
            invalid_variables,
            secret_variables,
        }
    }

    /// Синхронизирует шаблон после обычного редактирования текста.
    pub fn sync_template(&mut self, new_template: String) {
        self.sync_template_with_history(new_template, HistoryDirection::Edit);
    }

    /// Синхронизирует шаблон с учётом направления истории (обычная правка, Undo или Redo).
    /// При точном совпадении снимков переименования переносит определение и актуальное
    /// значение переменной между старым и новым именем.
    pub fn sync_template_with_history(
        &mut self,
        new_template: String,
        direction: HistoryDirection,
    ) {
        let old_template = self.template.clone();
        if old_template == new_template {
            return;
        }

        match direction {
            HistoryDirection::Undo => {
                if let Some(step) = self.undo_renames.last()
                    && step.after_template == old_template
                    && step.before_template == new_template
                {
                    let step = self.undo_renames.pop().expect("checked last above");
                    self.move_variable_entry(&step.new_name, &step.old_name);
                    self.redo_renames.push(step);
                }
            }
            HistoryDirection::Redo => {
                if let Some(step) = self.redo_renames.last()
                    && step.before_template == old_template
                    && step.after_template == new_template
                {
                    let step = self.redo_renames.pop().expect("checked last above");
                    self.move_variable_entry(&step.old_name, &step.new_name);
                    self.undo_renames.push(step);
                }
            }
            HistoryDirection::Edit => {
                // Новая правка текста в редакторе сбрасывает ветку Redo.
                self.redo_renames.clear();
            }
        }

        self.template = new_template;
    }

    /// Переносит определение и текущее значение переменной, не перезаписывая существующее имя.
    fn move_variable_entry(&mut self, from: &str, to: &str) {
        if self.definition(to).is_some() {
            return;
        }
        let Some(def_index) = self.definitions.iter().position(|d| d.name == from) else {
            return;
        };
        self.definitions[def_index].name = to.to_string();
        if let Some(value) = self.values.remove(from) {
            self.values.insert(to.to_string(), value);
        }
    }

    /// Возвращает строковый срез для указанного байтового диапазона с проверкой границ UTF-8.
    pub fn slice_checked(&self, range: &Range<usize>) -> Result<&str, ModelError> {
        validate_byte_range(&self.template, range)?;
        Ok(&self.template[range.clone()])
    }

    /// Создаёт новую переменную из выделенного диапазона.
    /// Если переменная с таким именем уже существует, возвращает `AlreadyExists`,
    /// не перезаписывая существующий тип и значение.
    /// Заменяет только выделенный диапазон (без глобальной замены похожих значений).
    pub fn create_variable(
        &mut self,
        selection_range: Range<usize>,
        name: &str,
        var_type: VariableType,
    ) -> Result<CreateVariableOutcome, ModelError> {
        validate_variable_name(name).map_err(ModelError::InvalidName)?;
        let selected_value = self.slice_checked(&selection_range)?.to_string();

        if let Some(existing) = self.definition(name) {
            return Ok(CreateVariableOutcome::AlreadyExists {
                name: existing.name.clone(),
                existing_type: existing.var_type,
            });
        }

        let replacement = format!("{{{{{name}}}}}");
        let edit = RangeEdit {
            range: selection_range.clone(),
            replacement: replacement.clone(),
        };

        self.template.replace_range(selection_range, &replacement);
        self.definitions
            .push(VariableDefinition::new(name, var_type));
        self.values
            .insert(name.to_string(), VariableValue::new(selected_value));
        self.redo_renames.clear();

        Ok(CreateVariableOutcome::Created {
            name: name.to_string(),
            edit,
        })
    }

    /// Регистрирует переменную для уже существующего в шаблоне плейсхолдера `{{name}}`
    /// без изменения текста шаблона.
    pub fn define_variable(
        &mut self,
        name: &str,
        var_type: VariableType,
        initial_value: impl Into<String>,
    ) -> Result<(), ModelError> {
        validate_variable_name(name).map_err(ModelError::InvalidName)?;
        if let Some(existing) = self.definition(name) {
            return Err(ModelError::VariableAlreadyExists {
                name: existing.name.clone(),
                existing_type: existing.var_type,
            });
        }
        self.definitions
            .push(VariableDefinition::new(name, var_type));
        self.values
            .insert(name.to_string(), VariableValue::new(initial_value));
        Ok(())
    }

    /// Подставляет ссылку на уже существующую переменную только в выделенный диапазон.
    /// Существующее значение и тип переменной не изменяются.
    pub fn reuse_variable(
        &mut self,
        selection_range: Range<usize>,
        name: &str,
    ) -> Result<RangeEdit, ModelError> {
        validate_byte_range(&self.template, &selection_range)?;
        if self.definition(name).is_none() {
            return Err(ModelError::VariableNotFound(name.to_string()));
        }

        let replacement = format!("{{{{{name}}}}}");
        let edit = RangeEdit {
            range: selection_range.clone(),
            replacement: replacement.clone(),
        };
        self.template.replace_range(selection_range, &replacement);
        self.redo_renames.clear();
        Ok(edit)
    }

    /// Переименовывает переменную, сохраняет переход для Undo / Redo и возвращает список
    /// замен `{{old_name}}` -> `{{new_name}}` для применения в редакторе одним шагом Undo.
    pub fn rename_variable(
        &mut self,
        old_name: &str,
        new_name: &str,
    ) -> Result<Vec<(Range<usize>, String)>, ModelError> {
        validate_variable_name(new_name).map_err(ModelError::InvalidName)?;
        if old_name == new_name {
            return Ok(Vec::new());
        }
        if let Some(existing) = self.definition(new_name) {
            return Err(ModelError::VariableAlreadyExists {
                name: existing.name.clone(),
                existing_type: existing.var_type,
            });
        }

        if self.definition(old_name).is_none() {
            return Err(ModelError::VariableNotFound(old_name.to_string()));
        }

        let before_template = self.template.clone();
        let edits = rename_placeholder_edits(&self.template, old_name, new_name);
        let new_placeholder = format!("{{{{{new_name}}}}}");
        // Применяем замены с конца к началу, чтобы не сбивать более ранние смещения байт.
        for (range, _) in edits.iter().rev() {
            self.template.replace_range(range.clone(), &new_placeholder);
        }

        self.move_variable_entry(old_name, new_name);
        if !edits.is_empty() {
            self.undo_renames.push(RenameStep {
                old_name: old_name.to_string(),
                new_name: new_name.to_string(),
                before_template,
                after_template: self.template.clone(),
            });
            self.redo_renames.clear();
        }
        Ok(edits)
    }

    /// Изменяет текущее значение переменной, не затрагивая исходный текст шаблона.
    pub fn set_variable_value(
        &mut self,
        name: &str,
        new_value: impl Into<String>,
    ) -> Result<(), ModelError> {
        let Some(value) = self.values.get_mut(name) else {
            return Err(ModelError::VariableNotFound(name.to_string()));
        };
        value.set(new_value);
        Ok(())
    }

    /// Удаляет неиспользуемую переменную из памяти.
    /// Активные переменные не удаляются, чтобы не ломать существующие ссылки в шаблоне.
    pub fn remove_unused_variable(&mut self, name: &str) -> Result<(), ModelError> {
        if referenced_variable_names(&self.template)
            .iter()
            .any(|used| used == name)
        {
            return Err(ModelError::VariableInUse(name.to_string()));
        }
        let Some(idx) = self.definitions.iter().position(|d| d.name == name) else {
            return Err(ModelError::VariableNotFound(name.to_string()));
        };
        self.definitions.remove(idx);
        self.values.remove(name);
        Ok(())
    }

    /// Возвращает сформированную команду Resolved из единой модели `PreparedRequest`.
    /// Если шаблон пока неполный или содержит ошибки, возвращает черновой предпросмотр Stage 1,
    /// но копирование остаётся заблокированным проверкой `validate_resolved()`.
    pub fn resolved_curl(&self) -> ResolveResult {
        if let Ok(prepared) = self.prepare_request() {
            return ResolveResult {
                text: prepared.to_resolved_curl(),
                unresolved: Vec::new(),
            };
        }
        resolve_template(&self.template, &self.values)
    }
}

/// Проверяет, что диапазон не пустой, не выходит за пределы строки и лежит на границах UTF-8.
fn validate_byte_range(text: &str, range: &Range<usize>) -> Result<(), ModelError> {
    if range.start >= range.end
        || range.end > text.len()
        || !text.is_char_boundary(range.start)
        || !text.is_char_boundary(range.end)
    {
        return Err(ModelError::InvalidSelection);
    }
    Ok(())
}

/// Хранилище списка запросов и активного выбора в памяти приложения.
#[derive(Debug, Clone)]
pub struct WorkspaceStore {
    next_id: u64,
    requests: Vec<RequestTemplate>,
    active_request_id: RequestId,
}

impl Default for WorkspaceStore {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkspaceStore {
    /// Создаёт рабочее пространство с одним демонстрационным запросом `Statistics`.
    pub fn new() -> Self {
        let demo_id = RequestId(1);
        let demo = RequestTemplate::new(demo_id, "Statistics", DEFAULT_DEMO_CURL);
        Self {
            next_id: 2,
            requests: vec![demo],
            active_request_id: demo_id,
        }
    }

    /// Возвращает все запросы в порядке создания.
    pub fn requests(&self) -> &[RequestTemplate] {
        &self.requests
    }

    /// Возвращает идентификатор активного запроса.
    pub fn active_request_id(&self) -> RequestId {
        self.active_request_id
    }

    /// Возвращает ссылку на активный запрос.
    pub fn active_request(&self) -> &RequestTemplate {
        self.requests
            .iter()
            .find(|r| r.id == self.active_request_id)
            .expect("workspace always has an active request")
    }

    /// Возвращает изменяемую ссылку на активный запрос.
    pub fn active_request_mut(&mut self) -> &mut RequestTemplate {
        let active_id = self.active_request_id;
        self.requests
            .iter_mut()
            .find(|r| r.id == active_id)
            .expect("workspace always has an active request")
    }

    /// Создаёт новый пустой запрос и сразу делает его активным.
    pub fn create_request(&mut self) -> RequestId {
        let id = RequestId(self.next_id);
        self.next_id += 1;
        let name = format!("Request {}", id.0);
        self.requests.push(RequestTemplate::new(id, name, ""));
        self.active_request_id = id;
        id
    }

    /// Переключает активный запрос по идентификатору.
    pub fn select_request(&mut self, id: RequestId) -> Result<(), ModelError> {
        if !self.requests.iter().any(|r| r.id == id) {
            return Err(ModelError::RequestNotFound(id));
        }
        self.active_request_id = id;
        Ok(())
    }

    /// Переименовывает указанный запрос.
    pub fn rename_request(&mut self, id: RequestId, new_name: &str) -> Result<(), ModelError> {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return Err(ModelError::EmptyRequestName);
        }
        let Some(req) = self.requests.iter_mut().find(|r| r.id == id) else {
            return Err(ModelError::RequestNotFound(id));
        };
        req.name = trimmed.to_string();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find_range(text: &str, needle: &str) -> Range<usize> {
        let start = text.find(needle).expect("needle should exist");
        start..(start + needle.len())
    }

    #[test]
    fn creates_secret_variable_and_replaces_only_selected_range() {
        let mut req = RequestTemplate::new(
            RequestId(1),
            "Statistics",
            "curl -H 'Bearer abc123xyz' -H 'X-Copy: abc123xyz'",
        );
        let range = find_range(&req.template, "abc123xyz");
        let outcome = req
            .create_variable(range, "token", VariableType::Secret)
            .expect("variable creation should succeed");

        assert!(matches!(outcome, CreateVariableOutcome::Created { .. }));
        assert_eq!(
            req.template,
            "curl -H 'Bearer {{token}}' -H 'X-Copy: abc123xyz'"
        );
        assert_eq!(
            req.definition("token").unwrap().var_type,
            VariableType::Secret
        );
        assert_eq!(req.value("token").unwrap().as_str(), "abc123xyz");
    }

    #[test]
    fn prevents_duplicate_variable_and_supports_reuse() {
        let mut req =
            RequestTemplate::new(RequestId(1), "Statistics", "curl -d 'a=12345' -d 'b=12345'");
        let first_range = find_range(&req.template, "12345");
        let _ = req
            .create_variable(first_range, "feed_id", VariableType::Number)
            .unwrap();

        let second_range = find_range(&req.template, "12345");
        let duplicate = req
            .create_variable(second_range.clone(), "feed_id", VariableType::Text)
            .unwrap();
        assert_eq!(
            duplicate,
            CreateVariableOutcome::AlreadyExists {
                name: "feed_id".to_string(),
                existing_type: VariableType::Number,
            }
        );

        let edit = req.reuse_variable(second_range, "feed_id").unwrap();
        assert_eq!(edit.replacement, "{{feed_id}}");
        assert_eq!(req.template, "curl -d 'a={{feed_id}}' -d 'b={{feed_id}}'");
        assert_eq!(req.active_variables().len(), 1);
    }

    #[test]
    fn renames_all_occurrences_and_keeps_value() {
        let mut req =
            RequestTemplate::new(RequestId(1), "Statistics", "curl '{{host}}/a' '{{host}}/b'");
        let first = find_range(&req.template, "host");
        let _ = req.create_variable(first, "api_host", VariableType::Text);
        req.sync_template("curl '{{api_host}}/a' '{{api_host}}/b'".to_string());
        req.set_variable_value("api_host", "https://prod.example.com")
            .unwrap();

        let edits = req.rename_variable("api_host", "base_url").unwrap();
        assert_eq!(edits.len(), 2);
        assert_eq!(req.template, "curl '{{base_url}}/a' '{{base_url}}/b'");
        assert_eq!(
            req.value("base_url").unwrap().as_str(),
            "https://prod.example.com"
        );
        assert!(req.definition("api_host").is_none());
    }

    #[test]
    fn restores_variable_name_type_and_value_on_rename_undo_and_redo() {
        let mut req = RequestTemplate::new(RequestId(1), "Stats", "curl -d 'feed=12345'");
        let original = req.template.clone();
        let range = find_range(&req.template, "12345");
        let _ = req
            .create_variable(range, "feed_id", VariableType::Number)
            .unwrap();
        let after_create = req.template.clone();

        let _ = req.rename_variable("feed_id", "source_id").unwrap();
        let after_rename = req.template.clone();
        // Edit the value after renaming; Undo/Redo must keep this updated value.
        req.set_variable_value("source_id", "99999").unwrap();

        // Undo rename
        req.sync_template_with_history(after_create.clone(), HistoryDirection::Undo);
        assert_eq!(req.active_variables().len(), 1);
        assert_eq!(req.active_variables()[0].0.name, "feed_id");
        assert_eq!(req.active_variables()[0].0.var_type, VariableType::Number);
        assert_eq!(req.active_variables()[0].1.as_str(), "99999");
        assert!(req.undefined_placeholders().is_empty());

        // Undo create
        req.sync_template_with_history(original, HistoryDirection::Undo);
        assert!(req.active_variables().is_empty());
        assert_eq!(req.unused_variables().len(), 1);
        assert_eq!(req.unused_variables()[0].1.as_str(), "99999");

        // Redo create
        req.sync_template_with_history(after_create, HistoryDirection::Redo);
        assert_eq!(req.active_variables().len(), 1);
        assert_eq!(req.active_variables()[0].0.name, "feed_id");

        // Redo rename
        req.sync_template_with_history(after_rename, HistoryDirection::Redo);
        assert_eq!(req.active_variables().len(), 1);
        assert_eq!(req.active_variables()[0].0.name, "source_id");
        assert_eq!(req.active_variables()[0].0.var_type, VariableType::Number);
        assert_eq!(req.active_variables()[0].1.as_str(), "99999");
    }

    #[test]
    fn handles_sequential_renames_with_text_edits_in_between() {
        let mut req = RequestTemplate::new(RequestId(1), "Stats", "curl -d 'feed=12345'");
        let range = find_range(&req.template, "12345");
        let _ = req
            .create_variable(range, "feed_id", VariableType::Number)
            .unwrap();
        let t_feed = req.template.clone();

        let _ = req.rename_variable("feed_id", "source_id").unwrap();
        let t_source = req.template.clone();

        // Ordinary text edit after first rename, then undone.
        let t_source_v = format!("{t_source} -v");
        req.sync_template_with_history(t_source_v.clone(), HistoryDirection::Edit);
        req.sync_template_with_history(t_source.clone(), HistoryDirection::Undo);
        assert_eq!(req.active_variables()[0].0.name, "source_id");

        let _ = req.rename_variable("source_id", "src_id").unwrap();
        assert_eq!(req.active_variables()[0].0.name, "src_id");

        // Undo second rename, then first rename.
        req.sync_template_with_history(t_source.clone(), HistoryDirection::Undo);
        assert_eq!(req.active_variables()[0].0.name, "source_id");
        req.sync_template_with_history(t_feed, HistoryDirection::Undo);
        assert_eq!(req.active_variables()[0].0.name, "feed_id");

        // Redo both renames.
        req.sync_template_with_history(t_source, HistoryDirection::Redo);
        assert_eq!(req.active_variables()[0].0.name, "source_id");
        req.sync_template_with_history(
            "curl -d 'feed={{src_id}}'".to_string(),
            HistoryDirection::Redo,
        );
        assert_eq!(req.active_variables()[0].0.name, "src_id");
    }

    #[test]
    fn keeps_rename_histories_isolated_between_requests() {
        let mut store = WorkspaceStore::new();
        let r1 = store.active_request_id();
        let range1 = find_range(&store.active_request().template, "12345");
        let _ = store
            .active_request_mut()
            .create_variable(range1, "feed_id", VariableType::Number)
            .unwrap();
        let r1_before = store.active_request().template.clone();
        let _ = store
            .active_request_mut()
            .rename_variable("feed_id", "source_id")
            .unwrap();

        let _r2 = store.create_request();
        store
            .active_request_mut()
            .sync_template("curl -d 'id=42'".to_string());
        let range2 = find_range(&store.active_request().template, "42");
        let _ = store
            .active_request_mut()
            .create_variable(range2, "item_id", VariableType::Number)
            .unwrap();
        let _ = store
            .active_request_mut()
            .rename_variable("item_id", "other_id")
            .unwrap();

        // Undo in request 1 must not touch request 2.
        store.select_request(r1).unwrap();
        store
            .active_request_mut()
            .sync_template_with_history(r1_before, HistoryDirection::Undo);
        assert_eq!(
            store.active_request().active_variables()[0].0.name,
            "feed_id"
        );

        store.select_request(RequestId(2)).unwrap();
        assert_eq!(
            store.active_request().active_variables()[0].0.name,
            "other_id"
        );
    }

    #[test]
    fn validates_resolved_command_before_copy() {
        let mut req = RequestTemplate::new(
            RequestId(1),
            "Stats",
            "curl 'https://api.example.com' -d 'n={{feed_id}}'",
        );
        // Undefined variable blocks copy.
        let v1 = req.validate_resolved();
        assert!(!v1.can_copy());
        assert!(v1.invalid_variables.contains("feed_id"));

        // Invalid Number value blocks copy.
        req.define_variable("feed_id", VariableType::Number, "not_a_number")
            .unwrap();
        let v2 = req.validate_resolved();
        assert!(!v2.can_copy());
        assert!(v2.invalid_variables.contains("feed_id"));

        // Valid Number allows copy.
        req.set_variable_value("feed_id", "12345").unwrap();
        assert!(req.validate_resolved().can_copy());

        // Empty Text variable is allowed.
        req.sync_template(
            "curl 'https://api.example.com' -d 'n={{feed_id}}' -d 'note={{note}}'".to_string(),
        );
        req.define_variable("note", VariableType::Text, "").unwrap();
        assert!(req.validate_resolved().can_copy());

        // Invalid placeholder syntax blocks copy.
        req.sync_template("curl 'https://api.example.com' -d '{{bad-name}}'".to_string());
        assert!(!req.validate_resolved().can_copy());

        // Unclosed quote blocks copy.
        req.sync_template("curl 'https://api.example.com".to_string());
        assert!(!req.validate_resolved().can_copy());
    }

    #[test]
    fn detects_secrets_and_redacts_them_from_request_debug_output() {
        let mut req = RequestTemplate::new(RequestId(1), "Stats", DEFAULT_DEMO_CURL);
        let range = find_range(&req.template, "abc123xyz");
        let _ = req
            .create_variable(range, "token", VariableType::Secret)
            .unwrap();
        req.set_variable_value("token", "top_secret_987654")
            .unwrap();

        let validation = req.validate_resolved();
        assert!(validation.can_copy());
        assert!(validation.contains_secrets());
        assert_eq!(validation.secret_variables, vec!["token".to_string()]);

        let debug_dump = format!("{req:?}");
        assert!(!debug_dump.contains("top_secret_987654"));
    }

    #[test]
    fn updating_value_never_changes_template() {
        let mut req = RequestTemplate::new(RequestId(1), "Stats", DEFAULT_DEMO_CURL);
        let range = find_range(&req.template, "abc123xyz");
        let _ = req
            .create_variable(range, "token", VariableType::Secret)
            .unwrap();
        let saved_template = req.template.clone();

        req.set_variable_value("token", "new_secret_999").unwrap();

        assert_eq!(req.template, saved_template);
        assert!(req.resolved_curl().text.contains("new_secret_999"));
        assert!(!req.resolved_curl().text.contains("{{token}}"));
    }

    #[test]
    fn handles_unicode_selection_and_multiline_replacement() {
        let source = "curl -G 'https://api.example.com/поиск' \\\n  --data-urlencode 'q=привет 🚀'";
        let mut req = RequestTemplate::new(RequestId(1), "Unicode", source);
        let range = find_range(&req.template, "привет 🚀");

        let outcome = req
            .create_variable(range, "query", VariableType::Text)
            .unwrap();
        assert!(matches!(outcome, CreateVariableOutcome::Created { .. }));
        assert_eq!(
            req.template,
            "curl -G 'https://api.example.com/поиск' \\\n  --data-urlencode 'q={{query}}'"
        );
        assert_eq!(req.value("query").unwrap().as_str(), "привет 🚀");
    }

    #[test]
    fn defines_existing_placeholder_without_changing_template() {
        let mut req = RequestTemplate::new(RequestId(1), "Manual", "curl '{{host}}/stats'");
        assert_eq!(req.undefined_placeholders(), vec!["host"]);

        req.define_variable("host", VariableType::Text, "https://api.example.com")
            .unwrap();

        assert!(req.undefined_placeholders().is_empty());
        assert_eq!(req.template, "curl '{{host}}/stats'");
        assert_eq!(
            req.resolved_curl().text,
            "curl -q \\\n  --globoff \\\n  --proto '=http,https' \\\n  --proto-redir '=http,https' \\\n  'https://api.example.com/stats' \\\n  --connect-timeout '10' \\\n  -m '60'"
        );
    }

    #[test]
    fn detects_invalid_name_and_selection_boundaries() {
        let mut req = RequestTemplate::new(RequestId(1), "Unicode", "curl -d 'q=привет'");
        let invalid_name = req.create_variable(10..12, "9bad", VariableType::Text);
        assert!(matches!(invalid_name, Err(ModelError::InvalidName(_))));

        // Byte offset inside a 2-byte UTF-8 Cyrillic character must fail cleanly.
        let inside_utf8 = req.create_variable(12..14, "query", VariableType::Text);
        assert_eq!(inside_utf8, Err(ModelError::InvalidSelection));
    }
}
