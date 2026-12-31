//! Выделенный фоновый поток для неблокирующей работы с SQLite и Secret Service.
//!
//! Когда очередь задач пуста, поток спит на `mpsc::Receiver::recv()` и не потребляет CPU.
//! При штатном закрытии окна метод `shutdown()` дожидается завершения всех ожидающих записей.

use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use super::history::{
    CompletedHistoryRun, HistoryCount, HistoryFilter, HistoryRunDetail, HistoryRunMeta,
    HistorySaveResult, HistorySettings, HistoryStorageStats, now_unix_ms,
};
use super::ids::{CollectionId, HistoryRunId, ProfileId, RequestId, VariableId};
use super::request::{CollectionMeta, RequestTemplate, WorkspaceState};
use super::storage::{
    RequestSavePayload, SecretSyncOutcome, SecretWarning, SqliteStorage, StorageError,
};
use super::variable::VariableValue;

type Reply<T> = Sender<Result<T, StorageError>>;
type DeleteCollectionResult = (Vec<RequestId>, Vec<SecretWarning>);
type SaveHistorySettingsResult = (usize, Option<String>, HistoryStorageStats);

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
    ImportRequest {
        req: RequestTemplate,
        reply: Reply<SecretSyncOutcome>,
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
    SaveHistoryRun {
        run: CompletedHistoryRun,
        reply: Reply<HistorySaveResult>,
    },
    ListHistoryRuns {
        request_id: RequestId,
        filter: HistoryFilter,
        profile_filter: Option<ProfileId>,
        limit: usize,
        offset: usize,
        reply: Reply<Vec<HistoryRunMeta>>,
    },
    ListHistoryProfiles {
        request_id: RequestId,
        reply: Reply<Vec<(ProfileId, String)>>,
    },
    LoadHistoryRunDetail {
        run_id: HistoryRunId,
        reply: Reply<HistoryRunDetail>,
    },
    LoadHistoryPair {
        left_id: HistoryRunId,
        right_id: HistoryRunId,
        reply: Reply<(HistoryRunDetail, HistoryRunDetail)>,
    },
    SetHistoryPinned {
        run_id: HistoryRunId,
        pinned: bool,
        reply: Reply<(usize, Option<String>)>,
    },
    DeleteHistoryRun {
        run_id: HistoryRunId,
        reply: Reply<()>,
    },
    ClearRequestHistory {
        request_id: RequestId,
        include_pinned: bool,
        reply: Reply<usize>,
    },
    ClearAllHistory {
        include_pinned: bool,
        reply: Reply<usize>,
    },
    LoadHistorySettings {
        reply: Reply<(HistorySettings, HistoryStorageStats)>,
    },
    SaveHistorySettings {
        settings: HistorySettings,
        reply: Reply<(usize, Option<String>, HistoryStorageStats)>,
    },
    GetRequestHistoryCount {
        request_id: RequestId,
        reply: Reply<HistoryCount>,
    },
    GetCollectionHistoryCount {
        collection_id: CollectionId,
        reply: Reply<HistoryCount>,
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

    /// Атомарно сохраняет импортированный запрос вместе с переменными и секретами в фоновом потоке.
    pub fn import_request(
        &self,
        req: RequestTemplate,
    ) -> Receiver<Result<SecretSyncOutcome, StorageError>> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::ImportRequest { req, reply });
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

    pub fn save_history_run(
        &self,
        run: CompletedHistoryRun,
    ) -> Receiver<Result<HistorySaveResult, StorageError>> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::SaveHistoryRun { run, reply });
        rx
    }

    pub fn list_history_runs(
        &self,
        request_id: RequestId,
        filter: HistoryFilter,
        profile_filter: Option<ProfileId>,
        limit: usize,
        offset: usize,
    ) -> Receiver<Result<Vec<HistoryRunMeta>, StorageError>> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::ListHistoryRuns {
            request_id,
            filter,
            profile_filter,
            limit,
            offset,
            reply,
        });
        rx
    }

    pub fn list_history_profiles(
        &self,
        request_id: RequestId,
    ) -> Receiver<Result<Vec<(ProfileId, String)>, StorageError>> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::ListHistoryProfiles { request_id, reply });
        rx
    }

    pub fn load_history_run_detail(
        &self,
        run_id: HistoryRunId,
    ) -> Receiver<Result<HistoryRunDetail, StorageError>> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::LoadHistoryRunDetail { run_id, reply });
        rx
    }

    pub fn load_history_pair(
        &self,
        left_id: HistoryRunId,
        right_id: HistoryRunId,
    ) -> Receiver<Result<(HistoryRunDetail, HistoryRunDetail), StorageError>> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::LoadHistoryPair {
            left_id,
            right_id,
            reply,
        });
        rx
    }

    pub fn set_history_pinned(
        &self,
        run_id: HistoryRunId,
        pinned: bool,
    ) -> Receiver<Result<(usize, Option<String>), StorageError>> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::SetHistoryPinned {
            run_id,
            pinned,
            reply,
        });
        rx
    }

    pub fn delete_history_run(&self, run_id: HistoryRunId) -> Receiver<Result<(), StorageError>> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::DeleteHistoryRun { run_id, reply });
        rx
    }

    pub fn clear_request_history(
        &self,
        request_id: RequestId,
        include_pinned: bool,
    ) -> Receiver<Result<usize, StorageError>> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::ClearRequestHistory {
            request_id,
            include_pinned,
            reply,
        });
        rx
    }

    pub fn clear_all_history(&self, include_pinned: bool) -> Receiver<Result<usize, StorageError>> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::ClearAllHistory {
            include_pinned,
            reply,
        });
        rx
    }

    pub fn load_history_settings(
        &self,
    ) -> Receiver<Result<(HistorySettings, HistoryStorageStats), StorageError>> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::LoadHistorySettings { reply });
        rx
    }

    pub fn save_history_settings(
        &self,
        settings: HistorySettings,
    ) -> Receiver<Result<SaveHistorySettingsResult, StorageError>> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::SaveHistorySettings { settings, reply });
        rx
    }

    pub fn get_request_history_count(
        &self,
        request_id: RequestId,
    ) -> Receiver<Result<HistoryCount, StorageError>> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::GetRequestHistoryCount { request_id, reply });
        rx
    }

    pub fn get_collection_history_count(
        &self,
        collection_id: CollectionId,
    ) -> Receiver<Result<HistoryCount, StorageError>> {
        let (reply, rx) = mpsc::channel();
        self.send(DbCommand::GetCollectionHistoryCount {
            collection_id,
            reply,
        });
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
            DbCommand::ImportRequest { req, reply } => {
                let _ = reply.send(storage.import_request(&req));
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
            DbCommand::SaveHistoryRun { run, reply } => {
                let _ = reply.send(storage.save_history_run(&run, now_unix_ms()));
            }
            DbCommand::ListHistoryRuns {
                request_id,
                filter,
                profile_filter,
                limit,
                offset,
                reply,
            } => {
                let _ = reply.send(storage.list_history_runs(
                    &request_id,
                    filter,
                    profile_filter.as_ref(),
                    limit,
                    offset,
                ));
            }
            DbCommand::ListHistoryProfiles { request_id, reply } => {
                let _ = reply.send(storage.list_history_profiles(&request_id));
            }
            DbCommand::LoadHistoryRunDetail { run_id, reply } => {
                let _ = reply.send(storage.load_history_run_detail(&run_id));
            }
            DbCommand::LoadHistoryPair {
                left_id,
                right_id,
                reply,
            } => {
                let res = (|| {
                    let left = storage.load_history_run_detail(&left_id)?;
                    let right = storage.load_history_run_detail(&right_id)?;
                    Ok((left, right))
                })();
                let _ = reply.send(res);
            }
            DbCommand::SetHistoryPinned {
                run_id,
                pinned,
                reply,
            } => {
                let _ = reply.send(storage.set_history_pinned(&run_id, pinned, now_unix_ms()));
            }
            DbCommand::DeleteHistoryRun { run_id, reply } => {
                let _ = reply.send(storage.delete_history_run(&run_id));
            }
            DbCommand::ClearRequestHistory {
                request_id,
                include_pinned,
                reply,
            } => {
                let _ = reply.send(storage.clear_request_history(&request_id, include_pinned));
            }
            DbCommand::ClearAllHistory {
                include_pinned,
                reply,
            } => {
                let _ = reply.send(storage.clear_all_history(include_pinned));
            }
            DbCommand::LoadHistorySettings { reply } => {
                let res = (|| {
                    let settings = storage.load_history_settings()?;
                    let stats = storage.history_stats()?;
                    Ok((settings, stats))
                })();
                let _ = reply.send(res);
            }
            DbCommand::SaveHistorySettings { settings, reply } => {
                let res = (|| {
                    let (pruned, warning) =
                        storage.save_history_settings(&settings, now_unix_ms())?;
                    let stats = storage.history_stats()?;
                    Ok((pruned, warning, stats))
                })();
                let _ = reply.send(res);
            }
            DbCommand::GetRequestHistoryCount { request_id, reply } => {
                let _ = reply.send(storage.count_request_history(&request_id));
            }
            DbCommand::GetCollectionHistoryCount {
                collection_id,
                reply,
            } => {
                let _ = reply.send(storage.count_collection_history(&collection_id));
            }
            DbCommand::Shutdown => break,
        }
    }
}
