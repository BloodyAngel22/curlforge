//! Абстракция и реализация безопасного хранения секретов через Secret Service (D-Bus).
//!
//! Значения переменных типа `Secret` никогда не сохраняются в SQLite в открытом виде:
//! в базе хранится только непрозрачный ключ `secret_ref`. При недоступности системного
//! хранилища секреты остаются только в оперативной памяти текущей сессии.

use std::collections::HashMap;
use std::fmt;
#[cfg(test)]
use std::sync::Arc;
use std::sync::Mutex;

/// Атрибут приложения для поиска записей CurlForge в Secret Service.
const APP_ATTRIBUTE_KEY: &str = "application";
const APP_ATTRIBUTE_VALUE: &str = "curlforge";
const REF_ATTRIBUTE_KEY: &str = "secret_ref";
const SECRET_ITEM_LABEL: &str = "CurlForge Secret";

/// Состояние доступности системного защищённого хранилища секретов.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretStoreStatus {
    Available,
    Unavailable(String),
}

impl SecretStoreStatus {
    /// Возвращает `true`, если защищённое хранилище доступно для записи и чтения.
    pub fn is_available(&self) -> bool {
        matches!(self, Self::Available)
    }
}

/// Ошибка операции с защищённым хранилищем. Никогда не содержит значений секретов.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretError {
    Unavailable(String),
    BackendError(String),
}

impl fmt::Display for SecretError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(reason) => write!(f, "System keyring unavailable: {reason}"),
            Self::BackendError(reason) => write!(f, "Keyring error: {reason}"),
        }
    }
}

impl std::error::Error for SecretError {}

/// Интерфейс хранилища секретов. Позволяет подменять системный Secret Service в тестах.
pub trait SecretBackend: Send + Sync {
    /// Проверяет текущую доступность хранилища секретов.
    fn availability(&self) -> SecretStoreStatus;

    /// Читает секрет по ключу `secret_ref`. Возвращает `Ok(None)`, если запись отсутствует.
    fn get_secret(&self, secret_ref: &str) -> Result<Option<String>, SecretError>;

    /// Сохраняет или обновляет секрет по ключу `secret_ref`.
    fn set_secret(&self, secret_ref: &str, value: &str) -> Result<(), SecretError>;

    /// Удаляет запись по ключу `secret_ref`. Отсутствие записи не считается ошибкой.
    fn delete_secret(&self, secret_ref: &str) -> Result<(), SecretError>;
}

/// Реализация поверх системного `org.freedesktop.secrets` (KDE KWallet/ksecretd, GNOME Keyring)
/// с использованием `oo7::dbus::Service`.
pub struct OsSecretBackend {
    /// Кешируем статус первой проверки доступности, чтобы не спамить D-Bus при каждой операции.
    /// При этом при повторных явных попытках записи/чтения сервис переподключается заново.
    cached_status: Mutex<Option<SecretStoreStatus>>,
}

impl Default for OsSecretBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl OsSecretBackend {
    /// Создаёт клиент системного Secret Service.
    pub fn new() -> Self {
        Self {
            cached_status: Mutex::new(None),
        }
    }

    /// Подключается к `org.freedesktop.secrets` и открывает разблокированную коллекцию по умолчанию.
    async fn open_unlocked_collection() -> Result<oo7::dbus::Collection, SecretError> {
        let service = oo7::dbus::Service::new()
            .await
            .map_err(|e| SecretError::Unavailable(format_oo7_error(&e)))?;
        let collection = service
            .default_collection()
            .await
            .map_err(|e| SecretError::Unavailable(format_oo7_error(&e)))?;
        if collection
            .is_locked()
            .await
            .map_err(|e| SecretError::BackendError(format_oo7_error(&e)))?
        {
            collection
                .unlock(None)
                .await
                .map_err(|e| SecretError::Unavailable(format_oo7_error(&e)))?;
        }
        Ok(collection)
    }

