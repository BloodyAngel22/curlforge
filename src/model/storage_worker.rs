//! Выделенный фоновый поток для неблокирующей работы с SQLite и Secret Service.
//!
//! Когда очередь задач пуста, поток спит на `mpsc::Receiver::recv()` и не потребляет CPU.
//! При штатном закрытии окна метод `shutdown()` дожидается завершения всех ожидающих записей.

use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use super::ids::{CollectionId, RequestId, VariableId};
use super::request::{CollectionMeta, RequestTemplate, WorkspaceState};
use super::storage::{
    RequestSavePayload, SecretSyncOutcome, SecretWarning, SqliteStorage, StorageError,
};
use super::variable::VariableValue;

type Reply<T> = Sender<Result<T, StorageError>>;
type DeleteCollectionResult = (Vec<RequestId>, Vec<SecretWarning>);

enum DbCommand {
    LoadRequest {
        id: RequestId,
        reply: Reply<(RequestTemplate, Vec<SecretWarning>)>,
    },
    LoadProfileSecrets {
        refs: BTreeMap<VariableId, String>,
        reply: Sender<(
            BTreeMap<VariableId, VariableValue>,
            Vec<SecretWarning>,
            bool,
        )>,
    },
    SaveRequest {
        payload: RequestSavePayload,
        reply: Reply<SecretSyncOutcome>,
    },
    SaveWorkspaceState {
        state: WorkspaceState,
        reply: Reply<()>,
    },
    CreateRequest {
        req: RequestTemplate,
        reply: Reply<()>,
    },
    RenameRequest {
        id: RequestId,
        name: String,
        reply: Reply<()>,
    },
    MoveRequest {
        id: RequestId,
        collection_id: Option<CollectionId>,
        reply: Reply<()>,
    },
    DuplicateRequest {
        source_id: RequestId,
        new_id: RequestId,
        new_name: String,
        reply: Reply<(RequestTemplate, SecretSyncOutcome)>,
    },
    DeleteRequest {
        id: RequestId,
        reply: Reply<Vec<SecretWarning>>,
    },
    CreateCollection {
        col: CollectionMeta,
        reply: Reply<()>,
    },
    RenameCollection {
        id: CollectionId,
        name: String,
        reply: Reply<()>,
    },
    SetCollectionExpanded {
        id: CollectionId,
        expanded: bool,
        reply: Reply<()>,
    },
    MoveCollection {
        id: CollectionId,
        new_parent: Option<CollectionId>,
        reply: Reply<()>,
    },
    DeleteCollection {
        id: CollectionId,
        reply: Reply<(Vec<RequestId>, Vec<SecretWarning>)>,
    },
    Shutdown,
}

/// Потокобезопасный клиент фонового потока хранилища.
pub struct StorageWorker {
    tx: Option<Sender<DbCommand>>,
    handle: Option<JoinHandle<()>>,
}

impl StorageWorker {
    /// Запускает фоновый поток, владеющий открытым `SqliteStorage`.
    pub fn spawn(storage: SqliteStorage) -> Self {
        let (tx, rx) = mpsc::channel();
        let handle = thread::Builder::new()
            .name("curlforge-storage".into())
            .spawn(move || worker_loop(storage, rx))
            .expect("failed to spawn storage worker thread");
        Self {
            tx: Some(tx),
            handle: Some(handle),
        }
    }

