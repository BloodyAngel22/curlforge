//! SQLite- и файловые операции для постоянной истории выполнения HTTP-запросов.
//!
//! Метаданные хранятся в таблице `execution_history`, а исходные байты тел ответов —
//! в отдельных файлах `<data_dir>/history/<run_id>.body` с правами `0600`.
//! Это сохраняет базу SQLite компактной, позволяет лениво загружать только выбранный ответ
//! (или пару для сравнения) и безопасно очищать старые записи без фрагментации БД.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};

use super::history::{
    CompletedHistoryRun, HistoryCount, HistoryFilter, HistoryOutcome, HistoryRunDetail,
    HistoryRunMeta, HistorySaveResult, HistorySettings, HistoryStorageStats,
    HistoryVariableSnapshot, StoredHeader,
};
use super::ids::{CollectionId, HistoryRunId, ProfileId, RequestId};
use super::response::ResponseHeader;
use super::storage::{SqliteStorage, StorageError, ensure_private_dir, ensure_private_file};

const MS_PER_DAY: i64 = 86_400_000;

/// Результат предварительного планирования очистки перед вставкой нового выполнения.
enum SavePrunePlan {
    Proceed(Vec<(String, Option<String>)>),
    CannotFit { reason: String },
}

/// Вспомогательная строка для чтения метаданных записи из SQLite.
struct RawHistoryMetaRow {
    id: String,
    request_id: String,
    profile_id: String,
    request_name: String,
    profile_name: String,
    started_at_ms: i64,
    finished_at_ms: i64,
    outcome: String,
    status_code: Option<i64>,
    status_text: Option<String>,
    duration_ms: i64,
    response_size: i64,
    stored_body_size: i64,
    body_rel_path: Option<String>,
    pinned: i64,
    error_message: Option<String>,
}

impl RawHistoryMetaRow {
    fn into_meta(self) -> Result<HistoryRunMeta, StorageError> {
        let outcome = HistoryOutcome::from_db_str(&self.outcome).ok_or_else(|| {
            StorageError::InvalidData(format!("Unknown history outcome '{}'", self.outcome))
        })?;
        Ok(HistoryRunMeta {
            id: HistoryRunId::from_raw(self.id),
            request_id: RequestId::from_raw(self.request_id),
            profile_id: ProfileId::from_raw(self.profile_id),
            request_name: self.request_name,
            profile_name: self.profile_name,
            started_at_ms: self.started_at_ms,
            finished_at_ms: self.finished_at_ms,
            outcome,
            status_code: self.status_code.map(|c| c as u16),
            status_text: self.status_text,
            duration_ms: self.duration_ms.max(0) as u64,
            response_size: self.response_size.max(0) as u64,
            stored_body_size: self.stored_body_size.max(0) as u64,
            has_body: self.body_rel_path.is_some(),
            pinned: self.pinned != 0,
            error_message: self.error_message,
        })
    }
}

impl SqliteStorage {
    /// Загружает сохранённые настройки истории и лимитов.
    pub fn load_history_settings(&self) -> Result<HistorySettings, StorageError> {
        let row = self
            .conn
            .query_row(
                "SELECT enabled, save_bodies, max_age_days, max_runs_per_request, max_total_bytes
                 FROM history_settings
                 WHERE id = 1",
                [],
                |r| {
                    Ok(HistorySettings {
                        enabled: r.get::<_, i64>(0)? != 0,
                        save_bodies: r.get::<_, i64>(1)? != 0,
                        max_age_days: r.get::<_, Option<i64>>(2)?.map(|v| v.max(1) as u32),
                        max_runs_per_request: r.get::<_, Option<i64>>(3)?.map(|v| v.max(1) as u32),
                        max_total_bytes: r.get::<_, Option<i64>>(4)?.map(|v| v.max(1) as u64),
                    })
                },
            )
            .optional()?;
        Ok(row.unwrap_or_default())
    }