    /// Проверяет подключение к `org.freedesktop.secrets` и разблокировку коллекции по умолчанию.
    fn probe_live(&self) -> SecretStoreStatus {
        let status = match futures_lite::future::block_on(Self::open_unlocked_collection()) {
            Ok(_) => SecretStoreStatus::Available,
            Err(SecretError::Unavailable(msg) | SecretError::BackendError(msg)) => {
                SecretStoreStatus::Unavailable(msg)
            }
        };
        self.update_cached_status(status.clone());
        status
    }

    fn update_cached_status(&self, status: SecretStoreStatus) {
        if let Ok(mut guard) = self.cached_status.lock() {
            *guard = Some(status);
        }
    }

    fn record_result<T>(&self, result: &Result<T, SecretError>) {
        match result {
            Ok(_) => self.update_cached_status(SecretStoreStatus::Available),
            Err(SecretError::Unavailable(msg)) => {
                self.update_cached_status(SecretStoreStatus::Unavailable(msg.clone()));
            }
            Err(_) => {}
        }
    }
}

impl SecretBackend for OsSecretBackend {
    fn availability(&self) -> SecretStoreStatus {
        if let Ok(guard) = self.cached_status.lock()
            && let Some(status) = guard.as_ref()
        {
            return status.clone();
        }
        self.probe_live()
    }

    fn get_secret(&self, secret_ref: &str) -> Result<Option<String>, SecretError> {
        let result = futures_lite::future::block_on(async {
            let collection = Self::open_unlocked_collection().await?;
            let attrs = HashMap::from([
                (APP_ATTRIBUTE_KEY, APP_ATTRIBUTE_VALUE),
                (REF_ATTRIBUTE_KEY, secret_ref),
            ]);
            let items = collection
                .search_items(&attrs)
                .await
                .map_err(|e| SecretError::BackendError(format_oo7_error(&e)))?;
            let Some(item) = items.first() else {
                return Ok(None);
            };
            if item
                .is_locked()
                .await
                .map_err(|e| SecretError::BackendError(format_oo7_error(&e)))?
            {
                item.unlock(None)
                    .await
                    .map_err(|e| SecretError::Unavailable(format_oo7_error(&e)))?;
            }
            let secret = item
                .secret()
                .await
                .map_err(|e| SecretError::BackendError(format_oo7_error(&e)))?;
            let text = String::from_utf8(secret.to_vec()).map_err(|_| {
                SecretError::BackendError("Stored secret is not valid UTF-8.".to_string())
            })?;
            Ok(Some(text))
        });
        self.record_result(&result);
        result
    }

    fn set_secret(&self, secret_ref: &str, value: &str) -> Result<(), SecretError> {
        let result = futures_lite::future::block_on(async {
            let collection = Self::open_unlocked_collection().await?;
            let attrs = HashMap::from([
                (APP_ATTRIBUTE_KEY, APP_ATTRIBUTE_VALUE),
                (REF_ATTRIBUTE_KEY, secret_ref),
            ]);
            let secret = oo7::Secret::text(value);
            collection
                .create_item(SECRET_ITEM_LABEL, &attrs, secret, true, None)
                .await
                .map_err(|e| SecretError::BackendError(format_oo7_error(&e)))?;
            Ok(())
        });
        self.record_result(&result);
        result
    }

    fn delete_secret(&self, secret_ref: &str) -> Result<(), SecretError> {
        let result = futures_lite::future::block_on(async {
            let collection = Self::open_unlocked_collection().await?;
            let attrs = HashMap::from([
                (APP_ATTRIBUTE_KEY, APP_ATTRIBUTE_VALUE),
                (REF_ATTRIBUTE_KEY, secret_ref),
            ]);
            let items = collection
                .search_items(&attrs)
                .await
                .map_err(|e| SecretError::BackendError(format_oo7_error(&e)))?;
            for item in items {
                item.delete(None)
                    .await
                    .map_err(|e| SecretError::BackendError(format_oo7_error(&e)))?;
            }
            Ok(())
        });
        self.record_result(&result);
        result
    }
}

/// Возвращает короткое безопасное описание ошибки `oo7` без чувствительных данных.
fn format_oo7_error(err: &oo7::dbus::Error) -> String {
    err.to_string()
}