    fn send(&self, cmd: DbCommand) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(cmd);
        }
    }

    pub fn load_request(
        &self,
        id: RequestId,
    ) -> Receiver<Result<(RequestTemplate, Vec<SecretWarning>), StorageError>> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::LoadRequest { id, reply });
        rx
    }

    pub fn load_profile_secrets(
        &self,
        refs: BTreeMap<VariableId, String>,
    ) -> Receiver<(
        BTreeMap<VariableId, VariableValue>,
        Vec<SecretWarning>,
        bool,
    )> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::LoadProfileSecrets { refs, reply });
        rx
    }

    pub fn save_request(
        &self,
        payload: RequestSavePayload,
    ) -> Receiver<Result<SecretSyncOutcome, StorageError>> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::SaveRequest { payload, reply });
        rx
    }

    pub fn save_workspace_state(
        &self,
        state: WorkspaceState,
    ) -> Receiver<Result<(), StorageError>> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::SaveWorkspaceState { state, reply });
        rx
    }

    pub fn create_request(&self, req: RequestTemplate) -> Receiver<Result<(), StorageError>> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::CreateRequest { req, reply });
        rx
    }

    pub fn rename_request(
        &self,
        id: RequestId,
        name: String,
    ) -> Receiver<Result<(), StorageError>> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::RenameRequest { id, name, reply });
        rx
    }

    pub fn move_request(
        &self,
        id: RequestId,
        collection_id: Option<CollectionId>,
    ) -> Receiver<Result<(), StorageError>> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::MoveRequest {
            id,
            collection_id,
            reply,
        });
        rx
    }

    pub fn duplicate_request(
        &self,
        source_id: RequestId,
        new_id: RequestId,
        new_name: String,
    ) -> Receiver<Result<(RequestTemplate, SecretSyncOutcome), StorageError>> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::DuplicateRequest {
            source_id,
            new_id,
            new_name,
            reply,
        });
        rx
    }

    pub fn delete_request(
        &self,
        id: RequestId,
    ) -> Receiver<Result<Vec<SecretWarning>, StorageError>> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::DeleteRequest { id, reply });
        rx
    }

    pub fn create_collection(&self, col: CollectionMeta) -> Receiver<Result<(), StorageError>> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::CreateCollection { col, reply });
        rx
    }

    pub fn rename_collection(
        &self,
        id: CollectionId,
        name: String,
    ) -> Receiver<Result<(), StorageError>> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::RenameCollection { id, name, reply });
        rx
    }

    pub fn set_collection_expanded(&self, id: CollectionId, expanded: bool) {
        let (reply, _) = mpsc::channel();
        self.send(DbCommand::SetCollectionExpanded {
            id,
            expanded,
            reply,
        });
    }

    pub fn move_collection(
        &self,
        id: CollectionId,
        new_parent: Option<CollectionId>,
    ) -> Receiver<Result<(), StorageError>> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::MoveCollection {
            id,
            new_parent,
            reply,
        });
        rx
    }

    pub fn delete_collection(
        &self,
        id: CollectionId,
    ) -> Receiver<Result<DeleteCollectionResult, StorageError>> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::DeleteCollection { id, reply });
        rx
    }

    /// Синхронно дожидается завершения всех поставленных в очередь операций и останавливает поток.
    pub fn shutdown(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(DbCommand::Shutdown);
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for StorageWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn worker_loop(mut storage: SqliteStorage, rx: Receiver<DbCommand>) {
    while let Ok(cmd) = rx.recv() {
        match cmd {
            DbCommand::LoadRequest { id, reply } => {
                let _ = reply.send(storage.load_request(&id, false));
            }
            DbCommand::LoadProfileSecrets { refs, reply } => {
                let _ = reply.send(storage.load_secrets_for_refs(&refs));
            }
            DbCommand::SaveRequest { payload, reply } => {
                let _ = reply.send(storage.save_request_payload(&payload));
            }
            DbCommand::SaveWorkspaceState { state, reply } => {
                let _ = reply.send(storage.save_workspace_state(&state));
            }
            DbCommand::CreateRequest { req, reply } => {
                let _ = reply.send(storage.create_request(&req));
            }
            DbCommand::RenameRequest { id, name, reply } => {
                let _ = reply.send(storage.rename_request(&id, &name));
            }
            DbCommand::MoveRequest {
                id,
                collection_id,
                reply,
            } => {
                let _ = reply.send(storage.move_request(&id, collection_id.as_ref()));
            }
            DbCommand::DuplicateRequest {
                source_id,
                new_id,
                new_name,
                reply,
            } => {
                let _ = reply.send(storage.duplicate_request(&source_id, new_id, &new_name));
            }
            DbCommand::DeleteRequest { id, reply } => {
                let _ = reply.send(storage.delete_request(&id));
            }
            DbCommand::CreateCollection { col, reply } => {
                let _ = reply.send(storage.create_collection(&col));
            }
            DbCommand::RenameCollection { id, name, reply } => {
                let _ = reply.send(storage.rename_collection(&id, &name));
            }
            DbCommand::SetCollectionExpanded {
                id,
                expanded,
                reply,
            } => {
                let _ = reply.send(storage.set_collection_expanded(&id, expanded));
            }
            DbCommand::MoveCollection {
                id,
                new_parent,
                reply,
            } => {
                let _ = reply.send(storage.move_collection(&id, new_parent.as_ref()));
            }
            DbCommand::DeleteCollection { id, reply } => {
                let _ = reply.send(storage.delete_collection(&id));
            }
            DbCommand::Shutdown => break,
        }
    }
}
