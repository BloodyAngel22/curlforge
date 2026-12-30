//! Стабильные строковые идентификаторы (UUID v4) для сущностей CurlForge.
//!
//! Идентификаторы не зависят от названий коллекций, запросов, переменных и профилей
//! и сохраняются между перезапусками приложения.

use std::fmt;

use uuid::Uuid;

macro_rules! define_id {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(pub String);

        impl $name {
            /// Создаёт новый уникальный идентификатор (UUID v4).
            pub fn new() -> Self {
                Self(Uuid::new_v4().to_string())
            }

            /// Оборачивает существующую строку идентификатора (например, прочитанную из SQLite).
            pub fn from_raw(value: impl Into<String>) -> Self {
                Self(value.into())
            }

            /// Возвращает строковое представление идентификатора.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

define_id!(CollectionId, "Стабильный идентификатор коллекции.");
define_id!(RequestId, "Стабильный идентификатор запроса.");
define_id!(
    VariableId,
    "Стабильный идентификатор определения переменной."
);
define_id!(ProfileId, "Стабильный идентификатор профиля переменных.");
define_id!(
    HistoryRunId,
    "Стабильный идентификатор записи истории выполнения."
);

/// Генерирует новый уникальный ключ записи в системном защищённом хранилище.
pub fn new_secret_ref() -> String {
    format!("curlforge:secret:{}", Uuid::new_v4())
}