/// Внутренняя реализация для автоматических тестов, не требующая реального keyring пользователя.
#[cfg(test)]
#[derive(Debug, Default)]
pub struct MockSecretBackend {
    state: Arc<Mutex<MockSecretState>>,
}

#[cfg(test)]
#[derive(Debug, Default)]
struct MockSecretState {
    entries: HashMap<String, String>,
    unavailable_reason: Option<String>,
    fail_writes: bool,
    fail_reads: bool,
    fail_deletes: bool,
}

#[cfg(test)]
impl MockSecretBackend {
    /// Создаёт доступное mock-хранилище в памяти.
    pub fn available() -> Self {
        Self::default()
    }

    /// Создаёт недоступное mock-хранилище (имитация отсутствия Secret Service / KWallet).
    pub fn unavailable(reason: impl Into<String>) -> Self {
        let state = MockSecretState {
            unavailable_reason: Some(reason.into()),
            ..Default::default()
        };
        Self {
            state: Arc::new(Mutex::new(state)),
        }
    }

    /// Включает или отключает режим недоступности.
    #[cfg(test)]
    pub fn set_unavailable(&self, reason: Option<String>) {
        self.state.lock().unwrap().unavailable_reason = reason;
    }

    /// Включает или отключает ошибки записи.
    #[cfg(test)]
    pub fn set_fail_writes(&self, fail: bool) {
        self.state.lock().unwrap().fail_writes = fail;
    }

    /// Включает или отключает ошибки чтения.
    #[cfg(test)]
    pub fn set_fail_reads(&self, fail: bool) {
        self.state.lock().unwrap().fail_reads = fail;
    }

    /// Включает или отключает ошибки удаления.
    #[cfg(test)]
    pub fn set_fail_deletes(&self, fail: bool) {
        self.state.lock().unwrap().fail_deletes = fail;
    }

    /// Возвращает текущее число сохранённых записей (для проверок очистки в тестах).
    #[cfg(test)]
    pub fn entry_count(&self) -> usize {
        self.state.lock().unwrap().entries.len()
    }

    /// Возвращает копию значения по ключу для проверок в тестах.
    #[cfg(test)]
    pub fn peek(&self, secret_ref: &str) -> Option<String> {
        self.state.lock().unwrap().entries.get(secret_ref).cloned()
    }
}

#[cfg(test)]
impl SecretBackend for MockSecretBackend {
    fn availability(&self) -> SecretStoreStatus {
        let guard = self.state.lock().unwrap();
        match &guard.unavailable_reason {
            None => SecretStoreStatus::Available,
            Some(reason) => SecretStoreStatus::Unavailable(reason.clone()),
        }
    }

    fn get_secret(&self, secret_ref: &str) -> Result<Option<String>, SecretError> {
        let guard = self.state.lock().unwrap();
        if let Some(reason) = &guard.unavailable_reason {
            return Err(SecretError::Unavailable(reason.clone()));
        }
        if guard.fail_reads {
            return Err(SecretError::BackendError("Simulated read failure".into()));
        }
        Ok(guard.entries.get(secret_ref).cloned())
    }

    fn set_secret(&self, secret_ref: &str, value: &str) -> Result<(), SecretError> {
        let mut guard = self.state.lock().unwrap();
        if let Some(reason) = &guard.unavailable_reason {
            return Err(SecretError::Unavailable(reason.clone()));
        }
        if guard.fail_writes {
            return Err(SecretError::BackendError("Simulated write failure".into()));
        }
        guard
            .entries
            .insert(secret_ref.to_string(), value.to_string());
        Ok(())
    }

    fn delete_secret(&self, secret_ref: &str) -> Result<(), SecretError> {
        let mut guard = self.state.lock().unwrap();
        if let Some(reason) = &guard.unavailable_reason {
            return Err(SecretError::Unavailable(reason.clone()));
        }
        if guard.fail_deletes {
            return Err(SecretError::BackendError("Simulated delete failure".into()));
        }
        guard.entries.remove(secret_ref);
        Ok(())
    }
}
