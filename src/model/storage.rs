//! Постоянное локальное хранилище CurlForge на базе SQLite (`rusqlite`).
//!
//! База данных размещается согласно XDG Base Directory Specification:
//! `$XDG_DATA_HOME/curlforge/curlforge.sqlite3` или `~/.local/share/curlforge/curlforge.sqlite3`.
//!
//! Значения переменных типа `Secret` НИКОГДА не записываются в SQLite в открытом виде:
//! для них хранится только `secret_ref`, указывающий на запись в системном защищённом хранилище.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};

use super::ids::{CollectionId, ProfileId, RequestId, VariableId, new_secret_ref};
use super::request::{
    AppearanceMode, AppearanceSettings, CollectionMeta, InterfaceDensity, Profile, RequestMeta,
    RequestTemplate, ResponseLayoutMode, WorkspaceState, clamp_editor_font_size,
};
use super::secrets::{SecretBackend, SecretError, SecretStoreStatus};
use super::variable::{VariableDefinition, VariableType, VariableValue};

/// Актуальная версия схемы SQLite.
pub const LATEST_SCHEMA_VERSION: i32 = 3;

/// Предупреждение о проблеме с защищённым хранилищем секретов (без значений секретов).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretWarning {
    pub message: String,
    pub unavailable: bool,
}

/// Ошибка слоя постоянного хранения.
#[derive(Debug)]
pub enum StorageError {
    PathUnavailable(String),
    Io(String),
    Sqlite(rusqlite::Error),
    NewerSchemaVersion { found: i32, supported: i32 },
    MigrationFailed { version: i32, reason: String },
    InvalidData(String),
    CyclicCollectionMove,
    NotFound(String),
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PathUnavailable(msg) => write!(f, "Cannot determine data directory: {msg}"),
            Self::Io(msg) => write!(f, "File system error: {msg}"),
            Self::Sqlite(err) => write!(f, "SQLite error: {err}"),
            Self::NewerSchemaVersion { found, supported } => write!(
                f,
                "Database schema version {found} is newer than supported version {supported}. Existing database was not modified."
            ),
            Self::MigrationFailed { version, reason } => write!(
                f,
                "Database migration v{version} failed: {reason}. Existing database was not deleted."
            ),
            Self::InvalidData(msg) => write!(f, "Corrupted or unexpected database data: {msg}"),
            Self::CyclicCollectionMove => {
                f.write_str("Cannot move a collection into itself or one of its subfolders.")
            }
            Self::NotFound(msg) => write!(f, "Record not found: {msg}"),
        }
    }
}

impl std::error::Error for StorageError {}

impl From<rusqlite::Error> for StorageError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Sqlite(err)
    }
}

/// Последовательные миграции схемы SQLite.
/// Новые этапы добавляют сюда следующие версии без переписывания старых.
const MIGRATIONS: &[(i32, &str, &str)] = &[(
    1,
    "initial_stage3_schema",
    "
    CREATE TABLE collections (
        id          TEXT PRIMARY KEY NOT NULL,
        parent_id   TEXT NULL REFERENCES collections(id) ON DELETE CASCADE,
        name        TEXT NOT NULL,
        sort_order  INTEGER NOT NULL DEFAULT 0,
        is_expanded INTEGER NOT NULL DEFAULT 1,
        created_at  INTEGER NOT NULL,
        updated_at  INTEGER NOT NULL
    );
    CREATE INDEX idx_collections_parent ON collections(parent_id, sort_order, name);

    CREATE TABLE requests (
        id                TEXT PRIMARY KEY NOT NULL,
        collection_id     TEXT NULL REFERENCES collections(id) ON DELETE CASCADE,
        name              TEXT NOT NULL,
        template          TEXT NOT NULL DEFAULT '',
        active_profile_id TEXT NULL REFERENCES profiles(id) ON DELETE SET NULL,
        sort_order        INTEGER NOT NULL DEFAULT 0,
        created_at        INTEGER NOT NULL,
        updated_at        INTEGER NOT NULL
    );
    CREATE INDEX idx_requests_collection ON requests(collection_id, sort_order, name);

    CREATE TABLE variable_definitions (
        id         TEXT PRIMARY KEY NOT NULL,
        request_id TEXT NOT NULL REFERENCES requests(id) ON DELETE CASCADE,
        name       TEXT NOT NULL,
        var_type   TEXT NOT NULL CHECK (var_type IN ('text', 'number', 'date', 'secret')),
        sort_order INTEGER NOT NULL DEFAULT 0,
        UNIQUE(request_id, name)
    );
    CREATE INDEX idx_variable_defs_request ON variable_definitions(request_id, sort_order);

    CREATE TABLE profiles (
        id         TEXT PRIMARY KEY NOT NULL,
        request_id TEXT NOT NULL REFERENCES requests(id) ON DELETE CASCADE,
        name       TEXT NOT NULL,
        sort_order INTEGER NOT NULL DEFAULT 0,
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL
    );
    CREATE INDEX idx_profiles_request ON profiles(request_id, sort_order, created_at);

    CREATE TABLE profile_values (
        profile_id  TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
        variable_id TEXT NOT NULL REFERENCES variable_definitions(id) ON DELETE CASCADE,
        plain_value TEXT NULL,
        secret_ref  TEXT NULL,
        PRIMARY KEY (profile_id, variable_id)
    );

    CREATE TABLE workspace_state (
        id                INTEGER PRIMARY KEY CHECK (id = 1),
        active_request_id TEXT NULL REFERENCES requests(id) ON DELETE SET NULL,
        left_panel_open   INTEGER NOT NULL DEFAULT 1,
        right_panel_open  INTEGER NOT NULL DEFAULT 1,
        left_panel_width  REAL NOT NULL DEFAULT 228.0,
        right_panel_width REAL NOT NULL DEFAULT 300.0,
        response_layout   TEXT NOT NULL DEFAULT 'bottom' CHECK (response_layout IN ('bottom', 'right')),
        editor_split_size REAL NOT NULL DEFAULT 440.0,
        h_split_size      REAL NOT NULL DEFAULT 560.0
    );
    ",
), (
    2,
    "stage4_execution_history",
    "
    CREATE TABLE history_settings (
        id                   INTEGER PRIMARY KEY CHECK (id = 1),
        enabled              INTEGER NOT NULL DEFAULT 1,
        save_bodies          INTEGER NOT NULL DEFAULT 1,
        max_age_days         INTEGER NULL DEFAULT 30,
        max_runs_per_request INTEGER NULL DEFAULT 100,
        max_total_bytes      INTEGER NULL DEFAULT 524288000
    );
    INSERT OR IGNORE INTO history_settings (id) VALUES (1);

    CREATE TABLE execution_history (
        id               TEXT PRIMARY KEY NOT NULL,
        request_id       TEXT NOT NULL REFERENCES requests(id) ON DELETE CASCADE,
        profile_id       TEXT NOT NULL,
        request_name     TEXT NOT NULL,
        profile_name     TEXT NOT NULL,
        started_at_ms    INTEGER NOT NULL,
        finished_at_ms   INTEGER NOT NULL,
        template         TEXT NOT NULL,
        variables_json   TEXT NOT NULL,
        outcome          TEXT NOT NULL CHECK (outcome IN ('success', 'http_error', 'network_error', 'timeout', 'cancelled')),
        status_code      INTEGER NULL,
        status_text      TEXT NULL,
        duration_ms      INTEGER NOT NULL,
        response_size    INTEGER NOT NULL,
        stored_body_size INTEGER NOT NULL DEFAULT 0,
        metadata_bytes   INTEGER NOT NULL DEFAULT 0,
        headers_json     TEXT NOT NULL,
        content_type     TEXT NULL,
        final_url        TEXT NULL,
        num_redirects    INTEGER NOT NULL DEFAULT 0,
        curl_exit_code   INTEGER NULL,
        error_message    TEXT NULL,
        diagnostics_json TEXT NOT NULL,
        body_rel_path    TEXT NULL,
        pinned           INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX idx_history_request_time ON execution_history(request_id, started_at_ms DESC, id DESC);
    CREATE INDEX idx_history_time ON execution_history(started_at_ms ASC, id ASC);
    CREATE INDEX idx_history_pinned ON execution_history(pinned, started_at_ms ASC);
    ",
), (
    3,
    "stage6_appearance_settings",
    "
    ALTER TABLE workspace_state ADD COLUMN appearance_mode TEXT NOT NULL DEFAULT 'dark';
    ALTER TABLE workspace_state ADD COLUMN light_theme_id TEXT NOT NULL DEFAULT 'github-light';
    ALTER TABLE workspace_state ADD COLUMN dark_theme_id TEXT NOT NULL DEFAULT 'graphite-dark';
    ALTER TABLE workspace_state ADD COLUMN density TEXT NOT NULL DEFAULT 'comfortable';
    ALTER TABLE workspace_state ADD COLUMN editor_font_size REAL NOT NULL DEFAULT 14.0;
    ",
)];

/// Вычисляет стандартный каталог данных CurlForge по XDG Base Directory Specification.
pub fn default_data_dir() -> Result<PathBuf, StorageError> {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        let path = PathBuf::from(xdg);
        // По спецификации XDG относительный путь игнорируется.
        if !path.as_os_str().is_empty() && path.is_absolute() {
            return Ok(path.join("curlforge"));
        }
    }
    let home = std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .ok_or_else(|| StorageError::PathUnavailable("HOME is not set".into()))?;
    Ok(PathBuf::from(home)
        .join(".local")
        .join("share")
        .join("curlforge"))
}

/// Вычисляет стандартный путь к файлу базы данных по XDG Base Directory Specification.
pub fn default_db_path() -> Result<PathBuf, StorageError> {
    Ok(default_data_dir()?.join("curlforge.sqlite3"))
}

/// Лёгкий снимок данных запроса для асинхронного сохранения в фоновом потоке.
/// Содержит идентификатор `id`, чтобы отложенная запись никогда не перезаписала другой запрос.
#[derive(Clone)]
pub struct RequestSavePayload {
    pub id: RequestId,
    pub collection_id: Option<CollectionId>,
    pub name: String,
    pub template: String,
    pub definitions: Vec<VariableDefinition>,
    pub profiles: Vec<Profile>,
    pub active_profile_id: ProfileId,
}

