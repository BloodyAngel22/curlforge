//! Модель коллекций, запросов, профилей переменных и состояния рабочего пространства.
//!
//! Полностью независима от GPUI. Каждая сущность имеет стабильный UUID v4 идентификатор.
//! Значения переменных хранятся по стабильному `VariableId` внутри каждого `Profile`,
//! поэтому переименование переменных и Undo/Redo никогда не теряют значения других профилей.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::ops::Range;

use super::curl_parser::{ParseError, format_curl_command};
use super::ids::{CollectionId, ProfileId, RequestId, VariableId};
use super::prepared_request::{PrepareIssue, PreparedRequest, RequestSnapshot, prepare_request};
use super::template::{
    ResolveResult, find_invalid_placeholders, find_unclosed_quote, referenced_variable_names,
    rename_placeholder_edits, resolve_template,
};
use super::variable::{
    NameValidationError, VariableDefinition, VariableType, VariableValue, validate_variable_name,
};

/// Имя профиля по умолчанию для каждого нового запроса.
pub const DEFAULT_PROFILE_NAME: &str = "Default";

/// Вариант компоновки редактора cURL и панели Response (сохраняется между запусками).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResponseLayoutMode {
    #[default]
    Bottom,
    Right,
}

impl ResponseLayoutMode {
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Bottom => "bottom",
            Self::Right => "right",
        }
    }

    pub fn from_db_str(raw: &str) -> Self {
        match raw {
            "right" => Self::Right,
            _ => Self::Bottom,
        }
    }
}

/// Идентификатор тёмной темы по умолчанию (сохраняет внешний вид существующих установок).
pub const DEFAULT_DARK_THEME_ID: &str = "graphite-dark";
/// Идентификатор светлой темы по умолчанию.
pub const DEFAULT_LIGHT_THEME_ID: &str = "github-light";
/// Минимальный размер шрифта редактора в логических пикселях.
pub const MIN_EDITOR_FONT_SIZE: f32 = 11.0;
/// Максимальный размер шрифта редактора в логических пикселях.
pub const MAX_EDITOR_FONT_SIZE: f32 = 22.0;
/// Размер шрифта редактора по умолчанию в логических пикселях.
pub const DEFAULT_EDITOR_FONT_SIZE: f32 = 14.0;

/// Режим выбора темы оформления приложения.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppearanceMode {
    System,
    Light,
    #[default]
    Dark,
}

impl AppearanceMode {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn from_db_str(raw: &str) -> Self {
        match raw {
            "system" => Self::System,
            "light" => Self::Light,
            _ => Self::Dark,
        }
    }
}

/// Плотность интерфейса CurlForge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InterfaceDensity {
    Compact,
    #[default]
    Comfortable,
    Spacious,
}

impl InterfaceDensity {
    pub const ALL: [Self; 3] = [Self::Compact, Self::Comfortable, Self::Spacious];

    pub fn label(self) -> &'static str {
        match self {
            Self::Compact => "Compact",
            Self::Comfortable => "Comfortable",
            Self::Spacious => "Spacious",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Compact => "More rows and code visible on screen",
            Self::Comfortable => "Balanced desktop developer density",
            Self::Spacious => "Extra breathing room and larger targets",
        }
    }

    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Comfortable => "comfortable",
            Self::Spacious => "spacious",
        }
    }

    pub fn from_db_str(raw: &str) -> Self {
        match raw {
            "compact" => Self::Compact,
            "spacious" => Self::Spacious,
            _ => Self::Comfortable,
        }
    }
}

/// Нормализует размер шрифта редактора в допустимый диапазон `11..=22 px`.
pub fn clamp_editor_font_size(size: f32) -> f32 {
    if !size.is_finite() {
        return DEFAULT_EDITOR_FONT_SIZE;
    }
    size.clamp(MIN_EDITOR_FONT_SIZE, MAX_EDITOR_FONT_SIZE)
        .round()
}

/// Сохраняемые настройки внешнего вида приложения.
#[derive(Debug, Clone, PartialEq)]
pub struct AppearanceSettings {
    pub mode: AppearanceMode,
    pub light_theme_id: String,
    pub dark_theme_id: String,
    pub density: InterfaceDensity,
    pub editor_font_size: f32,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            mode: AppearanceMode::Dark,
            light_theme_id: DEFAULT_LIGHT_THEME_ID.to_string(),
            dark_theme_id: DEFAULT_DARK_THEME_ID.to_string(),
            density: InterfaceDensity::Comfortable,
            editor_font_size: DEFAULT_EDITOR_FONT_SIZE,
        }
    }
}

/// Сохраняемое состояние UI рабочего пространства (без HTTP-ответов).
#[derive(Debug, Clone, PartialEq)]
pub struct WorkspaceState {
    pub active_request_id: Option<RequestId>,
    pub left_panel_open: bool,
    pub right_panel_open: bool,
    pub left_panel_width: f32,
    pub right_panel_width: f32,
    pub response_layout: ResponseLayoutMode,
    pub editor_split_size: f32,
    pub h_split_size: f32,
    pub appearance: AppearanceSettings,
}

impl Default for WorkspaceState {
    fn default() -> Self {
        Self {
            active_request_id: None,
            left_panel_open: true,
            right_panel_open: true,
            left_panel_width: 240.0,
            right_panel_width: 310.0,
            response_layout: ResponseLayoutMode::Bottom,
            editor_split_size: 440.0,
            h_split_size: 560.0,
            appearance: AppearanceSettings::default(),
        }
    }
}

/// Лёгкие метаданные коллекции для дерева в левой панели.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionMeta {
    pub id: CollectionId,
    pub parent_id: Option<CollectionId>,
    pub name: String,
    pub sort_order: i64,
    pub is_expanded: bool,
}

/// Лёгкие метаданные запроса для дерева в левой панели (без шаблона и секретов).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestMeta {
    pub id: RequestId,
    pub collection_id: Option<CollectionId>,
    pub name: String,
    pub sort_order: i64,
    pub active_profile_id: Option<ProfileId>,
}

/// Одна строка видимого дерева коллекций и запросов (для рендеринга и виртуализации).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeRow {
    Collection {
        id: CollectionId,
        name: String,
        depth: usize,
        is_expanded: bool,
        request_count: usize,
    },
    Request {
        id: RequestId,
        collection_id: Option<CollectionId>,
        name: String,
        depth: usize,
    },
}

/// Профиль значений переменных конкретного запроса.
/// Все профили запроса разделяют один и тот же `template` и общий список `definitions`.
#[derive(Debug, Clone)]
pub struct Profile {
    pub id: ProfileId,
    pub name: String,
    /// Значения переменных, индексированные по стабильному `VariableId`.
    pub values: BTreeMap<VariableId, VariableValue>,
    /// Монотонные ревизии значений по каждой переменной для защиты от устаревших ack/загрузок.
    pub value_revs: BTreeMap<VariableId, u64>,
    /// Ключи записей в системном keyring для переменных типа `Secret`.
    pub secret_refs: BTreeMap<VariableId, String>,
    /// Ревизия, для которой был сохранён соответствующий `secret_ref`.
    pub secret_ref_revs: BTreeMap<VariableId, u64>,
    /// Секреты, изменённые в памяти и ожидающие записи в защищённое хранилище (`var_id -> rev`).
    pub dirty_secrets: BTreeMap<VariableId, u64>,
    /// Признак того, что секреты этого профиля уже были загружены из keyring.
    pub secrets_loaded: bool,
    /// Признак выполняющейся асинхронной загрузки секретов из keyring.
    pub secrets_loading: bool,
}