    /// Сохраняет настройки истории и сразу применяет обновлённые лимиты очистки.
    pub fn save_history_settings(
        &mut self,
        settings: &HistorySettings,
        now_ms: i64,
    ) -> Result<(usize, Option<String>), StorageError> {
        self.conn.execute(
            "INSERT INTO history_settings (
                id, enabled, save_bodies, max_age_days, max_runs_per_request, max_total_bytes
            ) VALUES (1, ?1, ?2, ?3, ?4, ?5)
            ON CONFLICT(id) DO UPDATE SET
                enabled              = excluded.enabled,
                save_bodies          = excluded.save_bodies,
                max_age_days         = excluded.max_age_days,
                max_runs_per_request = excluded.max_runs_per_request,
                max_total_bytes      = excluded.max_total_bytes",
            params![
                i64::from(settings.enabled),
                i64::from(settings.save_bodies),
                settings.max_age_days.map(i64::from),
                settings.max_runs_per_request.map(i64::from),
                settings.max_total_bytes.map(|v| v as i64),
            ],
        )?;
        self.prune_history(now_ms)
    }

    /// Возвращает сводку по количеству и логическому объёму истории.
    pub fn history_stats(&self) -> Result<HistoryStorageStats, StorageError> {
        let (total_runs, pinned_runs, logical_bytes): (i64, i64, i64) = self.conn.query_row(
            "SELECT COUNT(*),
                    COALESCE(SUM(CASE WHEN pinned != 0 THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(stored_body_size + metadata_bytes), 0)
             FROM execution_history",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        Ok(HistoryStorageStats {
            total_runs: total_runs.max(0) as u64,
            pinned_runs: pinned_runs.max(0) as u64,
            logical_bytes: logical_bytes.max(0) as u64,
        })
    }

    /// Подсчитывает количество записей истории (всего и закреплённых) для одного запроса.
    pub fn count_request_history(
        &self,
        request_id: &RequestId,
    ) -> Result<HistoryCount, StorageError> {
        let (total, pinned): (i64, i64) = self.conn.query_row(
            "SELECT COUNT(*),
                    COALESCE(SUM(CASE WHEN pinned != 0 THEN 1 ELSE 0 END), 0)
             FROM execution_history
             WHERE request_id = ?1",
            params![request_id.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(HistoryCount {
            total: total.max(0) as u64,
            pinned: pinned.max(0) as u64,
        })
    }

    /// Подсчитывает количество записей истории для коллекции и всех её подколлекций.
    pub fn count_collection_history(
        &self,
        collection_id: &CollectionId,
    ) -> Result<HistoryCount, StorageError> {
        let (total, pinned): (i64, i64) = self.conn.query_row(
            "WITH RECURSIVE sub(id) AS (
                 SELECT id FROM collections WHERE id = ?1
                 UNION ALL
                 SELECT c.id FROM collections c JOIN sub ON c.parent_id = sub.id
             )
             SELECT COUNT(*),
                    COALESCE(SUM(CASE WHEN h.pinned != 0 THEN 1 ELSE 0 END), 0)
             FROM execution_history h
             JOIN requests r ON r.id = h.request_id
             WHERE r.collection_id IN (SELECT id FROM sub)",
            params![collection_id.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(HistoryCount {
            total: total.max(0) as u64,
            pinned: pinned.max(0) as u64,
        })
    }

    /// Сохраняет снимок выполнения с учётом настроек приватности и лимитов хранилища.
    ///
    /// Гарантии согласованности:
    /// - значения `Secret` принудительно очищаются перед сериализацией;
    /// - тело ответа пишется атомарно через временный файл и `rename`;
    /// - при ошибке SQLite новый файл тела удаляется компенсирующим действием;
    /// - если запрос был удалён во время выполнения, запись пропускается без ошибки.
    pub fn save_history_run(
        &mut self,
        run: &CompletedHistoryRun,
        now_ms: i64,
    ) -> Result<HistorySaveResult, StorageError> {
        let settings = self.load_history_settings()?;
        if !settings.enabled {
            return Ok(HistorySaveResult {
                saved: false,
                skipped_reason: Some("History recording is disabled in settings.".to_string()),
                ..Default::default()
            });
        }

        let request_exists: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM requests WHERE id = ?1)",
            params![run.snapshot.request_id.as_str()],
            |r| r.get(0),
        )?;
        if !request_exists {
            return Ok(HistorySaveResult {
                saved: false,
                skipped_reason: Some("Request was deleted before history was saved.".to_string()),
                ..Default::default()
            });
        }

        // Дополнительная защита: никогда не записываем значения Secret в JSON-снимок.
        let safe_vars: Vec<HistoryVariableSnapshot> = run
            .snapshot
            .variables
            .iter()
            .map(|v| {
                if v.is_secret() {
                    HistoryVariableSnapshot {
                        id: v.id.clone(),
                        name: v.name.clone(),
                        var_type: v.var_type.clone(),
                        value: None,
                        secret_omitted: true,
                    }
                } else {
                    v.clone()
                }
            })
            .collect();
        let variables_json = serde_json::to_string(&safe_vars)
            .map_err(|e| StorageError::InvalidData(e.to_string()))?;
        let stored_headers: Vec<StoredHeader> = run
            .headers
            .iter()
            .map(|h| StoredHeader {
                name: h.name.clone(),
                value: h.value.clone(),
            })
            .collect();
        let headers_json = serde_json::to_string(&stored_headers)
            .map_err(|e| StorageError::InvalidData(e.to_string()))?;
        let diagnostics_json = serde_json::to_string(&run.diagnostics)
            .map_err(|e| StorageError::InvalidData(e.to_string()))?;

        let body_slice = if settings.save_bodies {
            run.body.as_deref()
        } else {
            None
        };
        let stored_body_size = body_slice.map_or(0, |b| b.len() as u64);
        let metadata_bytes = (run.snapshot.template.len()
            + variables_json.len()
            + headers_json.len()
            + diagnostics_json.len()
            + run.snapshot.request_name.len()
            + run.snapshot.profile_name.len()
            + run.error_message.as_deref().map_or(0, str::len)) as u64;
        let entry_bytes = stored_body_size.saturating_add(metadata_bytes);

        // Этап 1: планируем очистки БЕЗ удаления чего-либо на диске или в SQLite.
        let plan =
            self.plan_prune_for_save(&settings, &run.snapshot.request_id, entry_bytes, now_ms)?;
        let planned_deletes = match plan {
            SavePrunePlan::Proceed(rows) => rows,
            SavePrunePlan::CannotFit { reason } => {
                return Ok(HistorySaveResult {
                    saved: false,
                    run_id: None,
                    skipped_reason: Some(reason.clone()),
                    pruned_count: 0,
                    warning: Some(reason),
                });
            }
        };

        // Этап 2: атомарная запись тела НОВОГО ответа (до любых изменений старых записей).
        let (body_rel_path, written_file): (Option<String>, Option<PathBuf>) =
            if let (Some(bytes), Some(dir)) = (body_slice, &self.history_dir) {
                #[cfg(test)]
                if self.fail_next_body_write {
                    self.fail_next_body_write = false;
                    return Err(StorageError::Io(
                        "Simulated response body write failure".into(),
                    ));
                }
                let rel = format!("{}.body", run.id.as_str());
                let path = write_body_file_atomic(dir, &rel, bytes)?;
                (Some(rel), Some(path))
            } else {
                (None, None)
            };

        // Этап 3: одна атомарная SQLite-транзакция удаляет запланированные старые строки
        // и вставляет новую запись. Файлы старых ответов удаляются ТОЛЬКО после commit.
        let tx_res: Result<usize, StorageError> = (|| {
            #[cfg(test)]
            if self.fail_next_history_tx {
                self.fail_next_history_tx = false;
                return Err(StorageError::Io(
                    "Simulated history SQLite transaction failure".into(),
                ));
            }
            let tx = self.conn.transaction()?;
            let mut deleted_count = 0usize;
            for (old_id, _) in &planned_deletes {
                deleted_count += tx.execute(
                    "DELETE FROM execution_history WHERE id = ?1",
                    params![old_id],
                )?;
            }
            tx.execute(
                "INSERT INTO execution_history (
                    id, request_id, profile_id, request_name, profile_name,
                    started_at_ms, finished_at_ms, template, variables_json,
                    outcome, status_code, status_text, duration_ms,
                    response_size, stored_body_size, metadata_bytes,
                    headers_json, content_type, final_url, num_redirects,
                    curl_exit_code, error_message, diagnostics_json,
                    body_rel_path, pinned
                ) VALUES (
                    ?1, ?2, ?3, ?4, ?5,
                    ?6, ?7, ?8, ?9,
                    ?10, ?11, ?12, ?13,
                    ?14, ?15, ?16,
                    ?17, ?18, ?19, ?20,
                    ?21, ?22, ?23,
                    ?24, ?25
                )",
                params![
                    run.id.as_str(),
                    run.snapshot.request_id.as_str(),
                    run.snapshot.profile_id.as_str(),
                    run.snapshot.request_name,
                    run.snapshot.profile_name,
                    run.snapshot.started_at_ms,
                    run.finished_at_ms,
                    run.snapshot.template,
                    variables_json,
                    run.outcome.as_db_str(),
                    run.status_code.map(i64::from),
                    run.status_text,
                    run.duration_ms as i64,
                    run.response_size as i64,
                    stored_body_size as i64,
                    metadata_bytes as i64,
                    headers_json,
                    run.content_type,
                    run.final_url,
                    i64::from(run.num_redirects),
                    run.curl_exit_code.map(i64::from),
                    run.error_message,
                    diagnostics_json,
                    body_rel_path,
                    i64::from(run.pinned),
                ],
            )?;
            tx.commit()?;
            Ok(deleted_count)
        })();

        let pruned_count = match tx_res {
            Ok(count) => count,
            Err(err) => {
                // Компенсация: удаляем только НОВЫЙ файл тела; старые записи и файлы нетронуты.
                if let Some(path) = written_file {
                    let _ = fs::remove_file(path);
                }
                return Err(err);
            }
        };

        // Удаляем файлы старых записей ТОЛЬКО после успешного коммита SQLite.
        let old_files: Vec<String> = planned_deletes
            .into_iter()
            .filter_map(|(_, rel)| rel)
            .collect();
        self.remove_history_body_files(&old_files);

        Ok(HistorySaveResult {
            saved: true,
            run_id: Some(run.id.clone()),
            skipped_reason: None,
            pruned_count,
            warning: None,
        })
    }

    /// Возвращает список метаданных истории для запроса (новые сверху), без загрузки тел с диска.
    pub fn list_history_runs(
        &self,
        request_id: &RequestId,
        filter: HistoryFilter,
        profile_filter: Option<&ProfileId>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<HistoryRunMeta>, StorageError> {
        let mut sql = String::from(
            "SELECT id, request_id, profile_id, request_name, profile_name,
                    started_at_ms, finished_at_ms, outcome, status_code, status_text,
                    duration_ms, response_size, stored_body_size, body_rel_path,
                    pinned, error_message
             FROM execution_history
             WHERE request_id = ?1",
        );
        match filter {
            HistoryFilter::All => {}
            HistoryFilter::Success => sql.push_str(" AND outcome = 'success'"),
            HistoryFilter::Errors => sql.push_str(" AND outcome != 'success'"),
            HistoryFilter::Pinned => sql.push_str(" AND pinned != 0"),
        }
        if profile_filter.is_some() {
            sql.push_str(
                " AND profile_id = ?2 ORDER BY started_at_ms DESC, id DESC LIMIT ?3 OFFSET ?4",
            );
        } else {
            sql.push_str(" ORDER BY started_at_ms DESC, id DESC LIMIT ?2 OFFSET ?3");
        }

        let map_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<RawHistoryMetaRow> {
            Ok(RawHistoryMetaRow {
                id: r.get(0)?,
                request_id: r.get(1)?,
                profile_id: r.get(2)?,
                request_name: r.get(3)?,
                profile_name: r.get(4)?,
                started_at_ms: r.get(5)?,
                finished_at_ms: r.get(6)?,
                outcome: r.get(7)?,
                status_code: r.get(8)?,
                status_text: r.get(9)?,
                duration_ms: r.get(10)?,
                response_size: r.get(11)?,
                stored_body_size: r.get(12)?,
                body_rel_path: r.get(13)?,
                pinned: r.get(14)?,
                error_message: r.get(15)?,
            })
        };

        let mut stmt = self.conn.prepare(&sql)?;
        let raw_rows: Vec<RawHistoryMetaRow> = if let Some(pid) = profile_filter {
            stmt.query_map(
                params![
                    request_id.as_str(),
                    pid.as_str(),
                    limit as i64,
                    offset as i64
                ],
                map_row,
            )?
            .collect::<Result<Vec<_>, _>>()?
        } else {
            stmt.query_map(
                params![request_id.as_str(), limit as i64, offset as i64],
                map_row,
            )?
            .collect::<Result<Vec<_>, _>>()?
        };

        raw_rows
            .into_iter()
            .map(RawHistoryMetaRow::into_meta)
            .collect()
    }

    /// Возвращает уникальные профили, встречающиеся в истории конкретного запроса.
    pub fn list_history_profiles(
        &self,
        request_id: &RequestId,
    ) -> Result<Vec<(ProfileId, String)>, StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT profile_id, MAX(profile_name)
             FROM execution_history
             WHERE request_id = ?1
             GROUP BY profile_id
             ORDER BY MAX(started_at_ms) DESC",
        )?;
        let rows = stmt
            .query_map(params![request_id.as_str()], |r| {
                Ok((
                    ProfileId::from_raw(r.get::<_, String>(0)?),
                    r.get::<_, String>(1)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Загружает полную запись истории вместе с телом ответа с диска (лениво, по требованию).
    pub fn load_history_run_detail(
        &self,
        run_id: &HistoryRunId,
    ) -> Result<HistoryRunDetail, StorageError> {
        let row = self
            .conn
            .query_row(
                "SELECT id, request_id, profile_id, request_name, profile_name,
                        started_at_ms, finished_at_ms, outcome, status_code, status_text,
                        duration_ms, response_size, stored_body_size, body_rel_path,
                        pinned, error_message,
                        template, variables_json, headers_json, content_type,
                        final_url, num_redirects, curl_exit_code, diagnostics_json
                 FROM execution_history
                 WHERE id = ?1",
                params![run_id.as_str()],
                |r| {
                    Ok((
                        RawHistoryMetaRow {
                            id: r.get(0)?,
                            request_id: r.get(1)?,
                            profile_id: r.get(2)?,
                            request_name: r.get(3)?,
                            profile_name: r.get(4)?,
                            started_at_ms: r.get(5)?,
                            finished_at_ms: r.get(6)?,
                            outcome: r.get(7)?,
                            status_code: r.get(8)?,
                            status_text: r.get(9)?,
                            duration_ms: r.get(10)?,
                            response_size: r.get(11)?,
                            stored_body_size: r.get(12)?,
                            body_rel_path: r.get(13)?,
                            pinned: r.get(14)?,
                            error_message: r.get(15)?,
                        },
                        r.get::<_, String>(16)?,
                        r.get::<_, String>(17)?,
                        r.get::<_, String>(18)?,
                        r.get::<_, Option<String>>(19)?,
                        r.get::<_, Option<String>>(20)?,
                        r.get::<_, i64>(21)?,
                        r.get::<_, Option<i64>>(22)?,
                        r.get::<_, String>(23)?,
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| StorageError::NotFound(format!("history run {}", run_id.0)))?;

        let (
            raw_meta,
            template,
            variables_json,
            headers_json,
            content_type,
            final_url,
            num_redirects,
            curl_exit_code,
            diagnostics_json,
        ) = row;
        let rel_path = raw_meta.body_rel_path.clone();
        let meta = raw_meta.into_meta()?;

        let variables: Vec<HistoryVariableSnapshot> = serde_json::from_str(&variables_json)
            .map_err(|e| StorageError::InvalidData(format!("Invalid variables_json: {e}")))?;
        let stored_headers: Vec<StoredHeader> = serde_json::from_str(&headers_json)
            .map_err(|e| StorageError::InvalidData(format!("Invalid headers_json: {e}")))?;
        let headers: Vec<ResponseHeader> = stored_headers
            .into_iter()
            .map(|h| ResponseHeader {
                name: h.name,
                value: h.value,
            })
            .collect();
        let diagnostics: Vec<String> = serde_json::from_str(&diagnostics_json)
            .map_err(|e| StorageError::InvalidData(format!("Invalid diagnostics_json: {e}")))?;

        let (body, body_missing) = match (rel_path.as_deref(), &self.history_dir) {
            (Some(rel), Some(dir)) => match read_body_file_safe(dir, rel) {
                Ok(bytes) => (Some(bytes), false),
                Err(_) => (None, true),
            },
            (Some(_), None) => (None, true),
            (None, _) => (None, false),
        };

        Ok(HistoryRunDetail {
            meta,
            template,
            variables,
            headers,
            content_type,
            final_url,
            num_redirects: num_redirects.max(0) as u32,
            curl_exit_code: curl_exit_code.map(|c| c as i32),
            diagnostics,
            body,
            body_missing,
        })
    }

    /// Закрепляет или открепляет выполнение. При снятии закрепления сразу проверяет лимиты очистки.
    pub fn set_history_pinned(
        &mut self,
        run_id: &HistoryRunId,
        pinned: bool,
        now_ms: i64,
    ) -> Result<(usize, Option<String>), StorageError> {
        let updated = self.conn.execute(
            "UPDATE execution_history SET pinned = ?1 WHERE id = ?2",
            params![i64::from(pinned), run_id.as_str()],
        )?;
        if updated == 0 {
            return Err(StorageError::NotFound(format!("history run {}", run_id.0)));
        }
        if !pinned {
            return self.prune_history(now_ms);
        }
        Ok((0, None))
    }

    /// Удаляет одну запись истории и её файл тела (после коммита транзакции).
    pub fn delete_history_run(&mut self, run_id: &HistoryRunId) -> Result<(), StorageError> {
        let rel_path: Option<String> = self
            .conn
            .query_row(
                "SELECT body_rel_path FROM execution_history WHERE id = ?1",
                params![run_id.as_str()],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM execution_history WHERE id = ?1",
            params![run_id.as_str()],
        )?;
        tx.commit()?;
        if let Some(rel) = rel_path {
            self.remove_history_body_files(&[rel]);
        }
        Ok(())
    }

    /// Очищает историю конкретного запроса. По умолчанию закреплённые записи сохраняются.
    pub fn clear_request_history(
        &mut self,
        request_id: &RequestId,
        include_pinned: bool,
    ) -> Result<usize, StorageError> {
        let sql_select = if include_pinned {
            "SELECT body_rel_path FROM execution_history WHERE request_id = ?1 AND body_rel_path IS NOT NULL"
        } else {
            "SELECT body_rel_path FROM execution_history WHERE request_id = ?1 AND pinned = 0 AND body_rel_path IS NOT NULL"
        };
        let files: Vec<String> = {
            let mut stmt = self.conn.prepare(sql_select)?;
            stmt.query_map(params![request_id.as_str()], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?
        };
        let sql_del = if include_pinned {
            "DELETE FROM execution_history WHERE request_id = ?1"
        } else {
            "DELETE FROM execution_history WHERE request_id = ?1 AND pinned = 0"
        };
        let tx = self.conn.transaction()?;
        let deleted = tx.execute(sql_del, params![request_id.as_str()])?;
        tx.commit()?;
        self.remove_history_body_files(&files);
        Ok(deleted)
    }

    /// Очищает всю историю. По умолчанию закреплённые записи сохраняются.
    pub fn clear_all_history(&mut self, include_pinned: bool) -> Result<usize, StorageError> {
        let sql_select = if include_pinned {
            "SELECT body_rel_path FROM execution_history WHERE body_rel_path IS NOT NULL"
        } else {
            "SELECT body_rel_path FROM execution_history WHERE pinned = 0 AND body_rel_path IS NOT NULL"
        };
        let files: Vec<String> = {
            let mut stmt = self.conn.prepare(sql_select)?;
            stmt.query_map([], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?
        };
        let sql_del = if include_pinned {
            "DELETE FROM execution_history"
        } else {
            "DELETE FROM execution_history WHERE pinned = 0"
        };
        let tx = self.conn.transaction()?;
        let deleted = tx.execute(sql_del, [])?;
        tx.commit()?;
        self.remove_history_body_files(&files);
        Ok(deleted)
    }

    /// Планирует минимально необходимый набор удалений для сохранения новой записи,
    /// не удаляя ни одной строки и ни одного файла.
    fn plan_prune_for_save(
        &self,
        settings: &HistorySettings,
        incoming_request_id: &RequestId,
        entry_bytes: u64,
        now_ms: i64,
    ) -> Result<SavePrunePlan, StorageError> {
        if let Some(max_bytes) = settings.max_total_bytes
            && entry_bytes > max_bytes
        {
            return Ok(SavePrunePlan::CannotFit {
                reason: "New execution exceeds the configured total history storage limit. Existing history was kept untouched."
                    .to_string(),
            });
        }

        struct RowSnap {
            id: String,
            request_id: String,
            started_at_ms: i64,
            body_rel_path: Option<String>,
            logical_bytes: u64,
            pinned: bool,
        }

        let rows: Vec<RowSnap> = {
            let mut stmt = self.conn.prepare(
                "SELECT id, request_id, started_at_ms, body_rel_path,
                        (stored_body_size + metadata_bytes), pinned
                 FROM execution_history
                 ORDER BY started_at_ms ASC, id ASC",
            )?;
            stmt.query_map([], |r| {
                Ok(RowSnap {
                    id: r.get(0)?,
                    request_id: r.get(1)?,
                    started_at_ms: r.get(2)?,
                    body_rel_path: r.get(3)?,
                    logical_bytes: r.get::<_, i64>(4)?.max(0) as u64,
                    pinned: r.get::<_, i64>(5)? != 0,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?
        };

        // Сначала проверяем, не заняты ли все слоты запроса закреплёнными записями.
        if let Some(max_runs) = settings.max_runs_per_request {
            let pinned_for_req = rows
                .iter()
                .filter(|r| r.pinned && r.request_id == incoming_request_id.as_str())
                .count() as u32;
            if pinned_for_req >= max_runs {
                return Ok(SavePrunePlan::CannotFit {
                    reason: "All history slots for this request are occupied by pinned runs. Existing history was kept untouched."
                        .to_string(),
                });
            }
        }

        let mut deleted_ids: HashSet<String> = HashSet::new();
        let mut to_delete: Vec<(String, Option<String>)> = Vec::new();

        // 1. Незакреплённые записи, истёкшие по сроку хранения.
        if let Some(days) = settings.max_age_days {
            let cutoff = now_ms.saturating_sub(i64::from(days).saturating_mul(MS_PER_DAY));
            for row in &rows {
                if !row.pinned && row.started_at_ms < cutoff && deleted_ids.insert(row.id.clone()) {
                    to_delete.push((row.id.clone(), row.body_rel_path.clone()));
                }
            }
        }

        // 2. Избыток незакреплённых записей на запрос (учитывая +1 новую запись для incoming_request_id).
        if let Some(max_runs) = settings.max_runs_per_request {
            let limit = max_runs as usize;
            let mut counts: std::collections::HashMap<&str, usize> =
                std::collections::HashMap::new();
            for row in &rows {
                if !deleted_ids.contains(&row.id) {
                    *counts.entry(row.request_id.as_str()).or_insert(0) += 1;
                }
            }
            *counts.entry(incoming_request_id.as_str()).or_insert(0) += 1;
            for (req_id, count) in counts {
                if count <= limit {
                    continue;
                }
                let mut excess = count - limit;
                for row in &rows {
                    if excess == 0 {
                        break;
                    }
                    if row.request_id == req_id && !row.pinned && !deleted_ids.contains(&row.id) {
                        deleted_ids.insert(row.id.clone());
                        to_delete.push((row.id.clone(), row.body_rel_path.clone()));
                        excess -= 1;
                    }
                }
            }
        }

        // 3. Проверка общего логического лимита объёма (с учётом новой записи).
        if let Some(max_bytes) = settings.max_total_bytes {
            let mut remaining_bytes: u64 = rows
                .iter()
                .filter(|r| !deleted_ids.contains(&r.id))
                .map(|r| r.logical_bytes)
                .fold(0u64, u64::saturating_add);
            if remaining_bytes.saturating_add(entry_bytes) > max_bytes {
                let target = max_bytes.saturating_sub(entry_bytes);
                for row in &rows {
                    if remaining_bytes <= target {
                        break;
                    }
                    if !row.pinned && !deleted_ids.contains(&row.id) {
                        deleted_ids.insert(row.id.clone());
                        to_delete.push((row.id.clone(), row.body_rel_path.clone()));
                        remaining_bytes = remaining_bytes.saturating_sub(row.logical_bytes);
                    }
                }
            }
            if remaining_bytes.saturating_add(entry_bytes) > max_bytes {
                return Ok(SavePrunePlan::CannotFit {
                    reason: "History storage limit reached (pinned runs occupy available space). Existing history was kept untouched."
                        .to_string(),
                });
            }
        }

        Ok(SavePrunePlan::Proceed(to_delete))
    }

    /// Применяет все три лимита хранения одновременно (срок, количество на запрос, общий объём).
    /// Закреплённые записи никогда не удаляются автоматически.
    pub fn prune_history(&mut self, now_ms: i64) -> Result<(usize, Option<String>), StorageError> {
        self.prune_history_with_reserve(now_ms, 0)
    }

    fn prune_history_with_reserve(
        &mut self,
        now_ms: i64,
        reserve_bytes: u64,
    ) -> Result<(usize, Option<String>), StorageError> {
        let settings = self.load_history_settings()?;
        let mut to_delete: Vec<(String, Option<String>)> = Vec::new();
        let mut warning: Option<String> = None;

        // 1. Ограничение по сроку хранения (удаляем только незакреплённые).
        if let Some(days) = settings.max_age_days {
            let cutoff = now_ms.saturating_sub(i64::from(days).saturating_mul(MS_PER_DAY));
            let mut stmt = self.conn.prepare(
                "SELECT id, body_rel_path
                 FROM execution_history
                 WHERE pinned = 0 AND started_at_ms < ?1",
            )?;
            let rows = stmt
                .query_map(params![cutoff], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            to_delete.extend(rows);
        }

        // Удаляем найденные по сроку записи сразу, чтобы следующие правила видели актуальное состояние.
        let mut pruned_count = self.delete_history_batch(&to_delete)?;
        to_delete.clear();

        // 2. Ограничение по количеству выполнений на один запрос (закреплённые учитываются, но не удаляются).
        if let Some(max_runs) = settings.max_runs_per_request {
            let limit = i64::from(max_runs);
            let req_ids: Vec<String> = {
                let mut stmt = self.conn.prepare(
                    "SELECT request_id
                     FROM execution_history
                     GROUP BY request_id
                     HAVING COUNT(*) > ?1",
                )?;
                stmt.query_map(params![limit], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?
            };
            for rid in req_ids {
                let total: i64 = self.conn.query_row(
                    "SELECT COUNT(*) FROM execution_history WHERE request_id = ?1",
                    params![rid],
                    |r| r.get(0),
                )?;
                let excess = (total - limit).max(0);
                if excess > 0 {
                    let mut stmt = self.conn.prepare(
                        "SELECT id, body_rel_path
                         FROM execution_history
                         WHERE request_id = ?1 AND pinned = 0
                         ORDER BY started_at_ms ASC, id ASC
                         LIMIT ?2",
                    )?;
                    let rows = stmt
                        .query_map(params![rid, excess], |r| {
                            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    to_delete.extend(rows);
                }
            }
            pruned_count += self.delete_history_batch(&to_delete)?;
            to_delete.clear();
        }

        // 3. Общий логический лимит объёма (закреплённые учитываются в сумме, но не удаляются).
        if let Some(max_bytes) = settings.max_total_bytes {
            let target = max_bytes.saturating_sub(reserve_bytes);
            let mut current_bytes = self.history_stats()?.logical_bytes;
            if current_bytes > target {
                let candidates: Vec<(String, Option<String>, u64)> = {
                    let mut stmt = self.conn.prepare(
                        "SELECT id, body_rel_path, (stored_body_size + metadata_bytes)
                         FROM execution_history
                         WHERE pinned = 0
                         ORDER BY started_at_ms ASC, id ASC",
                    )?;
                    stmt.query_map([], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, Option<String>>(1)?,
                            r.get::<_, i64>(2)?.max(0) as u64,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?
                };
                for (id, rel, size) in candidates {
                    if current_bytes <= target {
                        break;
                    }
                    to_delete.push((id, rel));
                    current_bytes = current_bytes.saturating_sub(size);
                }
                pruned_count += self.delete_history_batch(&to_delete)?;
            }
            if reserve_bytes == 0 && self.history_stats()?.logical_bytes > max_bytes {
                warning = Some(
                    "Pinned history entries exceed the configured storage limit. Unpin or delete entries to free space."
                        .to_string(),
                );
            }
        }

        Ok((pruned_count, warning))
    }

    fn delete_history_batch(
        &mut self,
        rows: &[(String, Option<String>)],
    ) -> Result<usize, StorageError> {
        if rows.is_empty() {
            return Ok(0);
        }
        let tx = self.conn.transaction()?;
        let mut deleted = 0usize;
        for (id, _) in rows {
            deleted += tx.execute("DELETE FROM execution_history WHERE id = ?1", params![id])?;
        }
        tx.commit()?;
        let files: Vec<String> = rows.iter().filter_map(|(_, rel)| rel.clone()).collect();
        self.remove_history_body_files(&files);
        Ok(deleted)
    }

    /// Удаляет потерянные `.body` файлы и незавершённые `.tmp-*` файлы в каталоге истории.
    pub fn cleanup_orphan_history_files(&self) -> Result<usize, StorageError> {
        let Some(dir) = &self.history_dir else {
            return Ok(0);
        };
        if !dir.exists() {
            return Ok(0);
        }
        let referenced: HashSet<String> = {
            let mut stmt = self.conn.prepare(
                "SELECT body_rel_path FROM execution_history WHERE body_rel_path IS NOT NULL",
            )?;
            stmt.query_map([], |r| r.get::<_, String>(0))?
                .collect::<Result<HashSet<_>, _>>()?
        };
        let mut removed = 0usize;
        let entries = fs::read_dir(dir).map_err(|e| StorageError::Io(e.to_string()))?;
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let is_tmp = name.starts_with(".tmp-");
            let is_orphan_body = name.ends_with(".body") && !referenced.contains(name);
            if (is_tmp || is_orphan_body) && fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
        Ok(removed)
    }

    pub(super) fn collect_request_history_body_paths(
        &self,
        request_id: &RequestId,
    ) -> Result<Vec<String>, StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT body_rel_path FROM execution_history WHERE request_id = ?1 AND body_rel_path IS NOT NULL",
        )?;
        let rows = stmt
            .query_map(params![request_id.as_str()], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub(super) fn collect_collection_history_body_paths(
        &self,
        collection_id: &CollectionId,
    ) -> Result<Vec<String>, StorageError> {
        let mut stmt = self.conn.prepare(
            "WITH RECURSIVE sub(id) AS (
                 SELECT id FROM collections WHERE id = ?1
                 UNION ALL
                 SELECT c.id FROM collections c JOIN sub ON c.parent_id = sub.id
             )
             SELECT h.body_rel_path
             FROM execution_history h
             JOIN requests r ON r.id = h.request_id
             WHERE r.collection_id IN (SELECT id FROM sub)
               AND h.body_rel_path IS NOT NULL",
        )?;
        let rows = stmt
            .query_map(params![collection_id.as_str()], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub(super) fn remove_history_body_files(&self, rel_paths: &[String]) {
        let Some(dir) = &self.history_dir else {
            return;
        };
        for rel in rel_paths {
            if let Some(full) = safe_history_path(dir, rel) {
                let _ = fs::remove_file(full);
            }
        }
    }
}

/// Проверяет, что относительный путь не содержит выходов за пределы каталога истории.
fn safe_history_path(dir: &Path, rel: &str) -> Option<PathBuf> {
    if rel.is_empty() || rel.contains('/') || rel.contains('\\') || rel.contains("..") {
        return None;
    }
    Some(dir.join(rel))
}

/// Атомарно записывает тело ответа в файл с правами `0600` (`temp -> sync_all -> rename`).
fn write_body_file_atomic(dir: &Path, rel: &str, bytes: &[u8]) -> Result<PathBuf, StorageError> {
    ensure_private_dir(dir)?;
    let target = safe_history_path(dir, rel)
        .ok_or_else(|| StorageError::InvalidData(format!("Invalid history body path '{rel}'")))?;
    let tmp_name = format!(".tmp-{}", uuid::Uuid::new_v4());
    let tmp_path = dir.join(tmp_name);
    let write_res: Result<(), std::io::Error> = (|| {
        let mut file = File::create(&tmp_path)?;
        ensure_private_file(&tmp_path);
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, &target)?;
        ensure_private_file(&target);
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(StorageError::Io(format!(
            "Failed to save response body file: {err}"
        )));
    }
    Ok(target)
}

fn read_body_file_safe(dir: &Path, rel: &str) -> Result<Vec<u8>, StorageError> {
    let path = safe_history_path(dir, rel)
        .ok_or_else(|| StorageError::InvalidData(format!("Invalid history body path '{rel}'")))?;
    fs::read(path).map_err(|e| StorageError::Io(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::history::{ExecutionSnapshot, mask_sensitive_headers};
    use crate::model::request::RequestTemplate;
    use crate::model::secrets::MockSecretBackend;
    use crate::model::variable::VariableType;
    use std::sync::Arc;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("curlforge_hist_{tag}_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_req_and_storage(dir: &Path) -> (SqliteStorage, RequestTemplate) {
        let db_path = dir.join("curlforge.sqlite3");
        let secrets = Arc::new(MockSecretBackend::available());
        let mut storage = SqliteStorage::open_at(&db_path, secrets).unwrap();
        let mut req = RequestTemplate::new(
            RequestId::new(),
            "Stats",
            "curl 'https://api.example.com/stats' -H 'Authorization: Bearer {{tok}}' -d 'feed={{feed}}'",
        );
        req.define_variable("tok", VariableType::Secret, "SECRET_TOKEN_XYZ_123")
            .unwrap();
        req.define_variable("feed", VariableType::Number, "100")
            .unwrap();
        storage.create_request(&req).unwrap();
        (storage, req)
    }

    fn make_run(
        req: &RequestTemplate,
        started_ms: i64,
        outcome: HistoryOutcome,
        status: Option<u16>,
        body: Option<&[u8]>,
    ) -> CompletedHistoryRun {
        let snap = ExecutionSnapshot::from_request(req, started_ms);
        CompletedHistoryRun {
            id: HistoryRunId::new(),
            snapshot: snap,
            finished_at_ms: started_ms + 120,
            outcome,
            status_code: status,
            status_text: status.map(|s| if s == 200 { "OK".into() } else { "Err".into() }),
            duration_ms: 120,
            response_size: body.map_or(0, |b| b.len() as u64),
            headers: mask_sensitive_headers(&[
                ResponseHeader {
                    name: "Content-Type".into(),
                    value: "application/json".into(),
                },
                ResponseHeader {
                    name: "Set-Cookie".into(),
                    value: "sid=should_be_redacted".into(),
                },
            ]),
            content_type: Some("application/json".into()),
            final_url: Some("https://api.example.com/stats".into()),
            num_redirects: 0,
            curl_exit_code: Some(0),
            error_message: if status.is_none() {
                Some("Network failure".into())
            } else {
                None
            },
            diagnostics: vec![],
            body: body.map(|b| b.to_vec()),
            pinned: false,
        }
    }

    #[test]
    fn saves_reloads_after_restart_and_never_persists_secret_values() {
        let dir = temp_dir("persist");
        let db_path = dir.join("curlforge.sqlite3");
        let now_ms = crate::model::history::now_unix_ms();
        let run_id;
        let req_id;
        let raw_body = br#"{"income":22.10,"note":"raw bytes preserved"}"#;
        {
            let (mut storage, mut req) = make_req_and_storage(&dir);
            req_id = req.id.clone();
            let run = make_run(
                &req,
                now_ms - 1000,
                HistoryOutcome::Success,
                Some(200),
                Some(raw_body),
            );
            run_id = run.id.clone();
            let res = storage.save_history_run(&run, now_ms).unwrap();
            assert!(res.saved);

            // Mutate current request & rename it — saved snapshot must stay immutable.
            req.name = "Renamed".into();
            req.template = "curl 'https://changed.example.com'".into();
            req.set_variable_value("feed", "999").unwrap();
            storage.rename_request(&req.id, &req.name).unwrap();
        }

        // Verify SQLite file and history files do NOT contain secret token.
        let db_bytes = fs::read(&db_path).unwrap();
        assert!(!String::from_utf8_lossy(&db_bytes).contains("SECRET_TOKEN_XYZ_123"));
        assert!(!String::from_utf8_lossy(&db_bytes).contains("should_be_redacted"));

        // Verify private file permissions on history body file.
        let body_path = dir.join("history").join(format!("{}.body", run_id.0));
        assert!(body_path.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = fs::metadata(dir.join("history"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            let file_mode = fs::metadata(&body_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }

        // Reopen DB and verify snapshot + body.
        let reopened =
            SqliteStorage::open_at(&db_path, Arc::new(MockSecretBackend::available())).unwrap();
        let list = reopened
            .list_history_runs(&req_id, HistoryFilter::All, None, 50, 0)
            .unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].request_name, "Stats");
        assert_eq!(list[0].profile_name, "Default");

        let detail = reopened.load_history_run_detail(&run_id).unwrap();
        assert_eq!(detail.body.as_deref(), Some(raw_body.as_slice()));
        assert!(detail.template.contains("api.example.com"));
        let feed_var = detail.variables.iter().find(|v| v.name == "feed").unwrap();
        assert_eq!(feed_var.value.as_deref(), Some("100"));
        let tok_var = detail.variables.iter().find(|v| v.name == "tok").unwrap();
        assert!(tok_var.secret_omitted);
        assert_eq!(tok_var.value, None);
        let cookie = detail
            .headers
            .iter()
            .find(|h| h.name == "Set-Cookie")
            .unwrap();
        assert_eq!(cookie.value, "[REDACTED]");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn enforces_age_count_and_size_limits_while_protecting_pinned_runs() {
        let dir = temp_dir("retention");
        let (mut storage, req) = make_req_and_storage(&dir);
        let t0 = 1_700_000_000_000i64;
        let day = MS_PER_DAY;

        // Save 1 old pinned run (40 days old) and 1 old unpinned run (40 days old).
        let mut old_pinned = make_run(
            &req,
            t0 - 40 * day,
            HistoryOutcome::Success,
            Some(200),
            Some(b"pinned-old"),
        );
        old_pinned.pinned = true;
        let old_unpinned = make_run(
            &req,
            t0 - 40 * day + 1000,
            HistoryOutcome::HttpError,
            Some(500),
            Some(b"err"),
        );
        let net_err = make_run(&req, t0 - 1000, HistoryOutcome::NetworkError, None, None);
        let cancelled = make_run(&req, t0 - 500, HistoryOutcome::Cancelled, None, None);

        storage.save_history_run(&old_pinned, t0).unwrap();
        storage.save_history_run(&old_unpinned, t0).unwrap();
        storage.save_history_run(&net_err, t0).unwrap();
        storage.save_history_run(&cancelled, t0).unwrap();

        // Old unpinned run must have been pruned by 30-day default; old pinned MUST survive.
        let list = storage
            .list_history_runs(&req.id, HistoryFilter::All, None, 50, 0)
            .unwrap();
        assert!(list.iter().any(|r| r.id == old_pinned.id));
        assert!(!list.iter().any(|r| r.id == old_unpinned.id));
        assert!(
            list.iter()
                .any(|r| r.outcome == HistoryOutcome::NetworkError)
        );
        assert!(list.iter().any(|r| r.outcome == HistoryOutcome::Cancelled));

        // Per-request count limit = 2: oldest unpinned must be deleted, pinned stays.
        storage
            .save_history_settings(
                &HistorySettings {
                    enabled: true,
                    save_bodies: true,
                    max_age_days: None,
                    max_runs_per_request: Some(2),
                    max_total_bytes: None,
                },
                t0,
            )
            .unwrap();
        let list2 = storage
            .list_history_runs(&req.id, HistoryFilter::All, None, 50, 0)
            .unwrap();
        assert_eq!(list2.len(), 2);
        assert!(list2.iter().any(|r| r.id == old_pinned.id));
        assert!(list2.iter().any(|r| r.id == cancelled.id));

        // Total byte limit smaller than pinned run alone: saving new run must be skipped with warning.
        let unpinned_ids: Vec<_> = list2
            .iter()
            .filter(|r| !r.pinned)
            .map(|r| r.id.clone())
            .collect();
        for uid in unpinned_ids {
            storage.delete_history_run(&uid).unwrap();
        }
        let pinned_bytes = storage.history_stats().unwrap().logical_bytes;
        storage
            .save_history_settings(
                &HistorySettings {
                    enabled: true,
                    save_bodies: true,
                    max_age_days: None,
                    max_runs_per_request: None,
                    max_total_bytes: Some(pinned_bytes.saturating_sub(1)),
                },
                t0,
            )
            .unwrap();
        let blocked = make_run(
            &req,
            t0 + 1000,
            HistoryOutcome::Success,
            Some(200),
            Some(b"too big"),
        );
        let save_res = storage.save_history_run(&blocked, t0 + 1000).unwrap();
        assert!(!save_res.saved);
        assert!(save_res.warning.is_some());

        // Unpinning triggers pruning automatically.
        let (pruned, _) = storage
            .set_history_pinned(&old_pinned.id, false, t0 + 2000)
            .unwrap();
        assert!(pruned >= 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn respects_disabled_history_disabled_bodies_mass_clear_and_orphan_cleanup() {
        let dir = temp_dir("settings_cleanup");
        let (mut storage, req) = make_req_and_storage(&dir);
        let t0 = 1_700_000_000_000i64;

        // Disable history -> nothing saved.
        storage
            .save_history_settings(
                &HistorySettings {
                    enabled: false,
                    ..Default::default()
                },
                t0,
            )
            .unwrap();
        let r0 = make_run(
            &req,
            t0,
            HistoryOutcome::Success,
            Some(200),
            Some(b"ignored"),
        );
        assert!(!storage.save_history_run(&r0, t0).unwrap().saved);

        // Enable history, disable body saving -> metadata saved, body omitted.
        storage
            .save_history_settings(
                &HistorySettings {
                    enabled: true,
                    save_bodies: false,
                    ..Default::default()
                },
                t0,
            )
            .unwrap();
        let r1 = make_run(
            &req,
            t0 + 10,
            HistoryOutcome::Success,
            Some(200),
            Some(b"body-not-saved"),
        );
        assert!(storage.save_history_run(&r1, t0 + 10).unwrap().saved);
        let d1 = storage.load_history_run_detail(&r1.id).unwrap();
        assert!(!d1.meta.has_body);
        assert_eq!(d1.meta.response_size, b"body-not-saved".len() as u64);
        assert!(d1.body.is_none());

        // Simulated DB tx failure cleans up newly written body file.
        storage
            .save_history_settings(&HistorySettings::default(), t0)
            .unwrap();
        let r_fail = make_run(
            &req,
            t0 + 20,
            HistoryOutcome::Success,
            Some(200),
            Some(b"tx-fail"),
        );
        storage.fail_next_history_tx = true;
        assert!(storage.save_history_run(&r_fail, t0 + 20).is_err());
        assert!(
            !dir.join("history")
                .join(format!("{}.body", r_fail.id.0))
                .exists()
        );

        // Save one pinned and one unpinned; clear without pinned preserves pinned.
        let mut r_pin = make_run(
            &req,
            t0 + 30,
            HistoryOutcome::Success,
            Some(200),
            Some(b"keep"),
        );
        r_pin.pinned = true;
        storage.save_history_run(&r_pin, t0 + 30).unwrap();
        let deleted = storage.clear_request_history(&req.id, false).unwrap();
        assert_eq!(deleted, 1);
        assert_eq!(storage.count_request_history(&req.id).unwrap().total, 1);

        // Orphan body & tmp file cleanup.
        fs::write(dir.join("history").join("orphan.body"), b"junk").unwrap();
        fs::write(dir.join("history").join(".tmp-123"), b"partial").unwrap();
        let removed = storage.cleanup_orphan_history_files().unwrap();
        assert_eq!(removed, 2);

        // Deleting request removes history (including pinned) and its body file.
        storage.delete_request(&req.id).unwrap();
        assert!(
            !dir.join("history")
                .join(format!("{}.body", r_pin.id.0))
                .exists()
        );
        assert_eq!(storage.history_stats().unwrap().total_runs, 0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn preserves_existing_history_when_new_run_cannot_fit_or_write_fails() {
        let dir = temp_dir("atomic_prune");
        let (mut storage, req) = make_req_and_storage(&dir);
        let t0 = 1_700_000_000_000i64;

        let r1 = make_run(
            &req,
            t0 - 2000,
            HistoryOutcome::Success,
            Some(200),
            Some(&vec![b'a'; 1000]),
        );
        let r2 = make_run(
            &req,
            t0 - 1000,
            HistoryOutcome::Success,
            Some(200),
            Some(&vec![b'b'; 1000]),
        );
        storage.save_history_run(&r1, t0).unwrap();
        storage.save_history_run(&r2, t0).unwrap();
        let before_bytes = storage.history_stats().unwrap().logical_bytes;
        let r1_path = dir.join("history").join(format!("{}.body", r1.id.0));
        let r2_path = dir.join("history").join(format!("{}.body", r2.id.0));
        assert!(r1_path.exists() && r2_path.exists());

        // 1. Новое выполнение больше общего лимита -> старая история полностью нетронута.
        storage
            .save_history_settings(
                &HistorySettings {
                    enabled: true,
                    save_bodies: true,
                    max_age_days: None,
                    max_runs_per_request: None,
                    max_total_bytes: Some(before_bytes + 500),
                },
                t0,
            )
            .unwrap();
        let oversized = make_run(
            &req,
            t0,
            HistoryOutcome::Success,
            Some(200),
            Some(&vec![b'x'; (before_bytes + 1000) as usize]),
        );
        let res_over = storage.save_history_run(&oversized, t0).unwrap();
        assert!(!res_over.saved);
        assert_eq!(storage.history_stats().unwrap().total_runs, 2);
        assert!(r1_path.exists() && r2_path.exists());

        // 2. Ошибка записи нового файла -> старая история и файлы полностью нетронуты.
        let fit_run = make_run(
            &req,
            t0 + 100,
            HistoryOutcome::Success,
            Some(200),
            Some(&vec![b'c'; 1000]),
        );
        storage.fail_next_body_write = true;
        assert!(storage.save_history_run(&fit_run, t0 + 100).is_err());
        assert_eq!(storage.history_stats().unwrap().total_runs, 2);
        assert!(r1_path.exists() && r2_path.exists());

        // 3. Ошибка транзакции SQLite -> новый файл удалён, старые записи и файлы нетронуты.
        storage.fail_next_history_tx = true;
        assert!(storage.save_history_run(&fit_run, t0 + 200).is_err());
        assert_eq!(storage.history_stats().unwrap().total_runs, 2);
        assert!(r1_path.exists() && r2_path.exists());
        assert!(
            !dir.join("history")
                .join(format!("{}.body", fit_run.id.0))
                .exists()
        );

        // 4. Успешное сохранение удаляет минимально необходимое число старых записей (только r1).
        let res_ok = storage.save_history_run(&fit_run, t0 + 300).unwrap();
        assert!(res_ok.saved);
        assert_eq!(res_ok.pruned_count, 1);
        assert!(!r1_path.exists());
        assert!(r2_path.exists());
        assert!(
            dir.join("history")
                .join(format!("{}.body", fit_run.id.0))
                .exists()
        );

        // 5. Лимит количества полностью занят закреплёнными записями -> новая запись пропущена.
        storage.set_history_pinned(&r2.id, true, t0 + 400).unwrap();
        storage
            .set_history_pinned(&fit_run.id, true, t0 + 400)
            .unwrap();
        storage
            .save_history_settings(
                &HistorySettings {
                    enabled: true,
                    save_bodies: true,
                    max_age_days: None,
                    max_runs_per_request: Some(2),
                    max_total_bytes: None,
                },
                t0 + 400,
            )
            .unwrap();
        let blocked_count = make_run(
            &req,
            t0 + 500,
            HistoryOutcome::Success,
            Some(200),
            Some(b"blocked"),
        );
        let res_count = storage.save_history_run(&blocked_count, t0 + 500).unwrap();
        assert!(!res_count.saved);
        assert_eq!(storage.history_stats().unwrap().total_runs, 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn skips_history_when_request_was_deleted_while_running() {
        let dir = temp_dir("deleted_inflight");
        let (mut storage, req) = make_req_and_storage(&dir);
        let run = make_run(
            &req,
            1_700_000_000_000,
            HistoryOutcome::Success,
            Some(200),
            Some(b"late"),
        );
        storage.delete_request(&req.id).unwrap();
        let res = storage.save_history_run(&run, 1_700_000_001_000).unwrap();
        assert!(!res.saved);
        assert_eq!(storage.history_stats().unwrap().total_runs, 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn scales_smoothly_for_100_and_1000_history_runs() {
        use crate::model::diff::{compute_json_diff, compute_text_diff};
        use std::time::Instant;

        for (req_count, runs_per_req) in [(1usize, 100usize), (10usize, 100usize)] {
            let dir = temp_dir(&format!("scale_hist_{req_count}x{runs_per_req}"));
            let db_path = dir.join("curlforge.sqlite3");
            let secrets = Arc::new(MockSecretBackend::available());
            let mut storage = SqliteStorage::open_at(&db_path, secrets).unwrap();
            let now_ms = crate::model::history::now_unix_ms();
            let mut reqs = Vec::new();
            for i in 0..req_count {
                let req = RequestTemplate::new(
                    RequestId::new(),
                    format!("Req {i}"),
                    format!("curl 'https://api.example.com/{i}'"),
                );
                storage.create_request(&req).unwrap();
                reqs.push(req);
            }

            let mut first_pair = None;
            let mut sample_req = reqs[0].id.clone();
            for (ri, req) in reqs.iter().enumerate() {
                for j in 0..runs_per_req {
                    let body = format!(
                        r#"{{"req":{ri},"run":{j},"requests":{},"income":{}.{:02}}}"#,
                        100_000 + j * 10,
                        20 + (j % 50),
                        (j * 7) % 100
                    );
                    let mut run = make_run(
                        req,
                        now_ms - ((runs_per_req - j) as i64) * 1000,
                        HistoryOutcome::Success,
                        Some(200),
                        Some(body.as_bytes()),
                    );
                    if j == 0 {
                        run.pinned = true;
                    }
                    let id = run.id.clone();
                    storage.save_history_run(&run, now_ms).unwrap();
                    if ri == 0 && j == 0 {
                        first_pair = Some((id, None));
                    } else if ri == 0
                        && j == runs_per_req - 1
                        && let Some((a, _)) = first_pair.take()
                    {
                        first_pair = Some((a, Some(id)));
                        sample_req = req.id.clone();
                    }
                }
            }

            let t_list = Instant::now();
            let list = storage
                .list_history_runs(&sample_req, HistoryFilter::All, None, 500, 0)
                .unwrap();
            let list_ms = t_list.elapsed().as_secs_f64() * 1000.0;
            assert_eq!(list.len(), runs_per_req);

            let (id_a, id_b_opt) = first_pair.unwrap();
            let id_b = id_b_opt.unwrap();
            let t_detail = Instant::now();
            let d_a = storage.load_history_run_detail(&id_a).unwrap();
            let detail_ms = t_detail.elapsed().as_secs_f64() * 1000.0;
            let d_b = storage.load_history_run_detail(&id_b).unwrap();

            let t_tdiff = Instant::now();
            let _ = compute_text_diff(
                d_a.body.as_deref().unwrap(),
                d_a.content_type.as_deref(),
                d_b.body.as_deref().unwrap(),
                d_b.content_type.as_deref(),
                true,
            )
            .unwrap();
            let tdiff_ms = t_tdiff.elapsed().as_secs_f64() * 1000.0;

            let t_jdiff = Instant::now();
            let jres =
                compute_json_diff(d_a.body.as_deref().unwrap(), d_b.body.as_deref().unwrap())
                    .unwrap();
            let jdiff_ms = t_jdiff.elapsed().as_secs_f64() * 1000.0;
            assert!(!jres.is_identical);

            let stats = storage.history_stats().unwrap();
            println!(
                "history_scale={}x{}: total={} pinned={} logical_bytes={} list={:.2}ms detail={:.2}ms text_diff={:.2}ms json_diff={:.2}ms",
                req_count,
                runs_per_req,
                stats.total_runs,
                stats.pinned_runs,
                stats.logical_bytes,
                list_ms,
                detail_ms,
                tdiff_ms,
                jdiff_ms
            );
            let _ = fs::remove_dir_all(&dir);
        }
    }
}