impl RequestSavePayload {
    /// Создаёт снимок из текущего состояния загруженного запроса.
    pub fn from_request(req: &RequestTemplate) -> Self {
        Self {
            id: req.id.clone(),
            collection_id: req.collection_id.clone(),
            name: req.name.clone(),
            template: req.template.clone(),
            definitions: req.definitions().to_vec(),
            profiles: req.profiles().to_vec(),
            active_profile_id: req.active_profile_id().clone(),
        }
    }
}

/// Результат сохранения секретов при записи запроса с ревизиями для защиты от гонок.
#[derive(Debug, Default, Clone)]
pub struct SecretSyncOutcome {
    /// `(profile_id, variable_id, saved_rev, new_secret_ref)`
    pub updated_refs: Vec<(ProfileId, VariableId, u64, String)>,
    /// `(profile_id, variable_id, saved_rev)`
    pub removed_refs: Vec<(ProfileId, VariableId, u64)>,
    /// `(profile_id, variable_id, failed_rev)`
    pub failed_secrets: Vec<(ProfileId, VariableId, u64)>,
    pub warnings: Vec<SecretWarning>,
}

impl SecretSyncOutcome {
    /// Возвращает `true`, если хотя бы один секрет не удалось сохранить/удалить в keyring.
    pub fn has_failed_secrets(&self) -> bool {
        !self.failed_secrets.is_empty()
    }
}

/// Результат загрузки метаданных рабочего пространства.
#[derive(Debug, Clone)]
pub struct LoadedMetadata {
    pub collections: Vec<CollectionMeta>,
    pub requests: Vec<RequestMeta>,
    pub workspace_state: WorkspaceState,
}

/// Прямой синхронный доступ к SQLite + `SecretBackend`.
/// Используется напрямую в тестах и внутри выделенного фонового потока приложения.
pub struct SqliteStorage {
    pub(super) conn: Connection,
    secrets: Arc<dyn SecretBackend>,
    pub(super) history_dir: Option<PathBuf>,
    #[cfg(test)]
    pub(super) fail_next_save_tx: bool,
    #[cfg(test)]
    pub(super) fail_next_history_tx: bool,
    #[cfg(test)]
    pub(super) fail_next_body_write: bool,
}

impl SqliteStorage {
    /// Открывает (или создаёт) базу данных по указанному пути и выполняет миграции.
    /// Существующий файл никогда не удаляется при ошибке миграции или повреждении.
    pub fn open_at(path: &Path, secrets: Arc<dyn SecretBackend>) -> Result<Self, StorageError> {
        let history_dir = if let Some(parent) = path.parent() {
            ensure_private_dir(parent)?;
            let dir = parent.join("history");
            ensure_private_dir(&dir)?;
            Some(dir)
        } else {
            None
        };
        let conn = Connection::open(path)?;
        ensure_private_file(path);
        let mut storage = Self {
            conn,
            secrets,
            history_dir,
            #[cfg(test)]
            fail_next_save_tx: false,
            #[cfg(test)]
            fail_next_history_tx: false,
            #[cfg(test)]
            fail_next_body_write: false,
        };
        storage.configure_connection(true)?;
        // Ограничиваем права на возможные вспомогательные файлы WAL/SHM.
        ensure_private_file(path);
        ensure_private_sqlite_sidecars(path);
        storage.run_migrations()?;
        ensure_private_sqlite_sidecars(path);
        let _ = storage.cleanup_orphan_history_files();
        let _ = storage.prune_history(super::history::now_unix_ms());
        Ok(storage)
    }