impl Profile {
    /// Создаёт новый пустой профиль.
    pub fn new(id: ProfileId, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            values: BTreeMap::new(),
            value_revs: BTreeMap::new(),
            secret_refs: BTreeMap::new(),
            secret_ref_revs: BTreeMap::new(),
            dirty_secrets: BTreeMap::new(),
            secrets_loaded: true,
            secrets_loading: false,
        }
    }

    /// Возвращает строковое значение переменной по её стабильному `VariableId`.
    pub fn value_str(&self, var_id: &VariableId) -> &str {
        self.values.get(var_id).map_or("", VariableValue::as_str)
    }

    /// Возвращает текущую ревизию значения переменной.
    pub fn value_rev(&self, var_id: &VariableId) -> u64 {
        self.value_revs.get(var_id).copied().unwrap_or(0)
    }

    /// Возвращает ревизию изменённого секрета, если он ещё не подтверждён хранилищем.
    pub fn dirty_secret_rev(&self, var_id: &VariableId) -> Option<u64> {
        self.dirty_secrets.get(var_id).copied()
    }

    /// Возвращает `true`, если профиль содержит хотя бы один неподтверждённый секрет.
    pub fn has_dirty_secrets(&self) -> bool {
        !self.dirty_secrets.is_empty()
    }

    /// Устанавливает значение переменной. Для `Secret` увеличивает ревизию и записывает её
    /// в `dirty_secrets`, чтобы старый ack не снял флаг более нового изменения.
    pub fn set_value(&mut self, var_id: VariableId, value: impl Into<String>, is_secret: bool) {
        let new_val = value.into();
        let changed = self
            .values
            .get(&var_id)
            .is_none_or(|old| old.as_str() != new_val);
        self.values
            .insert(var_id.clone(), VariableValue::new(new_val));
        if changed {
            let next_rev = self.value_rev(&var_id).wrapping_add(1).max(1);
            self.value_revs.insert(var_id.clone(), next_rev);
            if is_secret {
                self.dirty_secrets.insert(var_id, next_rev);
            }
        }
    }

    /// Применяет загруженный из keyring секрет только если пользователь не менял его
    /// после старта загрузки (`value_rev == start_rev` и запись не помечена как грязная).
    pub fn apply_loaded_secret(
        &mut self,
        var_id: VariableId,
        value: String,
        start_rev: u64,
    ) -> bool {
        if self.value_rev(&var_id) != start_rev || self.dirty_secrets.contains_key(&var_id) {
            return false;
        }
        self.values.insert(var_id, VariableValue::new(value));
        true
    }
}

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
    variable_id: VariableId,
    old_name: String,
    new_name: String,
    before_template: String,
    after_template: String,
}

/// Ошибка операции над моделью запроса, коллекции, профиля или переменной.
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
    ProfileNotFound(ProfileId),
    LastProfile,
    EmptyName(&'static str),
    DuplicateProfileName(String),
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
            Self::ProfileNotFound(id) => write!(f, "Profile '{id}' was not found."),
            Self::LastProfile => f.write_str("A request must keep at least one profile."),
            Self::EmptyName(kind) => write!(f, "{kind} name cannot be empty."),
            Self::DuplicateProfileName(name) => {
                write!(f, "Profile '{name}' already exists in this request.")
            }
        }
    }
}

impl std::error::Error for ModelError {}

/// Загруженный запрос с шаблоном, общими определениями переменных и профилями значений.
#[derive(Debug, Clone)]
pub struct RequestTemplate {
    pub id: RequestId,
    pub collection_id: Option<CollectionId>,
    pub name: String,
    pub template: String,
    /// Общие определения переменных запроса (сохраняются и при временном Undo).
    definitions: Vec<VariableDefinition>,
    /// Профили значений переменных. Гарантируется, что список не пуст.
    profiles: Vec<Profile>,
    /// Идентификатор активного профиля (всегда присутствует в `profiles`).
    active_profile_id: ProfileId,
    /// Независимые стеки переименований для синхронизации с Undo / Redo редактора.
    undo_renames: Vec<RenameStep>,
    redo_renames: Vec<RenameStep>,
}

impl RequestTemplate {
    /// Создаёт новый запрос с автоматически созданным профилем `Default`.
    #[cfg(test)]
    pub fn new(id: RequestId, name: impl Into<String>, template: impl Into<String>) -> Self {
        Self::new_in_collection(id, None, name, template)
    }

    /// Создаёт новый запрос внутри указанной коллекции с профилем `Default`.
    pub fn new_in_collection(
        id: RequestId,
        collection_id: Option<CollectionId>,
        name: impl Into<String>,
        template: impl Into<String>,
    ) -> Self {
        let default_profile = Profile::new(ProfileId::new(), DEFAULT_PROFILE_NAME);
        let active_profile_id = default_profile.id.clone();
        Self {
            id,
            collection_id,
            name: name.into(),
            template: template.into(),
            definitions: Vec::new(),
            profiles: vec![default_profile],
            active_profile_id,
            undo_renames: Vec::new(),
            redo_renames: Vec::new(),
        }
    }

    /// Создаёт независимый запрос из результата преобразования внешнего адаптера.
    /// Не хранит никакой связи с самим адаптером: после создания это обычный запрос CurlForge.
    pub fn from_adapter_conversion(
        collection_id: Option<CollectionId>,
        name: String,
        conversion: &super::adapter_protocol::AdapterConversion,
    ) -> Self {
        let mut definitions = Vec::with_capacity(conversion.variables.len());
        let mut default_profile = Profile::new(ProfileId::new(), DEFAULT_PROFILE_NAME);
        for spec in &conversion.variables {
            let var_id = VariableId::new();
            definitions.push(VariableDefinition::with_id(
                var_id.clone(),
                spec.name.clone(),
                spec.var_type,
            ));
            if let Some(val) = &spec.value
                && !val.as_str().is_empty()
            {
                default_profile.set_value(
                    var_id,
                    val.as_str().to_string(),
                    spec.var_type == VariableType::Secret,
                );
            } else {
                // Обязательно создаём запись пустого значения в профиле `Default`,
                // чтобы незаполненные переменные сразу отображались в панели Variables.
                default_profile
                    .values
                    .insert(var_id, VariableValue::default());
            }
        }
        let active_profile_id = default_profile.id.clone();
        Self {
            id: RequestId::new(),
            collection_id,
            name,
            template: conversion.curl.clone(),
            definitions,
            profiles: vec![default_profile],
            active_profile_id,
            undo_renames: Vec::new(),
            redo_renames: Vec::new(),
        }
    }

    /// Восстанавливает запрос из постоянного хранилища SQLite.
    pub fn from_persisted(
        id: RequestId,
        collection_id: Option<CollectionId>,
        name: String,
        template: String,
        definitions: Vec<VariableDefinition>,
        mut profiles: Vec<Profile>,
        active_profile_id: Option<ProfileId>,
    ) -> Self {
        if profiles.is_empty() {
            profiles.push(Profile::new(ProfileId::new(), DEFAULT_PROFILE_NAME));
        }
        // Гарантируем, что у каждого определения переменной есть запись в каждом профиле.
        for profile in &mut profiles {
            for def in &definitions {
                profile.values.entry(def.id.clone()).or_default();
            }
        }
        let chosen = active_profile_id
            .filter(|pid| profiles.iter().any(|p| &p.id == pid))
            .unwrap_or_else(|| profiles[0].id.clone());
        Self {
            id,
            collection_id,
            name,
            template,
            definitions,
            profiles,
            active_profile_id: chosen,
            undo_renames: Vec::new(),
            redo_renames: Vec::new(),
        }
    }

    /// Создаёт независимую копию запроса с новыми ID запроса, переменных и профилей.
    /// Непустые секреты помечаются как `dirty_secrets`, чтобы хранилище сохранило их
    /// под новыми независимыми ключами keyring.
    pub fn duplicate_as(&self, new_id: RequestId, new_name: impl Into<String>) -> Self {
        let mut var_id_map: HashMap<VariableId, VariableId> = HashMap::new();
        let new_defs: Vec<VariableDefinition> = self
            .definitions
            .iter()
            .map(|def| {
                let fresh = VariableId::new();
                var_id_map.insert(def.id.clone(), fresh.clone());
                VariableDefinition::with_id(fresh, def.name.clone(), def.var_type)
            })
            .collect();

        let secret_old_ids: HashSet<&VariableId> = self
            .definitions
            .iter()
            .filter(|d| d.var_type == VariableType::Secret)
            .map(|d| &d.id)
            .collect();

        let mut profile_id_map: HashMap<ProfileId, ProfileId> = HashMap::new();
        let new_profiles: Vec<Profile> = self
            .profiles
            .iter()
            .map(|prof| {
                let fresh_pid = ProfileId::new();
                profile_id_map.insert(prof.id.clone(), fresh_pid.clone());
                let mut copied = Profile::new(fresh_pid, prof.name.clone());
                copied.secrets_loaded = prof.secrets_loaded;
                for (old_vid, val) in &prof.values {
                    if let Some(new_vid) = var_id_map.get(old_vid) {
                        copied.values.insert(new_vid.clone(), val.clone());
                        if secret_old_ids.contains(old_vid) && !val.as_str().is_empty() {
                            copied.value_revs.insert(new_vid.clone(), 1);
                            copied.dirty_secrets.insert(new_vid.clone(), 1);
                        }
                    }
                }
                copied
            })
            .collect();

        let new_active = profile_id_map
            .get(&self.active_profile_id)
            .cloned()
            .unwrap_or_else(|| new_profiles[0].id.clone());

        Self {
            id: new_id,
            collection_id: self.collection_id.clone(),
            name: new_name.into(),
            template: self.template.clone(),
            definitions: new_defs,
            profiles: new_profiles,
            active_profile_id: new_active,
            undo_renames: Vec::new(),
            redo_renames: Vec::new(),
        }
    }

    /// Возвращает все определения переменных запроса.
    pub fn definitions(&self) -> &[VariableDefinition] {
        &self.definitions
    }

    /// Возвращает все профили запроса.
    pub fn profiles(&self) -> &[Profile] {
        &self.profiles
    }

    /// Возвращает идентификатор активного профиля.
    pub fn active_profile_id(&self) -> &ProfileId {
        &self.active_profile_id
    }

    /// Возвращает ссылку на активный профиль.
    pub fn active_profile(&self) -> &Profile {
        self.profiles
            .iter()
            .find(|p| p.id == self.active_profile_id)
            .expect("request always has an active profile")
    }

    /// Возвращает изменяемую ссылку на активный профиль.
    pub fn active_profile_mut(&mut self) -> &mut Profile {
        let active_id = self.active_profile_id.clone();
        self.profiles
            .iter_mut()
            .find(|p| p.id == active_id)
            .expect("request always has an active profile")
    }

    /// Возвращает профиль по идентификатору.
    pub fn profile(&self, id: &ProfileId) -> Option<&Profile> {
        self.profiles.iter().find(|p| &p.id == id)
    }

    /// Возвращает изменяемый профиль по идентификатору.
    pub fn profile_mut(&mut self, id: &ProfileId) -> Option<&mut Profile> {
        self.profiles.iter_mut().find(|p| &p.id == id)
    }

    /// Возвращает изменяемый срез всех профилей (для применения результатов синхронизации).
    pub(crate) fn profiles_mut_internal(&mut self) -> &mut [Profile] {
        &mut self.profiles
    }

    /// Переключает активный профиль запроса.
    pub fn select_profile(&mut self, id: &ProfileId) -> Result<(), ModelError> {
        if !self.profiles.iter().any(|p| &p.id == id) {
            return Err(ModelError::ProfileNotFound(id.clone()));
        }
        self.active_profile_id = id.clone();
        Ok(())
    }