    /// Создаёт изолированную базу в памяти (для автоматических тестов).
    #[cfg(test)]
    pub fn open_in_memory(secrets: Arc<dyn SecretBackend>) -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory()?;
        let mut storage = Self {
            conn,
            secrets,
            history_dir: None,
            #[cfg(test)]
            fail_next_save_tx: false,
            #[cfg(test)]
            fail_next_history_tx: false,
            #[cfg(test)]
            fail_next_body_write: false,
        };
        storage.configure_connection(false)?;
        storage.run_migrations()?;
        Ok(storage)
    }

    /// Заставляет следующую транзакцию сохранения завершиться ошибкой (для тестов отката).
    #[cfg(test)]
    pub fn set_fail_next_save_tx(&mut self, fail: bool) {
        self.fail_next_save_tx = fail;
    }

    /// Возвращает ссылку на текущий backend секретов.
    pub fn secret_status(&self) -> SecretStoreStatus {
        self.secrets.availability()
    }

    /// Возвращает текущую версию схемы базы данных (`PRAGMA user_version`).
    pub fn schema_version(&self) -> Result<i32, StorageError> {
        let version: i32 = self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;
        Ok(version)
    }

    fn configure_connection(&mut self, enable_wal: bool) -> Result<(), StorageError> {
        self.conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )?;
        if enable_wal {
            let _: String = self
                .conn
                .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
            self.conn.execute_batch("PRAGMA synchronous = NORMAL;")?;
        }
        Ok(())
    }

    /// Выполняет последовательные миграции в отдельных транзакциях с обновлением `user_version`.
    fn run_migrations(&mut self) -> Result<(), StorageError> {
        let current = self.schema_version()?;
        if current > LATEST_SCHEMA_VERSION {
            return Err(StorageError::NewerSchemaVersion {
                found: current,
                supported: LATEST_SCHEMA_VERSION,
            });
        }

        // Проверяем целостность при открытии существующей базы только лёгким способом:
        // при повреждении заголовка ошибка возникнет уже на следующем SQL-запросе.
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version    INTEGER PRIMARY KEY NOT NULL,
                name       TEXT NOT NULL,
                applied_at INTEGER NOT NULL
            );",
        )?;

        for &(version, name, sql) in MIGRATIONS {
            if version <= current {
                continue;
            }
            let tx = self.conn.transaction()?;
            if let Err(err) = tx.execute_batch(sql) {
                let _ = tx.rollback();
                return Err(StorageError::MigrationFailed {
                    version,
                    reason: err.to_string(),
                });
            }
            tx.execute(
                "INSERT INTO schema_migrations (version, name, applied_at) VALUES (?1, ?2, ?3)",
                params![version, name, unix_timestamp()],
            )?;
            tx.pragma_update(None, "user_version", version)?;
            tx.commit()?;
        }

        // Гарантируем наличие единственной строки состояния рабочего пространства.
        self.conn
            .execute("INSERT OR IGNORE INTO workspace_state (id) VALUES (1)", [])?;

        Ok(())
    }

    /// Загружает только метаданные дерева (коллекции, заголовки запросов и состояние панелей).
    /// Шаблоны, значения профилей и секреты при старте не загружаются.
    pub fn load_workspace_metadata(&self) -> Result<LoadedMetadata, StorageError> {
        let mut col_stmt = self.conn.prepare(
            "SELECT id, parent_id, name, sort_order, is_expanded
             FROM collections
             ORDER BY sort_order ASC, name ASC",
        )?;
        let collections = col_stmt
            .query_map([], |row| {
                let parent: Option<String> = row.get(1)?;
                let expanded: i64 = row.get(4)?;
                Ok(CollectionMeta {
                    id: CollectionId::from_raw(row.get::<_, String>(0)?),
                    parent_id: parent.map(CollectionId::from_raw),
                    name: row.get(2)?,
                    sort_order: row.get(3)?,
                    is_expanded: expanded != 0,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut req_stmt = self.conn.prepare(
            "SELECT id, collection_id, name, sort_order, active_profile_id
             FROM requests
             ORDER BY sort_order ASC, name ASC",
        )?;
        let requests = req_stmt
            .query_map([], |row| {
                let col_id: Option<String> = row.get(1)?;
                let active_pid: Option<String> = row.get(4)?;
                Ok(RequestMeta {
                    id: RequestId::from_raw(row.get::<_, String>(0)?),
                    collection_id: col_id.map(CollectionId::from_raw),
                    name: row.get(2)?,
                    sort_order: row.get(3)?,
                    active_profile_id: active_pid.map(ProfileId::from_raw),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let workspace_state = self
            .conn
            .query_row(
                "SELECT active_request_id, left_panel_open, right_panel_open,
                        left_panel_width, right_panel_width, response_layout,
                        editor_split_size, h_split_size,
                        appearance_mode, light_theme_id, dark_theme_id,
                        density, editor_font_size
                 FROM workspace_state
                 WHERE id = 1",
                [],
                |row| {
                    let active_req: Option<String> = row.get(0)?;
                    let left_open: i64 = row.get(1)?;
                    let right_open: i64 = row.get(2)?;
                    let layout: String = row.get(5)?;
                    let appearance_mode: String = row.get(8)?;
                    let light_theme_id: String = row.get(9)?;
                    let dark_theme_id: String = row.get(10)?;
                    let density: String = row.get(11)?;
                    let editor_font_size: f64 = row.get(12)?;
                    Ok(WorkspaceState {
                        active_request_id: active_req.map(RequestId::from_raw),
                        left_panel_open: left_open != 0,
                        right_panel_open: right_open != 0,
                        left_panel_width: row.get::<_, f64>(3)? as f32,
                        right_panel_width: row.get::<_, f64>(4)? as f32,
                        response_layout: ResponseLayoutMode::from_db_str(&layout),
                        editor_split_size: row.get::<_, f64>(6)? as f32,
                        h_split_size: row.get::<_, f64>(7)? as f32,
                        appearance: AppearanceSettings {
                            mode: AppearanceMode::from_db_str(&appearance_mode),
                            light_theme_id,
                            dark_theme_id,
                            density: InterfaceDensity::from_db_str(&density),
                            editor_font_size: clamp_editor_font_size(editor_font_size as f32),
                        },
                    })
                },
            )
            .optional()?
            .unwrap_or_default();

        Ok(LoadedMetadata {
            collections,
            requests,
            workspace_state,
        })
    }

    /// Сохраняет состояние видимости панелей, их размеры, компоновку, внешний вид и активный запрос.
    pub fn save_workspace_state(&self, state: &WorkspaceState) -> Result<(), StorageError> {
        let active_id = state.active_request_id.as_ref().map(RequestId::as_str);
        let font_size = clamp_editor_font_size(state.appearance.editor_font_size);
        self.conn.execute(
            "INSERT INTO workspace_state (
                id, active_request_id, left_panel_open, right_panel_open,
                left_panel_width, right_panel_width, response_layout,
                editor_split_size, h_split_size,
                appearance_mode, light_theme_id, dark_theme_id,
                density, editor_font_size
            ) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
            ON CONFLICT(id) DO UPDATE SET
                active_request_id = excluded.active_request_id,
                left_panel_open   = excluded.left_panel_open,
                right_panel_open  = excluded.right_panel_open,
                left_panel_width  = excluded.left_panel_width,
                right_panel_width = excluded.right_panel_width,
                response_layout   = excluded.response_layout,
                editor_split_size = excluded.editor_split_size,
                h_split_size      = excluded.h_split_size,
                appearance_mode   = excluded.appearance_mode,
                light_theme_id    = excluded.light_theme_id,
                dark_theme_id     = excluded.dark_theme_id,
                density           = excluded.density,
                editor_font_size  = excluded.editor_font_size",
            params![
                active_id,
                i64::from(state.left_panel_open),
                i64::from(state.right_panel_open),
                f64::from(state.left_panel_width),
                f64::from(state.right_panel_width),
                state.response_layout.as_db_str(),
                f64::from(state.editor_split_size),
                f64::from(state.h_split_size),
                state.appearance.mode.as_db_str(),
                state.appearance.light_theme_id,
                state.appearance.dark_theme_id,
                state.appearance.density.as_db_str(),
                f64::from(font_size),
            ],
        )?;
        Ok(())
    }

    /// Загружает один запрос полностью. Секреты читаются из keyring только для активного профиля,
    /// либо для всех профилей, если `load_all_profile_secrets == true` (например, при дублировании).
    pub fn load_request(
        &self,
        id: &RequestId,
        load_all_profile_secrets: bool,
    ) -> Result<(RequestTemplate, Vec<SecretWarning>), StorageError> {
        let row = self
            .conn
            .query_row(
                "SELECT collection_id, name, template, active_profile_id
                 FROM requests
                 WHERE id = ?1",
                params![id.as_str()],
                |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?,
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| StorageError::NotFound(format!("request {}", id.0)))?;

        let (col_id_raw, name, template, active_pid_raw) = row;
        let collection_id = col_id_raw.map(CollectionId::from_raw);
        let active_profile_id = active_pid_raw.map(ProfileId::from_raw);

        let mut def_stmt = self.conn.prepare(
            "SELECT id, name, var_type
             FROM variable_definitions
             WHERE request_id = ?1
             ORDER BY sort_order ASC, name ASC",
        )?;
        let definitions = def_stmt
            .query_map(params![id.as_str()], |r| {
                let id_str: String = r.get(0)?;
                let name: String = r.get(1)?;
                let vt_str: String = r.get(2)?;
                Ok((id_str, name, vt_str))
            })?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .map(|(vid, vname, vt_str)| {
                let var_type = VariableType::from_db_str(&vt_str).ok_or_else(|| {
                    StorageError::InvalidData(format!("Unknown variable type '{vt_str}'"))
                })?;
                Ok(VariableDefinition::with_id(
                    VariableId::from_raw(vid),
                    vname,
                    var_type,
                ))
            })
            .collect::<Result<Vec<_>, StorageError>>()?;

        let secret_var_ids: HashSet<VariableId> = definitions
            .iter()
            .filter(|d| d.var_type == VariableType::Secret)
            .map(|d| d.id.clone())
            .collect();

        let mut prof_stmt = self.conn.prepare(
            "SELECT id, name
             FROM profiles
             WHERE request_id = ?1
             ORDER BY sort_order ASC, created_at ASC",
        )?;
        let mut profiles = prof_stmt
            .query_map(params![id.as_str()], |r| {
                let mut p = Profile::new(
                    ProfileId::from_raw(r.get::<_, String>(0)?),
                    r.get::<_, String>(1)?,
                );
                p.secrets_loaded = false;
                Ok(p)
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut val_stmt = self.conn.prepare(
            "SELECT pv.profile_id, pv.variable_id, pv.plain_value, pv.secret_ref
             FROM profile_values pv
             JOIN profiles p ON p.id = pv.profile_id
             WHERE p.request_id = ?1",
        )?;
        type RawProfileRow = (VariableId, Option<String>, Option<String>);
        let mut raw_values: HashMap<ProfileId, Vec<RawProfileRow>> = HashMap::new();
        let rows = val_stmt.query_map(params![id.as_str()], |r| {
            Ok((
                ProfileId::from_raw(r.get::<_, String>(0)?),
                VariableId::from_raw(r.get::<_, String>(1)?),
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })?;
        for item in rows {
            let (pid, vid, plain, sref) = item?;
            raw_values.entry(pid).or_default().push((vid, plain, sref));
        }

        let chosen_active = active_profile_id
            .clone()
            .filter(|pid| profiles.iter().any(|p| &p.id == pid))
            .or_else(|| profiles.first().map(|p| p.id.clone()));

        let mut warnings = Vec::new();
        for profile in &mut profiles {
            for def in &definitions {
                profile
                    .values
                    .insert(def.id.clone(), VariableValue::default());
            }
            if let Some(entries) = raw_values.remove(&profile.id) {
                for (vid, plain, sref) in entries {
                    if secret_var_ids.contains(&vid) {
                        // Защита: даже если кто-то вручную записал plain_value, игнорируем его для Secret.
                        if let Some(sr) = sref.filter(|s| !s.is_empty()) {
                            profile.secret_refs.insert(vid, sr);
                        }
                    } else if let Some(val) = plain {
                        profile.values.insert(vid, VariableValue::new(val));
                    }
                }
            }
            let should_load_secrets = load_all_profile_secrets
                || chosen_active.as_ref().is_some_and(|a| a == &profile.id);
            if should_load_secrets {
                let mut w = self.load_profile_secrets_into(profile);
                warnings.append(&mut w);
            }
        }

        let req = RequestTemplate::from_persisted(
            id.clone(),
            collection_id,
            name,
            template,
            definitions,
            profiles,
            active_profile_id,
        );
        Ok((req, warnings))
    }

    /// Загружает значения секретов одного профиля по его `secret_refs`.
    pub fn load_profile_secrets_into(&self, profile: &mut Profile) -> Vec<SecretWarning> {
        let mut warnings = Vec::new();
        let refs: Vec<(VariableId, String)> = profile
            .secret_refs
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if refs.is_empty() {
            profile.secrets_loaded = true;
            return warnings;
        }
        let mut had_unavailable = false;
        for (var_id, secret_ref) in refs {
            match self.secrets.get_secret(&secret_ref) {
                Ok(Some(value)) => {
                    profile.values.insert(var_id, VariableValue::new(value));
                }
                Ok(None) => {
                    warnings.push(SecretWarning {
                        message: "A stored secret entry was missing from the system keyring."
                            .into(),
                        unavailable: false,
                    });
                }
                Err(SecretError::Unavailable(reason)) => {
                    had_unavailable = true;
                    warnings.push(SecretWarning {
                        message: format!(
                            "System keyring unavailable ({reason}). Secrets cannot be loaded or saved across restarts."
                        ),
                        unavailable: true,
                    });
                    break;
                }
                Err(SecretError::BackendError(reason)) => {
                    warnings.push(SecretWarning {
                        message: format!("Failed to read secret from keyring: {reason}"),
                        unavailable: false,
                    });
                }
            }
        }
        profile.secrets_loaded = !had_unavailable;
        warnings
    }

    /// Загружает секреты для указанных `secret_refs` (при ленивом переключении профиля).
    pub fn load_secrets_for_refs(
        &self,
        refs: &BTreeMap<VariableId, String>,
    ) -> (
        BTreeMap<VariableId, VariableValue>,
        Vec<SecretWarning>,
        bool,
    ) {
        let mut loaded = BTreeMap::new();
        let mut warnings = Vec::new();
        let mut complete = true;
        for (var_id, secret_ref) in refs {
            match self.secrets.get_secret(secret_ref) {
                Ok(Some(value)) => {
                    loaded.insert(var_id.clone(), VariableValue::new(value));
                }
                Ok(None) => {
                    warnings.push(SecretWarning {
                        message: "A stored secret entry was missing from the system keyring."
                            .into(),
                        unavailable: false,
                    });
                }
                Err(SecretError::Unavailable(reason)) => {
                    complete = false;
                    warnings.push(SecretWarning {
                        message: format!(
                            "System keyring unavailable ({reason}). Secrets are kept in memory only."
                        ),
                        unavailable: true,
                    });
                    break;
                }
                Err(SecretError::BackendError(reason)) => {
                    complete = false;
                    warnings.push(SecretWarning {
                        message: format!("Failed to read secret from keyring: {reason}"),
                        unavailable: false,
                    });
                }
            }
        }
        (loaded, warnings, complete)
    }

    /// Создаёт новый запрос (и его профиль `Default`) в одной транзакции.
    pub fn create_request(&mut self, req: &RequestTemplate) -> Result<(), StorageError> {
        let now = unix_timestamp();
        let next_order: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM requests WHERE collection_id IS ?1",
            params![req.collection_id.as_ref().map(CollectionId::as_str)],
            |r| r.get(0),
        )?;

        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO requests (id, collection_id, name, template, active_profile_id, sort_order, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6, ?7)",
            params![
                req.id.as_str(),
                req.collection_id.as_ref().map(CollectionId::as_str),
                req.name,
                req.template,
                next_order,
                now,
                now,
            ],
        )?;
        for (idx, profile) in req.profiles().iter().enumerate() {
            tx.execute(
                "INSERT INTO profiles (id, request_id, name, sort_order, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    profile.id.as_str(),
                    req.id.as_str(),
                    profile.name,
                    idx as i64,
                    now,
                    now,
                ],
            )?;
        }
        tx.execute(
            "UPDATE requests SET active_profile_id = ?1 WHERE id = ?2",
            params![req.active_profile_id().as_str(), req.id.as_str()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Атомарно создаёт новый запрос вместе с определениями переменных, профилем `Default`,
    /// значениями и записями `Secret` в защищённом хранилище (используется при импорте из адаптера).
    ///
    /// Гарантии:
    /// - значения `Secret` НИКОГДА не пишутся в SQLite в открытом виде (`plain_value = NULL`);
    /// - при ошибке транзакции SQLite созданные записи keyring удаляются компенсирующим `delete_secret`,
    ///   а частично созданный запрос в базе данных не остаётся;
    /// - при недоступном Secret Service запрос сохраняется, а секреты остаются только в памяти
    ///   с явным предупреждением `SecretWarning { unavailable: true }`.
    pub fn import_request(
        &mut self,
        req: &RequestTemplate,
    ) -> Result<SecretSyncOutcome, StorageError> {
        let now = unix_timestamp();
        let mut outcome = SecretSyncOutcome::default();

        let secret_ids: HashSet<&VariableId> = req
            .definitions()
            .iter()
            .filter(|d| d.var_type == VariableType::Secret)
            .map(|d| &d.id)
            .collect();

        let mut newly_created_refs: Vec<String> = Vec::new();
        let mut effective_refs: HashMap<(ProfileId, VariableId), Option<String>> = HashMap::new();

        for profile in req.profiles() {
            for &vid in &secret_ids {
                let raw = profile.value_str(vid);
                if raw.is_empty() {
                    effective_refs.insert((profile.id.clone(), vid.clone()), None);
                    continue;
                }
                let dirty_rev = profile
                    .dirty_secret_rev(vid)
                    .unwrap_or_else(|| profile.value_rev(vid));
                let new_ref = new_secret_ref();
                match self.secrets.set_secret(&new_ref, raw) {
                    Ok(()) => {
                        newly_created_refs.push(new_ref.clone());
                        outcome.updated_refs.push((
                            profile.id.clone(),
                            vid.clone(),
                            dirty_rev,
                            new_ref.clone(),
                        ));
                        effective_refs.insert((profile.id.clone(), vid.clone()), Some(new_ref));
                    }
                    Err(err) => {
                        effective_refs.insert((profile.id.clone(), vid.clone()), None);
                        outcome
                            .failed_secrets
                            .push((profile.id.clone(), vid.clone(), dirty_rev));
                        outcome.warnings.push(SecretWarning {
                            message: format!(
                                "{err}. Secret values are kept in memory only and will not persist after restart."
                            ),
                            unavailable: matches!(err, SecretError::Unavailable(_)),
                        });
                    }
                }
            }
        }

        let tx_result: Result<(), StorageError> = (|| {
            #[cfg(test)]
            if self.fail_next_save_tx {
                self.fail_next_save_tx = false;
                return Err(StorageError::Io(
                    "Simulated SQLite transaction failure".into(),
                ));
            }

            let next_order: i64 = self.conn.query_row(
                "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM requests WHERE collection_id IS ?1",
                params![req.collection_id.as_ref().map(CollectionId::as_str)],
                |r| r.get(0),
            )?;

            let tx = self.conn.transaction()?;
            tx.execute(
                "INSERT INTO requests (id, collection_id, name, template, active_profile_id, sort_order, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6, ?7)",
                params![
                    req.id.as_str(),
                    req.collection_id.as_ref().map(CollectionId::as_str),
                    req.name,
                    req.template,
                    next_order,
                    now,
                    now,
                ],
            )?;
            for (idx, def) in req.definitions().iter().enumerate() {
                tx.execute(
                    "INSERT INTO variable_definitions (id, request_id, name, var_type, sort_order)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        def.id.as_str(),
                        req.id.as_str(),
                        def.name,
                        def.var_type.as_db_str(),
                        idx as i64,
                    ],
                )?;
            }
            for (idx, profile) in req.profiles().iter().enumerate() {
                tx.execute(
                    "INSERT INTO profiles (id, request_id, name, sort_order, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        profile.id.as_str(),
                        req.id.as_str(),
                        profile.name,
                        idx as i64,
                        now,
                        now,
                    ],
                )?;
                for def in req.definitions() {
                    if def.var_type == VariableType::Secret {
                        let sref = effective_refs
                            .get(&(profile.id.clone(), def.id.clone()))
                            .and_then(|o| o.clone());
                        tx.execute(
                            "INSERT INTO profile_values (profile_id, variable_id, plain_value, secret_ref)
                             VALUES (?1, ?2, NULL, ?3)",
                            params![profile.id.as_str(), def.id.as_str(), sref],
                        )?;
                    } else {
                        let plain = profile.value_str(&def.id);
                        tx.execute(
                            "INSERT INTO profile_values (profile_id, variable_id, plain_value, secret_ref)
                             VALUES (?1, ?2, ?3, NULL)",
                            params![profile.id.as_str(), def.id.as_str(), plain],
                        )?;
                    }
                }
            }
            tx.execute(
                "UPDATE requests SET active_profile_id = ?1 WHERE id = ?2",
                params![req.active_profile_id().as_str(), req.id.as_str()],
            )?;
            tx.commit()?;
            Ok(())
        })();

        if let Err(err) = tx_result {
            for new_ref in &newly_created_refs {
                let _ = self.secrets.delete_secret(new_ref);
            }
            return Err(err);
        }

        Ok(outcome)
    }

    /// Полностью и атомарно сохраняет запрос: шаблон, определения переменных, профили и значения.
    /// Значения `Secret` записываются ТОЛЬКО в `SecretBackend`; в SQLite сохраняется лишь `secret_ref`.
    ///
    /// Гарантии согласованности:
    /// - старые записи в keyring НИКОГДА не удаляются до успешного коммита SQLite;
    /// - при изменении секрета новое значение пишется под новым `secret_ref`, чтобы при ошибке
    ///   транзакции SQLite предыдущее корректное значение в keyring не пострадало;
    /// - при ошибке транзакции SQLite новые записи keyring удаляются компенсирующим `delete_secret`.
    pub fn save_request_payload(
        &mut self,
        payload: &RequestSavePayload,
    ) -> Result<SecretSyncOutcome, StorageError> {
        let now = unix_timestamp();
        let mut outcome = SecretSyncOutcome::default();

        let secret_ids: HashSet<&VariableId> = payload
            .definitions
            .iter()
            .filter(|d| d.var_type == VariableType::Secret)
            .map(|d| &d.id)
            .collect();

        // Считываем все текущие `secret_ref` запроса из БД ДО любых изменений в keyring.
        let old_refs: Vec<String> = self.collect_request_secret_refs(&payload.id)?;

        // Новые записи keyring, созданные в этой попытке — подлежат компенсирующему удалению при сбое SQLite.
        let mut newly_created_refs: Vec<String> = Vec::new();
        let mut effective_refs: HashMap<(ProfileId, VariableId), Option<String>> = HashMap::new();

        for profile in &payload.profiles {
            for &vid in &secret_ids {
                let existing_ref = profile.secret_refs.get(vid).cloned();
                let Some(dirty_rev) = profile.dirty_secret_rev(vid) else {
                    effective_refs.insert((profile.id.clone(), vid.clone()), existing_ref);
                    continue;
                };
                let raw = profile.value_str(vid);
                if raw.is_empty() {
                    // Не удаляем старый секрет из keyring ДО коммита SQLite!
                    // Просто обнуляем `secret_ref` в транзакции; очистка старого ключа пройдёт после commit.
                    outcome
                        .removed_refs
                        .push((profile.id.clone(), vid.clone(), dirty_rev));
                    effective_refs.insert((profile.id.clone(), vid.clone()), None);
                    continue;
                }

                // Всегда пишем обновлённый секрет под новым `secret_ref`, чтобы сохранить старое
                // корректное значение при возможном откате транзакции SQLite.
                let new_ref = new_secret_ref();
                match self.secrets.set_secret(&new_ref, raw) {
                    Ok(()) => {
                        newly_created_refs.push(new_ref.clone());
                        outcome.updated_refs.push((
                            profile.id.clone(),
                            vid.clone(),
                            dirty_rev,
                            new_ref.clone(),
                        ));
                        effective_refs.insert((profile.id.clone(), vid.clone()), Some(new_ref));
                    }
                    Err(err) => {
                        // Не пишем секрет в SQLite открытым текстом! Сохраняем только предыдущий ref.
                        effective_refs.insert((profile.id.clone(), vid.clone()), existing_ref);
                        outcome
                            .failed_secrets
                            .push((profile.id.clone(), vid.clone(), dirty_rev));
                        outcome.warnings.push(SecretWarning {
                            message: format!(
                                "{err}. Secret values are kept in memory only and will not persist after restart."
                            ),
                            unavailable: matches!(err, SecretError::Unavailable(_)),
                        });
                    }
                }
            }
        }

        let tx_result: Result<HashSet<String>, StorageError> = (|| {
            #[cfg(test)]
            if self.fail_next_save_tx {
                self.fail_next_save_tx = false;
                return Err(StorageError::Io(
                    "Simulated SQLite transaction failure".into(),
                ));
            }

            let tx = self.conn.transaction()?;
            let updated = tx.execute(
                "UPDATE requests
                 SET collection_id = ?1, name = ?2, template = ?3, active_profile_id = NULL, updated_at = ?4
                 WHERE id = ?5",
                params![
                    payload.collection_id.as_ref().map(CollectionId::as_str),
                    payload.name,
                    payload.template,
                    now,
                    payload.id.as_str(),
                ],
            )?;
            if updated == 0 {
                return Err(StorageError::NotFound(format!("request {}", payload.id.0)));
            }

            // Синхронизируем определения переменных (переименования сохраняют стабильный id).
            let keep_var_ids: HashSet<&str> =
                payload.definitions.iter().map(|d| d.id.as_str()).collect();
            let existing_var_ids: Vec<String> = {
                let mut stmt =
                    tx.prepare("SELECT id FROM variable_definitions WHERE request_id = ?1")?;
                stmt.query_map(params![payload.id.as_str()], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?
            };
            for vid in existing_var_ids {
                if !keep_var_ids.contains(vid.as_str()) {
                    tx.execute(
                        "DELETE FROM variable_definitions WHERE id = ?1",
                        params![vid],
                    )?;
                }
            }
            for def in &payload.definitions {
                // Сбрасываем возможный временный конфликт UNIQUE(request_id, name) при обмене имён.
                tx.execute(
                    "UPDATE variable_definitions SET name = '__tmp_' || id WHERE id = ?1",
                    params![def.id.as_str()],
                )?;
            }
            for (idx, def) in payload.definitions.iter().enumerate() {
                tx.execute(
                    "INSERT INTO variable_definitions (id, request_id, name, var_type, sort_order)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(id) DO UPDATE SET
                         name       = excluded.name,
                         var_type   = excluded.var_type,
                         sort_order = excluded.sort_order",
                    params![
                        def.id.as_str(),
                        payload.id.as_str(),
                        def.name,
                        def.var_type.as_db_str(),
                        idx as i64,
                    ],
                )?;
            }

            // Синхронизируем профили.
            let keep_prof_ids: HashSet<&str> =
                payload.profiles.iter().map(|p| p.id.as_str()).collect();
            let existing_prof_ids: Vec<String> = {
                let mut stmt = tx.prepare("SELECT id FROM profiles WHERE request_id = ?1")?;
                stmt.query_map(params![payload.id.as_str()], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?
            };
            for pid in existing_prof_ids {
                if !keep_prof_ids.contains(pid.as_str()) {
                    tx.execute("DELETE FROM profiles WHERE id = ?1", params![pid])?;
                }
            }
            for (idx, profile) in payload.profiles.iter().enumerate() {
                tx.execute(
                    "INSERT INTO profiles (id, request_id, name, sort_order, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(id) DO UPDATE SET
                         name       = excluded.name,
                         sort_order = excluded.sort_order,
                         updated_at = excluded.updated_at",
                    params![
                        profile.id.as_str(),
                        payload.id.as_str(),
                        profile.name,
                        idx as i64,
                        now,
                        now,
                    ],
                )?;
            }

            // Синхронизируем значения профилей. Для Secret `plain_value` ВСЕГДА `NULL`.
            let mut active_refs: HashSet<String> = HashSet::new();
            for profile in &payload.profiles {
                for def in &payload.definitions {
                    if def.var_type == VariableType::Secret {
                        let sref = effective_refs
                            .get(&(profile.id.clone(), def.id.clone()))
                            .and_then(|o| o.clone());
                        if let Some(sr) = &sref {
                            active_refs.insert(sr.clone());
                        }
                        tx.execute(
                            "INSERT INTO profile_values (profile_id, variable_id, plain_value, secret_ref)
                             VALUES (?1, ?2, NULL, ?3)
                             ON CONFLICT(profile_id, variable_id) DO UPDATE SET
                                 plain_value = NULL,
                                 secret_ref  = excluded.secret_ref",
                            params![profile.id.as_str(), def.id.as_str(), sref],
                        )?;
                    } else {
                        let plain = profile.value_str(&def.id);
                        tx.execute(
                            "INSERT INTO profile_values (profile_id, variable_id, plain_value, secret_ref)
                             VALUES (?1, ?2, ?3, NULL)
                             ON CONFLICT(profile_id, variable_id) DO UPDATE SET
                                 plain_value = excluded.plain_value,
                                 secret_ref  = NULL",
                            params![profile.id.as_str(), def.id.as_str(), plain],
                        )?;
                    }
                }
            }

            tx.execute(
                "UPDATE requests SET active_profile_id = ?1 WHERE id = ?2",
                params![payload.active_profile_id.as_str(), payload.id.as_str()],
            )?;
            tx.commit()?;
            Ok(active_refs)
        })();

        let active_refs = match tx_result {
            Ok(refs) => refs,
            Err(err) => {
                // Компенсирующее удаление новых записей keyring, чтобы не копить осиротевшие дубликаты.
                for new_ref in &newly_created_refs {
                    let _ = self.secrets.delete_secret(new_ref);
                }
                return Err(err);
            }
        };

        // Только ПОСЛЕ успешного коммита SQLite очищаем устаревшие ключи keyring.
        for old_ref in old_refs {
            if !active_refs.contains(&old_ref)
                && let Err(err) = self.secrets.delete_secret(&old_ref)
            {
                outcome.warnings.push(SecretWarning {
                    message: format!(
                        "Saved changes, but could not remove old keyring entry: {err}"
                    ),
                    unavailable: matches!(err, SecretError::Unavailable(_)),
                });
            }
        }

        Ok(outcome)
    }

    /// Переименовывает запрос.
    pub fn rename_request(&self, id: &RequestId, name: &str) -> Result<(), StorageError> {
        let updated = self.conn.execute(
            "UPDATE requests SET name = ?1, updated_at = ?2 WHERE id = ?3",
            params![name, unix_timestamp(), id.as_str()],
        )?;
        if updated == 0 {
            return Err(StorageError::NotFound(format!("request {}", id.0)));
        }
        Ok(())
    }

    /// Перемещает запрос в другую коллекцию или в корень (`None`).
    pub fn move_request(
        &self,
        id: &RequestId,
        collection_id: Option<&CollectionId>,
    ) -> Result<(), StorageError> {
        let next_order: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM requests WHERE collection_id IS ?1",
            params![collection_id.map(CollectionId::as_str)],
            |r| r.get(0),
        )?;
        let updated = self.conn.execute(
            "UPDATE requests SET collection_id = ?1, sort_order = ?2, updated_at = ?3 WHERE id = ?4",
            params![
                collection_id.map(CollectionId::as_str),
                next_order,
                unix_timestamp(),
                id.as_str(),
            ],
        )?;
        if updated == 0 {
            return Err(StorageError::NotFound(format!("request {}", id.0)));
        }
        Ok(())
    }

    /// Дублирует запрос со всеми определениями, профилями и независимыми секретами.
    pub fn duplicate_request(
        &mut self,
        source_id: &RequestId,
        new_id: RequestId,
        new_name: &str,
    ) -> Result<(RequestTemplate, SecretSyncOutcome), StorageError> {
        let (source, mut load_warnings) = self.load_request(source_id, true)?;
        let mut copy = source.duplicate_as(new_id, new_name);
        self.create_request(&copy)?;
        let mut sync = match self.save_request_payload(&RequestSavePayload::from_request(&copy)) {
            Ok(s) => s,
            Err(err) => {
                // Компенсация: не оставляем недосозданную копию запроса при сбое сохранения.
                let _ = self.conn.execute(
                    "DELETE FROM requests WHERE id = ?1",
                    params![copy.id.as_str()],
                );
                return Err(err);
            }
        };
        apply_secret_sync_to_request(&mut copy, &sync);
        load_warnings.append(&mut sync.warnings);
        sync.warnings = load_warnings;
        Ok((copy, sync))
    }

    /// Удаляет запрос из SQLite, удаляет файлы тел его истории и очищает связанные записи в keyring.
    pub fn delete_request(&mut self, id: &RequestId) -> Result<Vec<SecretWarning>, StorageError> {
        let refs = self.collect_request_secret_refs(id)?;
        let history_files = self.collect_request_history_body_paths(id)?;
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM requests WHERE id = ?1", params![id.as_str()])?;
        tx.commit()?;
        self.remove_history_body_files(&history_files);
        Ok(self.delete_secret_refs(&refs))
    }

    /// Создаёт новую коллекцию.
    pub fn create_collection(&self, col: &CollectionMeta) -> Result<(), StorageError> {
        let now = unix_timestamp();
        let next_order: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM collections WHERE parent_id IS ?1",
            params![col.parent_id.as_ref().map(CollectionId::as_str)],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO collections (id, parent_id, name, sort_order, is_expanded, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                col.id.as_str(),
                col.parent_id.as_ref().map(CollectionId::as_str),
                col.name,
                next_order,
                i64::from(col.is_expanded),
                now,
                now,
            ],
        )?;
        Ok(())
    }

    /// Переименовывает коллекцию.
    pub fn rename_collection(&self, id: &CollectionId, name: &str) -> Result<(), StorageError> {
        let updated = self.conn.execute(
            "UPDATE collections SET name = ?1, updated_at = ?2 WHERE id = ?3",
            params![name, unix_timestamp(), id.as_str()],
        )?;
        if updated == 0 {
            return Err(StorageError::NotFound(format!("collection {}", id.0)));
        }
        Ok(())
    }

    /// Сохраняет состояние раскрытости коллекции.
    pub fn set_collection_expanded(
        &self,
        id: &CollectionId,
        expanded: bool,
    ) -> Result<(), StorageError> {
        self.conn.execute(
            "UPDATE collections SET is_expanded = ?1, updated_at = ?2 WHERE id = ?3",
            params![i64::from(expanded), unix_timestamp(), id.as_str()],
        )?;
        Ok(())
    }

    /// Перемещает коллекцию внутри транзакции с проверкой отсутствия циклической вложенности.
    pub fn move_collection(
        &mut self,
        id: &CollectionId,
        new_parent: Option<&CollectionId>,
    ) -> Result<(), StorageError> {
        let tx = self.conn.transaction()?;
        if let Some(target) = new_parent {
            let mut cursor = Some(target.as_str().to_string());
            let mut visited = HashSet::new();
            while let Some(cur) = cursor {
                if cur == id.as_str() {
                    return Err(StorageError::CyclicCollectionMove);
                }
                if !visited.insert(cur.clone()) {
                    return Err(StorageError::CyclicCollectionMove);
                }
                let next: Option<String> = tx
                    .query_row(
                        "SELECT parent_id FROM collections WHERE id = ?1",
                        params![cur],
                        |r| r.get::<_, Option<String>>(0),
                    )
                    .optional()?
                    .flatten();
                cursor = next;
            }
        }
        let next_order: i64 = tx.query_row(
            "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM collections WHERE parent_id IS ?1",
            params![new_parent.map(CollectionId::as_str)],
            |r| r.get(0),
        )?;
        let updated = tx.execute(
            "UPDATE collections SET parent_id = ?1, sort_order = ?2, updated_at = ?3 WHERE id = ?4",
            params![
                new_parent.map(CollectionId::as_str),
                next_order,
                unix_timestamp(),
                id.as_str(),
            ],
        )?;
        if updated == 0 {
            return Err(StorageError::NotFound(format!("collection {}", id.0)));
        }
        tx.commit()?;
        Ok(())
    }

    /// Удаляет коллекцию вместе со всеми вложенными коллекциями, запросами и их историей,
    /// а затем очищает связанные секреты в keyring.
    pub fn delete_collection(
        &mut self,
        id: &CollectionId,
    ) -> Result<(Vec<RequestId>, Vec<SecretWarning>), StorageError> {
        let (request_ids, secret_refs) = self.collect_collection_subtree_refs(id)?;
        let history_files = self.collect_collection_history_body_paths(id)?;
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM collections WHERE id = ?1",
            params![id.as_str()],
        )?;
        tx.commit()?;
        self.remove_history_body_files(&history_files);
        let warnings = self.delete_secret_refs(&secret_refs);
        Ok((request_ids, warnings))
    }

    /// Удаляет набор ключей `secret_ref` из защищённого хранилища (best-effort).
    pub fn delete_secret_refs(&self, refs: &[String]) -> Vec<SecretWarning> {
        let mut warnings = Vec::new();
        for sr in refs {
            if let Err(err) = self.secrets.delete_secret(sr) {
                warnings.push(SecretWarning {
                    message: format!("Failed to delete secret from keyring: {err}"),
                    unavailable: matches!(err, SecretError::Unavailable(_)),
                });
            }
        }
        warnings
    }

    fn collect_request_secret_refs(&self, id: &RequestId) -> Result<Vec<String>, StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT pv.secret_ref
             FROM profile_values pv
             JOIN profiles p ON p.id = pv.profile_id
             WHERE p.request_id = ?1 AND pv.secret_ref IS NOT NULL",
        )?;
        let refs = stmt
            .query_map(params![id.as_str()], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(refs)
    }

    fn collect_collection_subtree_refs(
        &self,
        root_id: &CollectionId,
    ) -> Result<(Vec<RequestId>, Vec<String>), StorageError> {
        let mut req_stmt = self.conn.prepare(
            "WITH RECURSIVE sub(id) AS (
                 SELECT id FROM collections WHERE id = ?1
                 UNION ALL
                 SELECT c.id FROM collections c JOIN sub ON c.parent_id = sub.id
             )
             SELECT r.id FROM requests r WHERE r.collection_id IN (SELECT id FROM sub)",
        )?;
        let req_ids = req_stmt
            .query_map(params![root_id.as_str()], |r| {
                Ok(RequestId::from_raw(r.get::<_, String>(0)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut ref_stmt = self.conn.prepare(
            "WITH RECURSIVE sub(id) AS (
                 SELECT id FROM collections WHERE id = ?1
                 UNION ALL
                 SELECT c.id FROM collections c JOIN sub ON c.parent_id = sub.id
             )
             SELECT pv.secret_ref
             FROM profile_values pv
             JOIN profiles p ON p.id = pv.profile_id
             JOIN requests r ON r.id = p.request_id
             WHERE r.collection_id IN (SELECT id FROM sub)
               AND pv.secret_ref IS NOT NULL",
        )?;
        let refs = ref_stmt
            .query_map(params![root_id.as_str()], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;

        Ok((req_ids, refs))
    }

    /// Читает сырое содержимое таблицы `profile_values` (для проверок безопасности в тестах).
    #[cfg(test)]
    pub fn raw_profile_values(&self) -> Vec<(Option<String>, Option<String>)> {
        let mut stmt = self
            .conn
            .prepare("SELECT plain_value, secret_ref FROM profile_values")
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }
}

/// Применяет результат синхронизации секретов к профилю, строго сравнивая ревизии.
/// Подтверждение записи старого значения никогда не снимает признак изменения нового значения.
fn apply_secret_sync_to_profile(prof: &mut Profile, sync: &SecretSyncOutcome) {
    for (pid, vid, saved_rev, sref) in &sync.updated_refs {
        if pid != &prof.id {
            continue;
        }
        let ref_rev = prof.secret_ref_revs.get(vid).copied().unwrap_or(0);
        if *saved_rev >= ref_rev {
            prof.secret_refs.insert(vid.clone(), sref.clone());
            prof.secret_ref_revs.insert(vid.clone(), *saved_rev);
        }
        if prof.dirty_secret_rev(vid) == Some(*saved_rev) {
            prof.dirty_secrets.remove(vid);
        }
    }
    for (pid, vid, saved_rev) in &sync.removed_refs {
        if pid != &prof.id {
            continue;
        }
        let ref_rev = prof.secret_ref_revs.get(vid).copied().unwrap_or(0);
        if *saved_rev >= ref_rev {
            prof.secret_refs.remove(vid);
            prof.secret_ref_revs.remove(vid);
        }
        if prof.dirty_secret_rev(vid) == Some(*saved_rev) {
            prof.dirty_secrets.remove(vid);
        }
    }
    for (pid, vid, failed_rev) in &sync.failed_secrets {
        if pid != &prof.id {
            continue;
        }
        if prof.value_rev(vid) == *failed_rev {
            prof.dirty_secrets.insert(vid.clone(), *failed_rev);
        }
    }
}

/// Применяет результат синхронизации секретов обратно к модели запроса в памяти.
pub fn apply_secret_sync_to_request(req: &mut RequestTemplate, sync: &SecretSyncOutcome) {
    for profile in req.profiles_mut_internal() {
        apply_secret_sync_to_profile(profile, sync);
    }
}

fn unix_timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

pub(super) fn ensure_private_dir(path: &Path) -> Result<(), StorageError> {
    std::fs::create_dir_all(path).map_err(|e| StorageError::Io(e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = std::fs::Permissions::from_mode(0o700);
        let _ = std::fs::set_permissions(path, perms);
    }
    Ok(())
}

pub(super) fn ensure_private_file(path: &Path) {
    #[cfg(unix)]
    if path.exists() {
        use std::os::unix::fs::PermissionsExt;
        let perms = std::fs::Permissions::from_mode(0o600);
        let _ = std::fs::set_permissions(path, perms);
    }
}

fn ensure_private_sqlite_sidecars(db_path: &Path) {
    let base = db_path.as_os_str().to_string_lossy();
    ensure_private_file(Path::new(&format!("{base}-wal")));
    ensure_private_file(Path::new(&format!("{base}-shm")));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::secrets::MockSecretBackend;
    use crate::model::storage_worker::StorageWorker;
    use std::fs;
    use std::time::Instant;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("curlforge_stage3_{tag}_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn creates_database_with_migrations_and_private_permissions() {
        let dir = temp_dir("create_db");
        let db_dir = dir.join("nested").join("curlforge");
        let db_path = db_dir.join("curlforge.sqlite3");
        let secrets = Arc::new(MockSecretBackend::available());

        let storage = SqliteStorage::open_at(&db_path, secrets.clone()).unwrap();
        assert_eq!(storage.schema_version().unwrap(), LATEST_SCHEMA_VERSION);
        assert!(db_path.exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = fs::metadata(&db_dir).unwrap().permissions().mode() & 0o777;
            let file_mode = fs::metadata(&db_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }

        // Reopening existing DB must preserve schema version cleanly.
        drop(storage);
        let reopened = SqliteStorage::open_at(&db_path, secrets).unwrap();
        assert_eq!(reopened.schema_version().unwrap(), LATEST_SCHEMA_VERSION);
        let meta = reopened.load_workspace_metadata().unwrap();
        assert!(meta.collections.is_empty());
        assert!(meta.requests.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_newer_schema_and_corrupted_db_without_deleting_file() {
        let dir = temp_dir("newer_corrupt");
        let secrets = Arc::new(MockSecretBackend::available());

        // Newer schema version.
        let newer_path = dir.join("newer.sqlite3");
        {
            let conn = Connection::open(&newer_path).unwrap();
            conn.pragma_update(None, "user_version", LATEST_SCHEMA_VERSION + 5)
                .unwrap();
        }
        let err = SqliteStorage::open_at(&newer_path, secrets.clone())
            .err()
            .expect("should reject newer schema");
        assert!(matches!(err, StorageError::NewerSchemaVersion { .. }));
        assert!(newer_path.exists());

        // Corrupted DB file must not be deleted.
        let corrupt_path = dir.join("corrupt.sqlite3");
        let garbage = b"not a sqlite database at all";
        fs::write(&corrupt_path, garbage).unwrap();
        let err2 = SqliteStorage::open_at(&corrupt_path, secrets)
            .err()
            .expect("should reject corrupted db");
        assert!(matches!(err2, StorageError::Sqlite(_)));
        assert_eq!(fs::read(&corrupt_path).unwrap(), garbage);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn migrates_v2_database_to_v3_preserving_data_and_defaulting_to_graphite_dark() {
        let dir = temp_dir("migrate_v2_v3");
        let db_path = dir.join("curlforge.sqlite3");
        let secrets = Arc::new(MockSecretBackend::available());

        // Manually build a v2 database without Stage 6 appearance columns.
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(MIGRATIONS[0].2).unwrap();
            conn.execute_batch(MIGRATIONS[1].2).unwrap();
            conn.execute(
                "INSERT INTO workspace_state (id, left_panel_open, right_panel_open, left_panel_width, right_panel_width, response_layout, editor_split_size, h_split_size)
                 VALUES (1, 1, 0, 275.0, 310.0, 'right', 420.0, 580.0)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO requests (id, name, template, sort_order, created_at, updated_at)
                 VALUES ('req-legacy-1', 'Legacy Req', 'curl https://example.com', 0, 1, 1)",
                [],
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 2).unwrap();
        }

        let storage = SqliteStorage::open_at(&db_path, secrets).unwrap();
        assert_eq!(storage.schema_version().unwrap(), LATEST_SCHEMA_VERSION);
        let meta = storage.load_workspace_metadata().unwrap();
        assert_eq!(meta.requests.len(), 1);
        assert_eq!(meta.requests[0].name, "Legacy Req");
        assert_eq!(meta.workspace_state.left_panel_width, 275.0);
        assert_eq!(
            meta.workspace_state.response_layout,
            ResponseLayoutMode::Right
        );
        assert!(!meta.workspace_state.right_panel_open);
        assert_eq!(
            meta.workspace_state.appearance,
            AppearanceSettings::default()
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_and_restores_request_profiles_and_never_writes_plaintext_secrets() {
        let dir = temp_dir("secrets");
        let db_path = dir.join("curlforge.sqlite3");
        let secrets = Arc::new(MockSecretBackend::available());
        let secret_default = "SUPER_SECRET_DEFAULT_TOKEN_XYZ_987";
        let secret_banner = "SUPER_SECRET_BANNER_TOKEN_ABC_654";

        let req_id = RequestId::new();
        let banner_pid;
        {
            let mut storage = SqliteStorage::open_at(&db_path, secrets.clone()).unwrap();
            let mut req = RequestTemplate::new(
                req_id.clone(),
                "Statistics",
                "curl 'https://api.example.com' -H 'Authorization: Bearer {{token}}' -d 'feed={{feed_id}}'",
            );
            req.define_variable("token", VariableType::Secret, secret_default)
                .unwrap();
            req.define_variable("feed_id", VariableType::Number, "100")
                .unwrap();
            banner_pid = req.create_profile("Banner").unwrap();
            req.select_profile(&banner_pid).unwrap();
            req.set_variable_value("token", secret_banner).unwrap();
            req.set_variable_value("feed_id", "200").unwrap();

            storage.create_request(&req).unwrap();
            let sync = storage
                .save_request_payload(&RequestSavePayload::from_request(&req))
                .unwrap();
            assert!(sync.warnings.is_empty());
            apply_secret_sync_to_request(&mut req, &sync);
            assert_eq!(secrets.entry_count(), 2);

            // Check raw SQLite rows: NO plaintext secret allowed anywhere.
            for (plain, _sref) in storage.raw_profile_values() {
                if let Some(p) = plain {
                    assert!(!p.contains(secret_default));
                    assert!(!p.contains(secret_banner));
                }
            }
        }

        // Check raw file bytes on disk as well.
        let raw_bytes = fs::read(&db_path).unwrap();
        let raw_lossy = String::from_utf8_lossy(&raw_bytes);
        assert!(!raw_lossy.contains(secret_default));
        assert!(!raw_lossy.contains(secret_banner));

        // Reopen: active profile is Banner; Default secrets are NOT loaded lazily until switched.
        let reopened = SqliteStorage::open_at(&db_path, secrets.clone()).unwrap();
        let (mut loaded, warnings) = reopened.load_request(&req_id, false).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(loaded.active_profile().name, "Banner");
        assert_eq!(loaded.value("token").unwrap().as_str(), secret_banner);
        assert_eq!(loaded.value("feed_id").unwrap().as_str(), "200");

        let default_pid = loaded
            .profiles()
            .iter()
            .find(|p| p.name == "Default")
            .unwrap()
            .id
            .clone();
        assert!(!loaded.profile(&default_pid).unwrap().secrets_loaded);

        // Load Default secrets lazily on switch.
        let w = reopened.load_profile_secrets_into(loaded.profile_mut(&default_pid).unwrap());
        assert!(w.is_empty());
        loaded.select_profile(&default_pid).unwrap();
        assert_eq!(loaded.value("token").unwrap().as_str(), secret_default);
        assert_eq!(loaded.value("feed_id").unwrap().as_str(), "100");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn handles_unavailable_keyring_and_write_errors_without_plaintext_fallback() {
        let dir = temp_dir("keyring_unavail");
        let db_path = dir.join("curlforge.sqlite3");
        let secrets = Arc::new(MockSecretBackend::unavailable("No org.freedesktop.secrets"));
        let mut storage = SqliteStorage::open_at(&db_path, secrets.clone()).unwrap();
        assert!(!storage.secret_status().is_available());

        let secret_val = "EPHEMERAL_SESSION_SECRET_999";
        let mut req = RequestTemplate::new(
            RequestId::new(),
            "Session Only",
            "curl 'https://api.example.com' -H 'X-Key: {{key}}'",
        );
        req.define_variable("key", VariableType::Secret, secret_val)
            .unwrap();
        storage.create_request(&req).unwrap();
        let sync = storage
            .save_request_payload(&RequestSavePayload::from_request(&req))
            .unwrap();
        assert!(!sync.warnings.is_empty());
        assert!(sync.warnings[0].unavailable);
        assert!(!sync.failed_secrets.is_empty());
        apply_secret_sync_to_request(&mut req, &sync);

        // Template saved, secret value stayed in memory only, SQLite has NULL plain_value.
        assert_eq!(req.value("key").unwrap().as_str(), secret_val);
        for (plain, sref) in storage.raw_profile_values() {
            assert!(plain.is_none());
            assert!(sref.is_none());
        }

        // Now simulate keyring coming back online and retry write: secret persists cleanly.
        secrets.set_unavailable(None);
        let sync2 = storage
            .save_request_payload(&RequestSavePayload::from_request(&req))
            .unwrap();
        assert!(sync2.warnings.is_empty());
        assert_eq!(secrets.entry_count(), 1);
        apply_secret_sync_to_request(&mut req, &sync2);

        // Simulate write failure while changing secret: old secret_ref must NOT be wiped.
        let old_ref = req
            .active_profile()
            .secret_refs
            .values()
            .next()
            .unwrap()
            .clone();
        secrets.set_fail_writes(true);
        req.set_variable_value("key", "NEW_FAILED_SECRET").unwrap();
        let sync3 = storage
            .save_request_payload(&RequestSavePayload::from_request(&req))
            .unwrap();
        assert!(!sync3.warnings.is_empty());
        assert_eq!(secrets.peek(&old_ref).as_deref(), Some(secret_val));

        // Simulate read failure on load -> returns warning, no panic, no secret leak.
        secrets.set_fail_writes(false);
        secrets.set_fail_reads(true);
        let (_loaded, read_warnings) = storage.load_request(&req.id, false).unwrap();
        assert!(!read_warnings.is_empty());
        assert!(!read_warnings[0].message.contains(secret_val));

        // Simulate delete failure when clearing a secret:
        // SQLite commits secret_ref = NULL first, cleanup warning is emitted, and old keyring entry stays intact until cleaned up.
        secrets.set_fail_reads(false);
        secrets.set_fail_deletes(true);
        req.set_variable_value("key", "").unwrap();
        let del_sync = storage
            .save_request_payload(&RequestSavePayload::from_request(&req))
            .unwrap();
        assert!(!del_sync.warnings.is_empty());
        assert!(del_sync.warnings[0].message.contains("old keyring entry"));
        assert!(del_sync.failed_secrets.is_empty());
        assert_eq!(secrets.peek(&old_ref).as_deref(), Some(secret_val));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn manages_nested_collections_moves_cycles_and_cascade_deletes_secrets() {
        let secrets = Arc::new(MockSecretBackend::available());
        let mut storage = SqliteStorage::open_in_memory(secrets.clone()).unwrap();

        let root = CollectionMeta {
            id: CollectionId::new(),
            parent_id: None,
            name: "Analytics".into(),
            sort_order: 0,
            is_expanded: true,
        };
        let child = CollectionMeta {
            id: CollectionId::new(),
            parent_id: Some(root.id.clone()),
            name: "Reports".into(),
            sort_order: 0,
            is_expanded: false,
        };
        storage.create_collection(&root).unwrap();
        storage.create_collection(&child).unwrap();

        // Cycle must be rejected inside SQLite transaction.
        assert!(matches!(
            storage.move_collection(&root.id, Some(&child.id)),
            Err(StorageError::CyclicCollectionMove)
        ));
        assert!(matches!(
            storage.move_collection(&root.id, Some(&root.id)),
            Err(StorageError::CyclicCollectionMove)
        ));

        // Add request inside child collection with a secret.
        let mut req = RequestTemplate::new_in_collection(
            RequestId::new(),
            Some(child.id.clone()),
            "Daily",
            "curl 'https://api.example.com' -H 'X-Tok: {{t}}'",
        );
        req.define_variable("t", VariableType::Secret, "child_tok")
            .unwrap();
        storage.create_request(&req).unwrap();
        let sync = storage
            .save_request_payload(&RequestSavePayload::from_request(&req))
            .unwrap();
        apply_secret_sync_to_request(&mut req, &sync);
        assert_eq!(secrets.entry_count(), 1);

        // Move request to root (no collection), then back to child.
        storage.move_request(&req.id, None).unwrap();
        let m1 = storage.load_workspace_metadata().unwrap();
        assert_eq!(m1.requests[0].collection_id, None);
        storage.move_request(&req.id, Some(&child.id)).unwrap();

        // Duplicate request -> independent secret entries (count becomes 2).
        let (dup, dup_sync) = storage
            .duplicate_request(&req.id, RequestId::new(), "Daily Copy")
            .unwrap();
        assert!(dup_sync.warnings.is_empty());
        assert_ne!(dup.id, req.id);
        assert_eq!(secrets.entry_count(), 2);

        // Deleting root collection cascades to child, both requests, and cleans up BOTH secrets.
        let (removed_ids, del_warnings) = storage.delete_collection(&root.id).unwrap();
        assert!(del_warnings.is_empty());
        assert_eq!(removed_ids.len(), 2);
        assert_eq!(secrets.entry_count(), 0);
        let m_after = storage.load_workspace_metadata().unwrap();
        assert!(m_after.collections.is_empty());
        assert!(m_after.requests.is_empty());
    }

    #[test]
    fn persists_workspace_state_and_handles_rapid_sequential_worker_saves() {
        let dir = temp_dir("worker_rapid");
        let db_path = dir.join("curlforge.sqlite3");
        let secrets = Arc::new(MockSecretBackend::available());
        let storage = SqliteStorage::open_at(&db_path, secrets.clone()).unwrap();

        let mut req_a = RequestTemplate::new(RequestId::new(), "Alpha", "curl 'https://a.test'");
        let mut req_b = RequestTemplate::new(RequestId::new(), "Beta", "curl 'https://b.test'");
        let worker = StorageWorker::spawn(storage);
        worker
            .create_request(req_a.clone())
            .recv()
            .unwrap()
            .unwrap();
        worker
            .create_request(req_b.clone())
            .recv()
            .unwrap()
            .unwrap();

        // Rapid interleaved saves for A and B must never overwrite each other.
        for i in 0..10 {
            req_a.template = format!("curl 'https://a.test/{i}'");
            req_b.template = format!("curl 'https://b.test/{i}'");
            let _ = worker.save_request(RequestSavePayload::from_request(&req_a));
            let _ = worker.save_request(RequestSavePayload::from_request(&req_b));
        }

        let state = WorkspaceState {
            active_request_id: Some(req_b.id.clone()),
            left_panel_open: false,
            right_panel_open: true,
            left_panel_width: 260.0,
            right_panel_width: 340.0,
            response_layout: ResponseLayoutMode::Right,
            editor_split_size: 400.0,
            h_split_size: 620.0,
            appearance: AppearanceSettings {
                mode: AppearanceMode::System,
                light_theme_id: "catppuccin-latte".into(),
                dark_theme_id: "tokyo-night".into(),
                density: InterfaceDensity::Compact,
                editor_font_size: 16.0,
            },
        };
        worker
            .save_workspace_state(state.clone())
            .recv()
            .unwrap()
            .unwrap();
        drop(worker);

        let reopened = SqliteStorage::open_at(&db_path, secrets).unwrap();
        let meta = reopened.load_workspace_metadata().unwrap();
        assert_eq!(meta.workspace_state, state);
        let (la, _) = reopened.load_request(&req_a.id, false).unwrap();
        let (lb, _) = reopened.load_request(&req_b.id, false).unwrap();
        assert_eq!(la.template, "curl 'https://a.test/9'");
        assert_eq!(lb.template, "curl 'https://b.test/9'");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn handles_variable_removal_cleaning_secrets_across_all_profiles() {
        let secrets = Arc::new(MockSecretBackend::available());
        let mut storage = SqliteStorage::open_in_memory(secrets.clone()).unwrap();
        let mut req = RequestTemplate::new(
            RequestId::new(),
            "Cleanup",
            "curl 'https://api.example.com' -H 'X-K: {{k}}'",
        );
        req.define_variable("k", VariableType::Secret, "s1")
            .unwrap();
        let p2 = req.create_profile("Alt").unwrap();
        req.select_profile(&p2).unwrap();
        req.set_variable_value("k", "s2").unwrap();
        storage.create_request(&req).unwrap();
        let sync = storage
            .save_request_payload(&RequestSavePayload::from_request(&req))
            .unwrap();
        apply_secret_sync_to_request(&mut req, &sync);
        assert_eq!(secrets.entry_count(), 2);

        // Remove placeholder first -> variable becomes unused, secrets kept for Redo.
        req.sync_template("curl 'https://api.example.com'".into());
        assert_eq!(req.unused_variables().len(), 1);
        assert_eq!(secrets.entry_count(), 2);

        // Permanent removal deletes values and keyring entries for BOTH profiles.
        let refs = req.remove_unused_variable("k").unwrap();
        assert_eq!(refs.len(), 2);
        let sync2 = storage
            .save_request_payload(&RequestSavePayload::from_request(&req))
            .unwrap();
        assert!(sync2.warnings.is_empty());
        assert_eq!(secrets.entry_count(), 0);
    }

    #[test]
    fn scales_smoothly_for_100_and_1000_synthetic_requests() {
        for count in [100usize, 1000usize] {
            let dir = temp_dir(&format!("scale_{count}"));
            let db_path = dir.join("curlforge.sqlite3");
            let secrets = Arc::new(MockSecretBackend::available());
            let mut storage = SqliteStorage::open_at(&db_path, secrets.clone()).unwrap();

            let mut col_ids: Vec<CollectionId> = Vec::new();
            for c in 0..10 {
                let parent_id = if c > 2 {
                    Some(col_ids[c % 3].clone())
                } else {
                    None
                };
                let col = CollectionMeta {
                    id: CollectionId::new(),
                    parent_id,
                    name: format!("Collection {c}"),
                    sort_order: c as i64,
                    is_expanded: true,
                };
                storage.create_collection(&col).unwrap();
                col_ids.push(col.id);
            }

            let mut last_id = None;
            for i in 0..count {
                let mut req = RequestTemplate::new_in_collection(
                    RequestId::new(),
                    Some(col_ids[i % col_ids.len()].clone()),
                    format!("Synthetic Request {i:04}"),
                    format!("curl 'https://api.example.com/item/{i}' -d 'feed={{{{feed}}}}'"),
                );
                req.define_variable("feed", VariableType::Number, i.to_string())
                    .unwrap();
                let p2 = req.create_profile("Alt").unwrap();
                req.select_profile(&p2).unwrap();
                req.set_variable_value("feed", (i + 10000).to_string())
                    .unwrap();
                storage.create_request(&req).unwrap();
                let _ = storage
                    .save_request_payload(&RequestSavePayload::from_request(&req))
                    .unwrap();
                last_id = Some(req.id);
            }

            let t_meta = Instant::now();
            let meta = storage.load_workspace_metadata().unwrap();
            let meta_ms = t_meta.elapsed().as_secs_f64() * 1000.0;
            assert_eq!(meta.requests.len(), count);

            let t_switch = Instant::now();
            let (loaded, _) = storage
                .load_request(last_id.as_ref().unwrap(), false)
                .unwrap();
            let switch_ms = t_switch.elapsed().as_secs_f64() * 1000.0;
            assert_eq!(loaded.profiles().len(), 2);

            println!("scale={count}: metadata_load={meta_ms:.2}ms request_switch={switch_ms:.2}ms");
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn stale_secret_ack_never_clears_newer_dirty_revision() {
        let mut req = RequestTemplate::new(
            RequestId::new(),
            "RevGuard",
            "curl 'https://example.com' -H 'X-Tok: {{tok}}'",
        );
        req.define_variable("tok", VariableType::Secret, "value_A")
            .unwrap();
        let pid = req.active_profile_id().clone();
        let vid = req.definition("tok").unwrap().id.clone();
        let rev_a = req.profile(&pid).unwrap().dirty_secret_rev(&vid).unwrap();

        // User edits secret to value_B BEFORE save of value_A finishes.
        req.set_variable_value("tok", "value_B").unwrap();
        let rev_b = req.profile(&pid).unwrap().dirty_secret_rev(&vid).unwrap();
        assert!(rev_b > rev_a);

        // Stale ack for value_A arrives.
        let stale_ack = SecretSyncOutcome {
            updated_refs: vec![(pid.clone(), vid.clone(), rev_a, "ref_A".into())],
            ..Default::default()
        };
        apply_secret_sync_to_request(&mut req, &stale_ack);
        assert_eq!(
            req.profile(&pid).unwrap().dirty_secret_rev(&vid),
            Some(rev_b)
        );

        // Now user clears value_B -> rev_c, then sets value_D -> rev_d; stale removal ack for rev_c must not clear rev_d.
        req.set_variable_value("tok", "").unwrap();
        let rev_c = req.profile(&pid).unwrap().dirty_secret_rev(&vid).unwrap();
        req.set_variable_value("tok", "value_D").unwrap();
        let rev_d = req.profile(&pid).unwrap().dirty_secret_rev(&vid).unwrap();
        let stale_remove = SecretSyncOutcome {
            removed_refs: vec![(pid.clone(), vid.clone(), rev_c)],
            ..Default::default()
        };
        apply_secret_sync_to_request(&mut req, &stale_remove);
        assert_eq!(
            req.profile(&pid).unwrap().dirty_secret_rev(&vid),
            Some(rev_d)
        );

        // Ack matching current rev_d clears the dirty flag cleanly.
        let fresh_ack = SecretSyncOutcome {
            updated_refs: vec![(pid.clone(), vid.clone(), rev_d, "ref_D".into())],
            ..Default::default()
        };
        apply_secret_sync_to_request(&mut req, &fresh_ack);
        assert_eq!(req.profile(&pid).unwrap().dirty_secret_rev(&vid), None);
        assert_eq!(
            req.profile(&pid)
                .unwrap()
                .secret_refs
                .get(&vid)
                .map(String::as_str),
            Some("ref_D")
        );
    }

    #[test]
    fn sqlite_failure_compensates_new_keyring_entry_and_preserves_old_secret() {
        let secrets = Arc::new(MockSecretBackend::available());
        let mut storage = SqliteStorage::open_in_memory(secrets.clone()).unwrap();
        let mut req = RequestTemplate::new(
            RequestId::new(),
            "Atomic",
            "curl 'https://example.com' -H 'X-Tok: {{tok}}'",
        );
        req.define_variable("tok", VariableType::Secret, "secret_v1")
            .unwrap();
        storage.create_request(&req).unwrap();
        let sync1 = storage
            .save_request_payload(&RequestSavePayload::from_request(&req))
            .unwrap();
        apply_secret_sync_to_request(&mut req, &sync1);
        assert_eq!(secrets.entry_count(), 1);
        let ref_v1 = req
            .active_profile()
            .secret_refs
            .values()
            .next()
            .unwrap()
            .clone();

        // Update secret to v2, but simulate SQLite tx failure after keyring write.
        req.set_variable_value("tok", "secret_v2").unwrap();
        storage.set_fail_next_save_tx(true);
        let err = storage.save_request_payload(&RequestSavePayload::from_request(&req));
        assert!(err.is_err());
        // New keyring entry must have been rolled back; old secret v1 stays intact.
        assert_eq!(secrets.entry_count(), 1);
        assert_eq!(secrets.peek(&ref_v1).as_deref(), Some("secret_v1"));

        // Retry succeeds without leaking duplicate entries; old ref_v1 is cleaned up after commit.
        let sync2 = storage
            .save_request_payload(&RequestSavePayload::from_request(&req))
            .unwrap();
        apply_secret_sync_to_request(&mut req, &sync2);
        assert_eq!(secrets.entry_count(), 1);
        assert!(secrets.peek(&ref_v1).is_none());
        let ref_v2 = req
            .active_profile()
            .secret_refs
            .values()
            .next()
            .unwrap()
            .clone();
        assert_eq!(secrets.peek(&ref_v2).as_deref(), Some("secret_v2"));

        // Clearing secret when SQLite tx fails must NOT delete secret_v2 from keyring.
        req.set_variable_value("tok", "").unwrap();
        storage.set_fail_next_save_tx(true);
        assert!(
            storage
                .save_request_payload(&RequestSavePayload::from_request(&req))
                .is_err()
        );
        assert_eq!(secrets.entry_count(), 1);
        assert_eq!(secrets.peek(&ref_v2).as_deref(), Some("secret_v2"));
    }

    #[test]
    fn duplicate_request_failure_cleans_up_partial_copy_and_secret() {
        let secrets = Arc::new(MockSecretBackend::available());
        let mut storage = SqliteStorage::open_in_memory(secrets.clone()).unwrap();
        let mut req = RequestTemplate::new(
            RequestId::new(),
            "Orig",
            "curl 'https://example.com' -H 'X-Tok: {{tok}}'",
        );
        req.define_variable("tok", VariableType::Secret, "orig_secret")
            .unwrap();
        storage.create_request(&req).unwrap();
        let sync = storage
            .save_request_payload(&RequestSavePayload::from_request(&req))
            .unwrap();
        apply_secret_sync_to_request(&mut req, &sync);
        assert_eq!(secrets.entry_count(), 1);

        storage.set_fail_next_save_tx(true);
        assert!(
            storage
                .duplicate_request(&req.id, RequestId::new(), "Orig Copy")
                .is_err()
        );
        assert_eq!(storage.load_workspace_metadata().unwrap().requests.len(), 1);
        assert_eq!(secrets.entry_count(), 1);
    }

    #[test]
    fn async_loaded_secret_does_not_overwrite_user_edit() {
        let mut req = RequestTemplate::new(
            RequestId::new(),
            "LoadRace",
            "curl 'https://example.com' -H 'X-Tok: {{tok}}'",
        );
        req.define_variable("tok", VariableType::Secret, "")
            .unwrap();
        let vid = req.definition("tok").unwrap().id.clone();
        let start_rev = req.active_profile().value_rev(&vid);

        // User edits secret while keyring load is still in flight.
        req.set_variable_value("tok", "typed_by_user").unwrap();
        let applied = req.active_profile_mut().apply_loaded_secret(
            vid.clone(),
            "stale_from_keyring".into(),
            start_rev,
        );
        assert!(!applied);
        assert_eq!(req.value("tok").unwrap().as_str(), "typed_by_user");
    }
}