    /// Создаёт новый пустой профиль с пустыми значениями для всех существующих переменных.
    pub fn create_profile(&mut self, name: &str) -> Result<ProfileId, ModelError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(ModelError::EmptyName("Profile"));
        }
        if self
            .profiles
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(trimmed))
        {
            return Err(ModelError::DuplicateProfileName(trimmed.to_string()));
        }
        let mut profile = Profile::new(ProfileId::new(), trimmed);
        for def in &self.definitions {
            profile
                .values
                .insert(def.id.clone(), VariableValue::default());
        }
        let id = profile.id.clone();
        self.profiles.push(profile);
        Ok(id)
    }

    /// Дублирует существующий профиль под новым именем с независимым `ProfileId`
    /// и независимыми записями секретов (не разделяет `secret_ref`).
    pub fn duplicate_profile(
        &mut self,
        source_id: &ProfileId,
        new_name: &str,
    ) -> Result<ProfileId, ModelError> {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return Err(ModelError::EmptyName("Profile"));
        }
        if self
            .profiles
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(trimmed))
        {
            return Err(ModelError::DuplicateProfileName(trimmed.to_string()));
        }
        let Some(source) = self.profile(source_id) else {
            return Err(ModelError::ProfileNotFound(source_id.clone()));
        };
        let secret_ids: HashSet<VariableId> = self
            .definitions
            .iter()
            .filter(|d| d.var_type == VariableType::Secret)
            .map(|d| d.id.clone())
            .collect();

        let mut copy = Profile::new(ProfileId::new(), trimmed);
        copy.secrets_loaded = source.secrets_loaded;
        for def in &self.definitions {
            let val = source.values.get(&def.id).cloned().unwrap_or_default();
            if secret_ids.contains(&def.id) && !val.as_str().is_empty() {
                copy.value_revs.insert(def.id.clone(), 1);
                copy.dirty_secrets.insert(def.id.clone(), 1);
            }
            copy.values.insert(def.id.clone(), val);
        }
        let id = copy.id.clone();
        self.profiles.push(copy);
        Ok(id)
    }

    /// Переименовывает профиль без изменения его стабильного `ProfileId`.
    pub fn rename_profile(&mut self, id: &ProfileId, new_name: &str) -> Result<(), ModelError> {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return Err(ModelError::EmptyName("Profile"));
        }
        if self
            .profiles
            .iter()
            .any(|p| &p.id != id && p.name.eq_ignore_ascii_case(trimmed))
        {
            return Err(ModelError::DuplicateProfileName(trimmed.to_string()));
        }
        let Some(profile) = self.profiles.iter_mut().find(|p| &p.id == id) else {
            return Err(ModelError::ProfileNotFound(id.clone()));
        };
        profile.name = trimmed.to_string();
        Ok(())
    }

    /// Удаляет профиль и возвращает список ключей `secret_ref`, подлежащих очистке в keyring.
    /// Последний оставшийся профиль удалить нельзя.
    pub fn delete_profile(&mut self, id: &ProfileId) -> Result<Vec<String>, ModelError> {
        if self.profiles.len() <= 1 {
            return Err(ModelError::LastProfile);
        }
        let Some(pos) = self.profiles.iter().position(|p| &p.id == id) else {
            return Err(ModelError::ProfileNotFound(id.clone()));
        };
        let removed = self.profiles.remove(pos);
        if &self.active_profile_id == id {
            let fallback_idx = pos.min(self.profiles.len() - 1);
            self.active_profile_id = self.profiles[fallback_idx].id.clone();
        }
        Ok(removed.secret_refs.into_values().collect())
    }

    /// Проверяет наличие переменной по имени и возвращает её определение.
    pub fn definition(&self, name: &str) -> Option<&VariableDefinition> {
        self.definitions.iter().find(|d| d.name == name)
    }

    /// Возвращает значение переменной в активном профиле по её имени.
    pub fn value(&self, name: &str) -> Option<&VariableValue> {
        let def = self.definition(name)?;
        self.active_profile().values.get(&def.id)
    }

    /// Возвращает карту `name -> VariableValue` для активного профиля.
    pub fn values_by_name(&self) -> BTreeMap<String, VariableValue> {
        let active = self.active_profile();
        let mut map = BTreeMap::new();
        for def in &self.definitions {
            let val = active.values.get(&def.id).cloned().unwrap_or_default();
            map.insert(def.name.clone(), val);
        }
        map
    }

    /// Возвращает список переменных, используемых в `template`, в порядке первого появления
    /// вместе со значениями активного профиля.
    pub fn active_variables(&self) -> Vec<(&VariableDefinition, &VariableValue)> {
        static EMPTY_VALUE: std::sync::LazyLock<VariableValue> =
            std::sync::LazyLock::new(VariableValue::default);
        let active = self.active_profile();
        referenced_variable_names(&self.template)
            .into_iter()
            .filter_map(|name| {
                let def = self.definitions.iter().find(|d| d.name == name)?;
                let val = active.values.get(&def.id).unwrap_or(&EMPTY_VALUE);
                Some((def, val))
            })
            .collect()
    }

    /// Возвращает переменные, сохранённые в памяти, но временно отсутствующие в тексте
    /// (например, после Undo или ручного удаления плейсхолдера).
    pub fn unused_variables(&self) -> Vec<(&VariableDefinition, &VariableValue)> {
        static EMPTY_VALUE: std::sync::LazyLock<VariableValue> =
            std::sync::LazyLock::new(VariableValue::default);
        let used: HashSet<String> = referenced_variable_names(&self.template)
            .into_iter()
            .collect();
        let active = self.active_profile();
        self.definitions
            .iter()
            .filter(|def| !used.contains(&def.name))
            .map(|def| {
                let val = active.values.get(&def.id).unwrap_or(&EMPTY_VALUE);
                (def, val)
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

    /// Создаёт неизменяемый снимок шаблона, определений и значений АКТИВНОГО профиля
    /// для безопасного фонового выполнения HTTP-запроса.
    pub fn snapshot(&self) -> RequestSnapshot {
        RequestSnapshot {
            template: self.template.clone(),
            definitions: self.definitions.clone(),
            values: self.values_by_name(),
        }
    }

    /// Подготавливает единую провалидированную модель запроса для выполнения и `Resolved`.
    pub fn prepare_request(&self) -> Result<PreparedRequest, Vec<PrepareIssue>> {
        let values = self.values_by_name();
        prepare_request(&self.template, &self.definitions, &values)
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
        let values = self.values_by_name();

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
            let raw = values.get(&name).map_or("", VariableValue::as_str);
            if let Err(reason) = def.var_type.validate_value(raw) {
                invalid_variables.insert(name.clone());
                issues.push(ResolvedIssue::InvalidVariableValue {
                    name,
                    var_type: def.var_type,
                    reason: reason.to_string(),
                });
            }
        }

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

    /// Синхронизирует шаблон с учётом направления истории (правка, Undo или Redo).
    /// При переименовании меняется только имя определения по стабильному `VariableId`,
    /// поэтому значения всех профилей остаются нетронутыми.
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
                    self.rename_definition_only(&step.variable_id, &step.old_name);
                    self.redo_renames.push(step);
                }
            }
            HistoryDirection::Redo => {
                if let Some(step) = self.redo_renames.last()
                    && step.before_template == old_template
                    && step.after_template == new_template
                {
                    let step = self.redo_renames.pop().expect("checked last above");
                    self.rename_definition_only(&step.variable_id, &step.new_name);
                    self.undo_renames.push(step);
                }
            }
            HistoryDirection::Edit => {
                self.redo_renames.clear();
            }
        }

        self.template = new_template;
    }

    /// Меняет только `name` у определения с заданным `VariableId` без переноса значений.
    fn rename_definition_only(&mut self, variable_id: &VariableId, to: &str) {
        if self.definition(to).is_some() {
            return;
        }
        if let Some(def) = self.definitions.iter_mut().find(|d| &d.id == variable_id) {
            def.name = to.to_string();
        }
    }

    /// Возвращает строковый срез для указанного байтового диапазона с проверкой границ UTF-8.
    pub fn slice_checked(&self, range: &Range<usize>) -> Result<&str, ModelError> {
        validate_byte_range(&self.template, range)?;
        Ok(&self.template[range.clone()])
    }

    /// Создаёт новую переменную из выделенного диапазона.
    /// Выделенное значение записывается в активный профиль, а в остальных профилях
    /// остаётся пустым.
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

        let def = VariableDefinition::new(name, var_type);
        let var_id = def.id.clone();
        let active_pid = self.active_profile_id.clone();
        let is_secret = var_type == VariableType::Secret;

        self.template.replace_range(selection_range, &replacement);
        self.definitions.push(def);
        for profile in &mut self.profiles {
            if profile.id == active_pid {
                profile
                    .values
                    .insert(var_id.clone(), VariableValue::new(selected_value.clone()));
                if is_secret && !selected_value.is_empty() {
                    profile.value_revs.insert(var_id.clone(), 1);
                    profile.dirty_secrets.insert(var_id.clone(), 1);
                }
            } else {
                profile
                    .values
                    .insert(var_id.clone(), VariableValue::default());
            }
        }
        self.redo_renames.clear();

        Ok(CreateVariableOutcome::Created {
            name: name.to_string(),
            edit,
        })
    }

    /// Регистрирует переменную для уже существующего в шаблоне плейсхолдера `{{name}}`.
    /// Начальное значение записывается в активный профиль; остальные профили получают пустое значение.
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
        let initial = initial_value.into();
        let def = VariableDefinition::new(name, var_type);
        let var_id = def.id.clone();
        let active_pid = self.active_profile_id.clone();
        let is_secret = var_type == VariableType::Secret;

        self.definitions.push(def);
        for profile in &mut self.profiles {
            if profile.id == active_pid {
                profile
                    .values
                    .insert(var_id.clone(), VariableValue::new(initial.clone()));
                if is_secret && !initial.is_empty() {
                    profile.value_revs.insert(var_id.clone(), 1);
                    profile.dirty_secrets.insert(var_id.clone(), 1);
                }
            } else {
                profile
                    .values
                    .insert(var_id.clone(), VariableValue::default());
            }
        }
        Ok(())
    }

    /// Подставляет ссылку на уже существующую переменную только в выделенный диапазон.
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

    /// Переименовывает переменную, сохраняя её стабильный `VariableId` и значения всех профилей.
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
        let Some(var_id) = self.definition(old_name).map(|d| d.id.clone()) else {
            return Err(ModelError::VariableNotFound(old_name.to_string()));
        };

        let before_template = self.template.clone();
        let edits = rename_placeholder_edits(&self.template, old_name, new_name);
        let new_placeholder = format!("{{{{{new_name}}}}}");
        for (range, _) in edits.iter().rev() {
            self.template.replace_range(range.clone(), &new_placeholder);
        }

        self.rename_definition_only(&var_id, new_name);
        if !edits.is_empty() {
            self.undo_renames.push(RenameStep {
                variable_id: var_id,
                old_name: old_name.to_string(),
                new_name: new_name.to_string(),
                before_template,
                after_template: self.template.clone(),
            });
            self.redo_renames.clear();
        }
        Ok(edits)
    }

    /// Изменяет тип существующей переменной (например, вручную переводит `Text` в `Secret`).
    /// При переводе в `Secret` все непустые значения во всех профилях сохраняются и помечаются
    /// как `dirty_secrets`, чтобы `StorageWorker` перенёс их в Secret Service и очистил `plain_value`.
    pub fn set_variable_type(
        &mut self,
        name: &str,
        new_type: VariableType,
    ) -> Result<(), ModelError> {
        let Some(def) = self.definitions.iter_mut().find(|d| d.name == name) else {
            return Err(ModelError::VariableNotFound(name.to_string()));
        };
        let old_type = def.var_type;
        if old_type == new_type {
            return Ok(());
        }
        let var_id = def.id.clone();
        def.var_type = new_type;

        if old_type != VariableType::Secret && new_type == VariableType::Secret {
            for profile in &mut self.profiles {
                let next_rev = profile.value_rev(&var_id).saturating_add(1);
                profile.value_revs.insert(var_id.clone(), next_rev);
                let has_value = profile
                    .values
                    .get(&var_id)
                    .is_some_and(|v| !v.as_str().is_empty());
                if has_value {
                    profile.dirty_secrets.insert(var_id.clone(), next_rev);
                }
            }
        }
        Ok(())
    }

    /// Изменяет значение переменной в АКТИВНОМ профиле, не затрагивая шаблон и другие профили.
    pub fn set_variable_value(
        &mut self,
        name: &str,
        new_value: impl Into<String>,
    ) -> Result<(), ModelError> {
        let Some(def) = self.definition(name) else {
            return Err(ModelError::VariableNotFound(name.to_string()));
        };
        let var_id = def.id.clone();
        let is_secret = def.var_type == VariableType::Secret;
        self.active_profile_mut()
            .set_value(var_id, new_value, is_secret);
        Ok(())
    }

    /// Окончательно удаляет неиспользуемую переменную и её значения из всех профилей.
    /// Возвращает список `secret_ref`, которые необходимо удалить из защищённого хранилища.
    pub fn remove_unused_variable(&mut self, name: &str) -> Result<Vec<String>, ModelError> {
        if referenced_variable_names(&self.template)
            .iter()
            .any(|used| used == name)
        {
            return Err(ModelError::VariableInUse(name.to_string()));
        }
        let Some(idx) = self.definitions.iter().position(|d| d.name == name) else {
            return Err(ModelError::VariableNotFound(name.to_string()));
        };
        let removed = self.definitions.remove(idx);
        let mut refs = Vec::new();
        for profile in &mut self.profiles {
            profile.values.remove(&removed.id);
            profile.value_revs.remove(&removed.id);
            profile.dirty_secrets.remove(&removed.id);
            profile.secret_ref_revs.remove(&removed.id);
            if let Some(sr) = profile.secret_refs.remove(&removed.id) {
                refs.push(sr);
            }
        }
        Ok(refs)
    }

    /// Проверяет, есть ли в любом профиле непустые секреты без подтверждённой записи в keyring.
    pub fn has_unsaved_secrets(&self) -> bool {
        let secret_ids: HashSet<&VariableId> = self
            .definitions
            .iter()
            .filter(|d| d.var_type == VariableType::Secret)
            .map(|d| &d.id)
            .collect();
        self.profiles.iter().any(|p| {
            secret_ids.iter().any(|vid| {
                p.dirty_secrets.contains_key(*vid)
                    || (!p.value_str(vid).is_empty()
                        && p.secrets_loaded
                        && !p.secret_refs.contains_key(*vid))
            })
        })
    }

    /// Проверяет, использует ли текущий шаблон хотя бы одну переменную типа `Secret`,
    /// значение которой ещё не загружено из keyring.
    pub fn active_profile_has_unloaded_referenced_secrets(&self) -> bool {
        let active = self.active_profile();
        if active.secrets_loaded {
            return false;
        }
        if active.secrets_loading {
            return true;
        }
        let referenced: HashSet<String> = referenced_variable_names(&self.template)
            .into_iter()
            .collect();
        self.definitions.iter().any(|d| {
            d.var_type == VariableType::Secret
                && referenced.contains(&d.name)
                && active.secret_refs.contains_key(&d.id)
        })
    }

    /// Возвращает сформированную команду Resolved из единой модели `PreparedRequest`.
    pub fn resolved_curl(&self) -> ResolveResult {
        if let Ok(prepared) = self.prepare_request() {
            return ResolveResult {
                text: prepared.to_resolved_curl(),
                unresolved: Vec::new(),
            };
        }
        let values = self.values_by_name();
        resolve_template(&self.template, &values)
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

/// Подбирает свободное имя копии (например, `"Statistics Copy"`, `"Statistics Copy 2"`).
pub fn unique_copy_name(base: &str, existing: &[String]) -> String {
    let candidate = format!("{base} Copy");
    if !existing.iter().any(|n| n.eq_ignore_ascii_case(&candidate)) {
        return candidate;
    }
    let mut n = 2usize;
    loop {
        let numbered = format!("{base} Copy {n}");
        if !existing.iter().any(|e| e.eq_ignore_ascii_case(&numbered)) {
            return numbered;
        }
        n += 1;
    }
}

/// Лёгкое представление рабочего пространства в памяти:
/// дерево хранит только метаданные, а полностью загружен только активный запрос.
#[derive(Debug, Clone)]
pub struct WorkspaceStore {
    collections: Vec<CollectionMeta>,
    requests_meta: Vec<RequestMeta>,
    active_request: Option<RequestTemplate>,
    workspace_state: WorkspaceState,
}

impl Default for WorkspaceStore {
    fn default() -> Self {
        Self::empty()
    }
}

impl WorkspaceStore {
    /// Создаёт пустое рабочее пространство без демонстрационных запросов.
    pub fn empty() -> Self {
        Self {
            collections: Vec::new(),
            requests_meta: Vec::new(),
            active_request: None,
            workspace_state: WorkspaceState::default(),
        }
    }

    /// Создаёт рабочее пространство из загруженных метаданных и опционального активного запроса.
    pub fn from_loaded(
        collections: Vec<CollectionMeta>,
        requests_meta: Vec<RequestMeta>,
        active_request: Option<RequestTemplate>,
        mut workspace_state: WorkspaceState,
    ) -> Self {
        workspace_state.active_request_id = active_request.as_ref().map(|r| r.id.clone());
        Self {
            collections,
            requests_meta,
            active_request,
            workspace_state,
        }
    }

    pub fn collections(&self) -> &[CollectionMeta] {
        &self.collections
    }

    pub fn collections_mut(&mut self) -> &mut Vec<CollectionMeta> {
        &mut self.collections
    }

    pub fn requests_meta(&self) -> &[RequestMeta] {
        &self.requests_meta
    }

    pub fn requests_meta_mut(&mut self) -> &mut Vec<RequestMeta> {
        &mut self.requests_meta
    }

    pub fn workspace_state(&self) -> &WorkspaceState {
        &self.workspace_state
    }

    pub fn workspace_state_mut(&mut self) -> &mut WorkspaceState {
        &mut self.workspace_state
    }

    pub fn active_request_id(&self) -> Option<&RequestId> {
        self.active_request.as_ref().map(|r| &r.id)
    }

    pub fn active_request(&self) -> Option<&RequestTemplate> {
        self.active_request.as_ref()
    }

    pub fn active_request_mut(&mut self) -> Option<&mut RequestTemplate> {
        self.active_request.as_mut()
    }

    /// Заменяет текущий загруженный активный запрос и синхронизирует `workspace_state`.
    pub fn set_active_request(&mut self, req: Option<RequestTemplate>) {
        self.workspace_state.active_request_id = req.as_ref().map(|r| r.id.clone());
        self.active_request = req;
    }

    /// Возвращает метаданные коллекции по идентификатору.
    pub fn collection(&self, id: &CollectionId) -> Option<&CollectionMeta> {
        self.collections.iter().find(|c| &c.id == id)
    }

    /// Возвращает метаданные запроса по идентификатору.
    pub fn request_meta(&self, id: &RequestId) -> Option<&RequestMeta> {
        self.requests_meta.iter().find(|r| &r.id == id)
    }

    /// Синхронизирует метаданные активного запроса в дереве (имя, коллекция, активный профиль).
    pub fn sync_active_meta(&mut self) {
        let Some(active) = &self.active_request else {
            return;
        };
        if let Some(meta) = self.requests_meta.iter_mut().find(|m| m.id == active.id) {
            meta.name = active.name.clone();
            meta.collection_id = active.collection_id.clone();
            meta.active_profile_id = Some(active.active_profile_id.clone());
        }
    }

    /// Проверяет, допустимо ли перемещение коллекции `id` внутрь `new_parent_id` без создания цикла
    /// и без ссылки на несуществующую коллекцию.
    pub fn can_move_collection(
        &self,
        id: &CollectionId,
        new_parent_id: Option<&CollectionId>,
    ) -> bool {
        if self.collection(id).is_none() {
            return false;
        }
        let Some(mut cursor) = new_parent_id else {
            return true;
        };
        if self.collection(cursor).is_none() {
            return false;
        }
        let mut visited = HashSet::new();
        loop {
            if cursor == id {
                return false;
            }
            if !visited.insert(cursor.clone()) {
                return false;
            }
            let Some(col) = self.collection(cursor) else {
                return false;
            };
            let Some(parent) = col.parent_id.as_ref() else {
                return true;
            };
            cursor = parent;
        }
    }

    /// Проверяет, существует ли запрос `id` и целевая коллекция (если указана).
    pub fn can_move_request(
        &self,
        id: &RequestId,
        target_collection_id: Option<&CollectionId>,
    ) -> bool {
        let request_exists = self.requests_meta.iter().any(|r| &r.id == id)
            || self.active_request.as_ref().is_some_and(|r| &r.id == id);
        if !request_exists {
            return false;
        }
        match target_collection_id {
            None => true,
            Some(cid) => self.collection(cid).is_some(),
        }
    }

    /// Возвращает все идентификаторы подколлекций (включая саму `root_id`).
    pub fn collection_subtree_ids(&self, root_id: &CollectionId) -> Vec<CollectionId> {
        let mut result = vec![root_id.clone()];
        let mut idx = 0;
        while idx < result.len() {
            let current = result[idx].clone();
            for c in &self.collections {
                if c.parent_id.as_ref() == Some(&current) && !result.contains(&c.id) {
                    result.push(c.id.clone());
                }
            }
            idx += 1;
        }
        result
    }

    /// Подсчитывает количество вложенных коллекций и запросов внутри поддерева `root_id`.
    pub fn collection_descendant_counts(&self, root_id: &CollectionId) -> (usize, usize) {
        let subtree: HashSet<CollectionId> =
            self.collection_subtree_ids(root_id).into_iter().collect();
        let nested_collections = subtree.len().saturating_sub(1);
        let request_count = self
            .requests_meta
            .iter()
            .filter(|r| {
                r.collection_id
                    .as_ref()
                    .is_some_and(|cid| subtree.contains(cid))
            })
            .count();
        (nested_collections, request_count)
    }

    /// Подбирает следующий запрос после удаления набора идентификаторов.
    pub fn next_request_after_deleting(&self, deleted: &HashSet<RequestId>) -> Option<RequestId> {
        self.requests_meta
            .iter()
            .find(|r| !deleted.contains(&r.id))
            .map(|r| r.id.clone())
    }

    /// Возвращает плоский список строк дерева коллекций и запросов с учётом сворачивания и поиска.
    pub fn visible_tree_rows(&self, search_query: &str) -> Vec<TreeRow> {
        let query = search_query.trim().to_ascii_lowercase();
        let is_searching = !query.is_empty();

        // Индексируем дочерние коллекции и запросы за один проход (O(N)).
        let mut child_cols: HashMap<Option<&CollectionId>, Vec<&CollectionMeta>> = HashMap::new();
        for col in &self.collections {
            child_cols
                .entry(col.parent_id.as_ref())
                .or_default()
                .push(col);
        }
        for list in child_cols.values_mut() {
            list.sort_by(|a, b| {
                a.sort_order
                    .cmp(&b.sort_order)
                    .then_with(|| a.name.cmp(&b.name))
            });
        }

        let mut child_reqs: HashMap<Option<&CollectionId>, Vec<&RequestMeta>> = HashMap::new();
        for req in &self.requests_meta {
            child_reqs
                .entry(req.collection_id.as_ref())
                .or_default()
                .push(req);
        }
        for list in child_reqs.values_mut() {
            list.sort_by(|a, b| {
                a.sort_order
                    .cmp(&b.sort_order)
                    .then_with(|| a.name.cmp(&b.name))
            });
        }

        // Если идёт поиск, вычисляем множество коллекций, содержащих совпадения в своём поддереве.
        let mut matching_cols: HashSet<&CollectionId> = HashSet::new();
        let mut req_counts: HashMap<&CollectionId, usize> = HashMap::new();

        fn compute_counts<'a>(
            col_id: &'a CollectionId,
            child_cols: &HashMap<Option<&'a CollectionId>, Vec<&'a CollectionMeta>>,
            child_reqs: &HashMap<Option<&'a CollectionId>, Vec<&'a RequestMeta>>,
            query: &str,
            matching_cols: &mut HashSet<&'a CollectionId>,
            req_counts: &mut HashMap<&'a CollectionId, usize>,
            visited: &mut HashSet<&'a CollectionId>,
        ) -> (usize, bool) {
            if !visited.insert(col_id) {
                return (0, false);
            }
            let direct_reqs = child_reqs.get(&Some(col_id)).map_or(&[][..], Vec::as_slice);
            let mut total = direct_reqs.len();
            let mut has_match = !query.is_empty()
                && direct_reqs
                    .iter()
                    .any(|r| r.name.to_ascii_lowercase().contains(query));

            if let Some(subcols) = child_cols.get(&Some(col_id)) {
                for sub in subcols {
                    let (sub_count, sub_match) = compute_counts(
                        &sub.id,
                        child_cols,
                        child_reqs,
                        query,
                        matching_cols,
                        req_counts,
                        visited,
                    );
                    total += sub_count;
                    if sub_match {
                        has_match = true;
                    }
                }
            }
            req_counts.insert(col_id, total);
            if has_match {
                matching_cols.insert(col_id);
            }
            (total, has_match)
        }

        let mut visited_counts = HashSet::new();
        if let Some(roots) = child_cols.get(&None) {
            for col in roots {
                let _ = compute_counts(
                    &col.id,
                    &child_cols,
                    &child_reqs,
                    &query,
                    &mut matching_cols,
                    &mut req_counts,
                    &mut visited_counts,
                );
            }
        }

        let mut rows = Vec::with_capacity(self.collections.len() + self.requests_meta.len());
        let mut visited_emit = HashSet::new();

        #[allow(clippy::too_many_arguments)]
        fn emit_level<'a>(
            parent: Option<&'a CollectionId>,
            depth: usize,
            is_searching: bool,
            query: &str,
            child_cols: &HashMap<Option<&'a CollectionId>, Vec<&'a CollectionMeta>>,
            child_reqs: &HashMap<Option<&'a CollectionId>, Vec<&'a RequestMeta>>,
            matching_cols: &HashSet<&'a CollectionId>,
            req_counts: &HashMap<&'a CollectionId, usize>,
            visited: &mut HashSet<&'a CollectionId>,
            rows: &mut Vec<TreeRow>,
        ) {
            if let Some(cols) = child_cols.get(&parent) {
                for col in cols {
                    if !visited.insert(&col.id) {
                        continue;
                    }
                    let col_name_matches =
                        is_searching && col.name.to_ascii_lowercase().contains(query);
                    if is_searching && !matching_cols.contains(&col.id) && !col_name_matches {
                        continue;
                    }
                    let expanded = if is_searching { true } else { col.is_expanded };
                    rows.push(TreeRow::Collection {
                        id: col.id.clone(),
                        name: col.name.clone(),
                        depth,
                        is_expanded: expanded,
                        request_count: req_counts.get(&col.id).copied().unwrap_or(0),
                    });
                    if expanded {
                        emit_level(
                            Some(&col.id),
                            depth + 1,
                            is_searching,
                            query,
                            child_cols,
                            child_reqs,
                            matching_cols,
                            req_counts,
                            visited,
                            rows,
                        );
                    }
                }
            }

            if let Some(reqs) = child_reqs.get(&parent) {
                for req in reqs {
                    if is_searching && !req.name.to_ascii_lowercase().contains(query) {
                        continue;
                    }
                    rows.push(TreeRow::Request {
                        id: req.id.clone(),
                        collection_id: req.collection_id.clone(),
                        name: req.name.clone(),
                        depth,
                    });
                }
            }
        }

        emit_level(
            None,
            0,
            is_searching,
            &query,
            &child_cols,
            &child_reqs,
            &matching_cols,
            &req_counts,
            &mut visited_emit,
            &mut rows,
        );

        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEMO_CURL: &str = "\
curl -G 'https://api.example.com/stats' \\
  -H 'Authorization: Bearer abc123xyz' \\
  --data-urlencode 'feed=12345' \\
  --data-urlencode 'date_from=2026-12-25'";

    fn find_range(text: &str, needle: &str) -> Range<usize> {
        let start = text.find(needle).expect("needle should exist");
        start..(start + needle.len())
    }

    #[test]
    fn creates_secret_variable_and_replaces_only_selected_range() {
        let mut req = RequestTemplate::new(
            RequestId::new(),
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
        let mut req = RequestTemplate::new(
            RequestId::new(),
            "Statistics",
            "curl -d 'a=12345' -d 'b=12345'",
        );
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
    fn renames_all_occurrences_and_keeps_values_in_all_profiles() {
        let mut req = RequestTemplate::new(
            RequestId::new(),
            "Statistics",
            "curl '{{host}}/a' '{{host}}/b'",
        );
        let default_pid = req.active_profile_id().clone();
        let banner_pid = req.create_profile("Banner").unwrap();

        let first = find_range(&req.template, "host");
        let _ = req.create_variable(first, "api_host", VariableType::Text);
        req.sync_template("curl '{{api_host}}/a' '{{api_host}}/b'".to_string());
        let var_id = req.definition("api_host").unwrap().id.clone();

        req.set_variable_value("api_host", "https://default.example.com")
            .unwrap();
        req.select_profile(&banner_pid).unwrap();
        req.set_variable_value("api_host", "https://banner.example.com")
            .unwrap();

        let edits = req.rename_variable("api_host", "base_url").unwrap();
        assert_eq!(edits.len(), 2);
        assert_eq!(req.template, "curl '{{base_url}}/a' '{{base_url}}/b'");
        assert_eq!(req.definition("base_url").unwrap().id, var_id);
        assert_eq!(
            req.value("base_url").unwrap().as_str(),
            "https://banner.example.com"
        );
        req.select_profile(&default_pid).unwrap();
        assert_eq!(
            req.value("base_url").unwrap().as_str(),
            "https://default.example.com"
        );
        assert!(req.definition("api_host").is_none());
    }

    #[test]
    fn restores_values_across_all_profiles_on_undo_and_redo() {
        let mut req = RequestTemplate::new(RequestId::new(), "Stats", "curl -d 'feed=12345'");
        let default_pid = req.active_profile_id().clone();
        let invideo_pid = req.create_profile("Invideo").unwrap();
        let original = req.template.clone();

        let range = find_range(&req.template, "12345");
        let _ = req
            .create_variable(range, "feed_id", VariableType::Number)
            .unwrap();
        let after_create = req.template.clone();
        let var_id = req.definition("feed_id").unwrap().id.clone();

        // New variable must be empty in non-active profiles.
        assert_eq!(req.profile(&invideo_pid).unwrap().value_str(&var_id), "");

        req.select_profile(&invideo_pid).unwrap();
        req.set_variable_value("feed_id", "77777").unwrap();
        req.select_profile(&default_pid).unwrap();

        let _ = req.rename_variable("feed_id", "source_id").unwrap();
        let after_rename = req.template.clone();
        req.set_variable_value("source_id", "99999").unwrap();

        // Undo rename
        req.sync_template_with_history(after_create.clone(), HistoryDirection::Undo);
        assert_eq!(req.definition("feed_id").unwrap().id, var_id);
        assert_eq!(req.value("feed_id").unwrap().as_str(), "99999");
        assert_eq!(
            req.profile(&invideo_pid).unwrap().value_str(&var_id),
            "77777"
        );

        // Undo create
        req.sync_template_with_history(original, HistoryDirection::Undo);
        assert!(req.active_variables().is_empty());
        assert_eq!(req.unused_variables().len(), 1);
        assert_eq!(
            req.profile(&invideo_pid).unwrap().value_str(&var_id),
            "77777"
        );

        // Redo create and rename
        req.sync_template_with_history(after_create, HistoryDirection::Redo);
        req.sync_template_with_history(after_rename, HistoryDirection::Redo);
        assert_eq!(req.definition("source_id").unwrap().id, var_id);
        assert_eq!(req.value("source_id").unwrap().as_str(), "99999");
        assert_eq!(
            req.profile(&invideo_pid).unwrap().value_str(&var_id),
            "77777"
        );
    }

    #[test]
    fn enforces_profile_independence_and_keeps_at_least_one_profile() {
        let mut req = RequestTemplate::new(RequestId::new(), "Stats", DEMO_CURL);
        let default_pid = req.active_profile_id().clone();
        assert_eq!(
            req.delete_profile(&default_pid),
            Err(ModelError::LastProfile)
        );

        let range = find_range(&req.template, "12345");
        let _ = req
            .create_variable(range, "feed_id", VariableType::Number)
            .unwrap();
        let banner_pid = req.create_profile("Banner").unwrap();
        let invideo_pid = req.duplicate_profile(&banner_pid, "Invideo").unwrap();

        req.select_profile(&banner_pid).unwrap();
        req.set_variable_value("feed_id", "111").unwrap();
        req.select_profile(&invideo_pid).unwrap();
        req.set_variable_value("feed_id", "222").unwrap();

        req.select_profile(&default_pid).unwrap();
        assert_eq!(req.value("feed_id").unwrap().as_str(), "12345");
        req.select_profile(&banner_pid).unwrap();
        assert_eq!(req.value("feed_id").unwrap().as_str(), "111");
        req.select_profile(&invideo_pid).unwrap();
        assert_eq!(req.value("feed_id").unwrap().as_str(), "222");

        // Snapshot taken before switching must stay immutable.
        let snap_invideo = req.snapshot();
        req.select_profile(&banner_pid).unwrap();
        assert_eq!(snap_invideo.values["feed_id"].as_str(), "222");
        assert_eq!(req.value("feed_id").unwrap().as_str(), "111");
    }

    #[test]
    fn validates_resolved_command_before_copy() {
        let mut req = RequestTemplate::new(
            RequestId::new(),
            "Stats",
            "curl 'https://api.example.com' -d 'n={{feed_id}}'",
        );
        let v1 = req.validate_resolved();
        assert!(!v1.can_copy());
        assert!(v1.invalid_variables.contains("feed_id"));

        req.define_variable("feed_id", VariableType::Number, "not_a_number")
            .unwrap();
        let v2 = req.validate_resolved();
        assert!(!v2.can_copy());
        assert!(v2.invalid_variables.contains("feed_id"));

        req.set_variable_value("feed_id", "12345").unwrap();
        assert!(req.validate_resolved().can_copy());

        req.sync_template(
            "curl 'https://api.example.com' -d 'n={{feed_id}}' -d 'note={{note}}'".to_string(),
        );
        req.define_variable("note", VariableType::Text, "").unwrap();
        assert!(req.validate_resolved().can_copy());

        req.sync_template("curl 'https://api.example.com' -d '{{bad-name}}'".to_string());
        assert!(!req.validate_resolved().can_copy());

        req.sync_template("curl 'https://api.example.com".to_string());
        assert!(!req.validate_resolved().can_copy());
    }

    #[test]
    fn detects_secrets_and_redacts_them_from_request_debug_output() {
        let mut req = RequestTemplate::new(RequestId::new(), "Stats", DEMO_CURL);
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
        let mut req = RequestTemplate::new(RequestId::new(), "Stats", DEMO_CURL);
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
        let mut req = RequestTemplate::new(RequestId::new(), "Unicode", source);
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
        let mut req = RequestTemplate::new(RequestId::new(), "Manual", "curl '{{host}}/stats'");
        assert_eq!(req.undefined_placeholders(), vec!["host"]);

        req.define_variable("host", VariableType::Text, "https://api.example.com")
            .unwrap();

        assert!(req.undefined_placeholders().is_empty());
        assert_eq!(req.template, "curl '{{host}}/stats'");
        assert_eq!(
            req.resolved_curl().text,
            "curl -q \\\n  --globoff \\\n  --proto '=http,https' \\\n  --proto-redir '=http,https' \\\n  --url 'https://api.example.com/stats' \\\n  --connect-timeout '10' \\\n  -m '60'"
        );
    }

    #[test]
    fn detects_invalid_name_and_selection_boundaries() {
        let mut req = RequestTemplate::new(RequestId::new(), "Unicode", "curl -d 'q=привет'");
        let invalid_name = req.create_variable(10..12, "9bad", VariableType::Text);
        assert!(matches!(invalid_name, Err(ModelError::InvalidName(_))));

        let inside_utf8 = req.create_variable(12..14, "query", VariableType::Text);
        assert_eq!(inside_utf8, Err(ModelError::InvalidSelection));
    }

    #[test]
    fn duplicates_request_with_independent_ids_and_profiles() {
        let mut req = RequestTemplate::new(RequestId::new(), "Stats", DEMO_CURL);
        let tok_range = find_range(&req.template, "abc123xyz");
        let _ = req
            .create_variable(tok_range, "token", VariableType::Secret)
            .unwrap();
        let pid2 = req.create_profile("Banner").unwrap();
        req.select_profile(&pid2).unwrap();
        req.set_variable_value("token", "banner_secret").unwrap();

        let copy = req.duplicate_as(RequestId::new(), "Stats Copy");
        assert_ne!(copy.id, req.id);
        assert_ne!(copy.definitions()[0].id, req.definitions()[0].id);
        assert_ne!(copy.profiles()[0].id, req.profiles()[0].id);
        assert_ne!(copy.profiles()[1].id, req.profiles()[1].id);
        assert_eq!(copy.template, req.template);
        assert_eq!(copy.value("token").unwrap().as_str(), "banner_secret");
        assert!(!copy.active_profile().dirty_secrets.is_empty());
        assert!(copy.active_profile().secret_refs.is_empty());
    }

    #[test]
    fn prevents_cyclic_collection_nesting() {
        let c1 = CollectionId::new();
        let c2 = CollectionId::new();
        let c3 = CollectionId::new();
        let store = WorkspaceStore::from_loaded(
            vec![
                CollectionMeta {
                    id: c1.clone(),
                    parent_id: None,
                    name: "Root".into(),
                    sort_order: 0,
                    is_expanded: true,
                },
                CollectionMeta {
                    id: c2.clone(),
                    parent_id: Some(c1.clone()),
                    name: "Child".into(),
                    sort_order: 0,
                    is_expanded: true,
                },
                CollectionMeta {
                    id: c3.clone(),
                    parent_id: Some(c2.clone()),
                    name: "Grandchild".into(),
                    sort_order: 0,
                    is_expanded: true,
                },
            ],
            vec![],
            None,
            WorkspaceState::default(),
        );

        assert!(!store.can_move_collection(&c1, Some(&c1)));
        assert!(!store.can_move_collection(&c1, Some(&c2)));
        assert!(!store.can_move_collection(&c1, Some(&c3)));
        assert!(!store.can_move_collection(&c3, Some(&CollectionId("missing".into()))));
        assert!(!store.can_move_collection(&CollectionId("missing".into()), None));
        assert!(store.can_move_collection(&c3, Some(&c1)));
        assert!(store.can_move_collection(&c3, None));
    }
}
