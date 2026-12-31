//! Интеграционные тесты Stage 5.4: импорт результата адаптера в модели и хранилище CurlForge.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;

use uuid::Uuid;

use super::adapter_manager::{discover_adapters, install_adapter, remove_adapter};
use super::adapter_protocol::{AdapterConversion, AdapterInput, AdapterVariableSpec};
use super::adapter_runner::{AdapterCancellationHandle, AdapterLimits, run_adapter};
use super::executor::{CancellationHandle, execute_prepared_request};
use super::ids::CollectionId;
use super::request::{CollectionMeta, RequestTemplate};
use super::secrets::{MockSecretBackend, SecretBackend};
use super::storage::{SqliteStorage, apply_secret_sync_to_request};
use super::variable::{VariableType, VariableValue};

fn temp_dir(prefix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("curlforge-imp-{prefix}-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn imports_requests_with_plain_empty_and_secret_variables_and_persists_across_restart() {
    let dir = temp_dir("persist");
    let db_path = dir.join("curlforge.sqlite3");
    let secrets = Arc::new(MockSecretBackend::available());
    let secrets_dyn: Arc<dyn SecretBackend> = secrets.clone();

    let mut storage = SqliteStorage::open_at(&db_path, secrets_dyn.clone()).expect("open db");
    let col = CollectionMeta {
        id: CollectionId::new(),
        parent_id: None,
        name: "Imported APIs".to_string(),
        sort_order: 0,
        is_expanded: true,
    };
    storage.create_collection(&col).expect("create collection");

    // 1. Запрос без переменных.
    let no_var = RequestTemplate::from_adapter_conversion(
        None,
        "Ping".to_string(),
        &AdapterConversion {
            name: "Ping".to_string(),
            curl: "curl 'https://example.com/ping'".to_string(),
            variables: vec![],
            warnings: vec![],
        },
    );
    storage.import_request(&no_var).expect("import no var");

    // 2. Запрос с обычными, пустыми и секретными переменными.
    let mut imported = RequestTemplate::from_adapter_conversion(
        Some(col.id.clone()),
        "Report".to_string(),
        &AdapterConversion {
            name: "Report".to_string(),
            curl: "curl -G 'https://example.com/stats' -H 'Authorization: Bearer {{api_token}}' --data-urlencode 'id={{item_id}}' --data-urlencode 'from={{date_from}}' --data-urlencode 'note={{note}}'".to_string(),
            variables: vec![
                AdapterVariableSpec {
                    name: "api_token".to_string(),
                    var_type: VariableType::Secret,
                    value: Some(VariableValue::new("super_secret_token_999")),
                },
                AdapterVariableSpec {
                    name: "item_id".to_string(),
                    var_type: VariableType::Number,
                    value: Some(VariableValue::new("12345")),
                },
                AdapterVariableSpec {
                    name: "date_from".to_string(),
                    var_type: VariableType::Date,
                    value: None,
                },
                AdapterVariableSpec {
                    name: "note".to_string(),
                    var_type: VariableType::Text,
                    value: Some(VariableValue::new("hello")),
                },
            ],
            warnings: vec![],
        },
    );
    let req_id = imported.id.clone();
    let sync = storage.import_request(&imported).expect("import rich");
    assert!(sync.warnings.is_empty());
    assert!(sync.failed_secrets.is_empty());
    apply_secret_sync_to_request(&mut imported, &sync);
    assert!(!imported.has_unsaved_secrets());

    // Проверяем, что значение секрета НЕ попало ни в основной файл SQLite, ни в WAL/SHM.
    for suffix in ["", "-wal", "-shm"] {
        let candidate = PathBuf::from(format!("{}{suffix}", db_path.display()));
        if candidate.exists() {
            let bytes = fs::read(&candidate).expect("read sqlite file");
            assert!(
                !bytes
                    .windows(b"super_secret_token_999".len())
                    .any(|w| w == b"super_secret_token_999"),
                "secret plaintext must never appear in {}",
                candidate.display()
            );
        }
    }

    // Повторный импорт того же имени создаёт отдельный запрос с новым RequestId.
    let second = RequestTemplate::from_adapter_conversion(
        Some(col.id.clone()),
        "Report".to_string(),
        &AdapterConversion {
            name: "Report".to_string(),
            curl: "curl 'https://example.com/stats2'".to_string(),
            variables: vec![],
            warnings: vec![],
        },
    );
    assert_ne!(second.id, req_id);
    storage
        .import_request(&second)
        .expect("import duplicate name");
    drop(storage);

    // Перезапуск: заново открываем БД.
    let reopened = SqliteStorage::open_at(&db_path, secrets_dyn).expect("reopen db");
    let meta = reopened.load_workspace_metadata().expect("load meta");
    assert_eq!(meta.requests.len(), 3);
    let (loaded, warns) = reopened.load_request(&req_id, true).expect("load imported");
    assert!(warns.is_empty());
    assert_eq!(loaded.collection_id, Some(col.id));
    assert_eq!(loaded.active_profile().name, "Default");
    assert_eq!(
        loaded.value("api_token").map(VariableValue::as_str),
        Some("super_secret_token_999")
    );
    assert_eq!(
        loaded.value("item_id").map(VariableValue::as_str),
        Some("12345")
    );
    assert_eq!(
        loaded.value("date_from").map(VariableValue::as_str),
        Some("")
    );
    assert_eq!(
        loaded.value("note").map(VariableValue::as_str),
        Some("hello")
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn handles_unavailable_keyring_and_compensates_on_sqlite_failure() {
    let secrets = Arc::new(MockSecretBackend::available());
    let mut storage = SqliteStorage::open_in_memory(secrets.clone()).expect("open mem");

    let mut req = RequestTemplate::from_adapter_conversion(
        None,
        "SecretReq".to_string(),
        &AdapterConversion {
            name: "SecretReq".to_string(),
            curl: "curl -H 'X-Key: {{k}}' 'https://example.com'".to_string(),
            variables: vec![AdapterVariableSpec {
                name: "k".to_string(),
                var_type: VariableType::Secret,
                value: Some(VariableValue::new("key_value_abc")),
            }],
            warnings: vec![],
        },
    );

    // 1. Ошибка транзакции SQLite: новая запись в keyring должна быть удалена компенсацией,
    //    а частичный запрос не должен остаться в БД.
    storage.set_fail_next_save_tx(true);
    assert!(storage.import_request(&req).is_err());
    assert_eq!(
        secrets.entry_count(),
        0,
        "keyring entry must be compensated on DB error"
    );
    assert!(
        storage
            .load_workspace_metadata()
            .expect("meta")
            .requests
            .is_empty(),
        "no partial request may remain after rollback"
    );

    // 2. Недоступный Secret Service: запрос сохраняется, но секрет остаётся только в памяти с предупреждением.
    secrets.set_unavailable(Some("Keyring daemon stopped".to_string()));
    let sync = storage
        .import_request(&req)
        .expect("import with unavailable keyring");
    assert_eq!(sync.failed_secrets.len(), 1);
    assert!(sync.warnings.iter().any(|w| w.unavailable));
    apply_secret_sync_to_request(&mut req, &sync);
    assert!(
        req.has_unsaved_secrets(),
        "session-only secret must remain marked unsaved"
    );
    let (loaded, _) = storage.load_request(&req.id, true).expect("load");
    assert_eq!(loaded.value("k").map(VariableValue::as_str), Some(""));
}

#[test]
fn imported_request_executes_and_survives_adapter_removal() {
    // Локальный синтетический HTTP-сервер.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut buf = [0u8; 4096];
        let n = stream.read(&mut buf).expect("read");
        let req_text = String::from_utf8_lossy(&buf[..n]).to_string();
        let body = r#"{"ok":true}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(resp.as_bytes()).expect("write");
        req_text
    });

    let root = temp_dir("e2e-remove");
    let pkg = root.join("kv-src");
    let managed = root.join("managed");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(
        pkg.join("adapter.json"),
        r#"{
            "id": "kv-demo",
            "name": "KV Demo",
            "version": "1.0.0",
            "protocol_version": 1,
            "command": "./kv.py",
            "input_formats": ["text"]
        }"#,
    )
    .unwrap();
    let script = pkg.join("kv.py");
    fs::write(
        &script,
        r#"#!/usr/bin/env python3
import json, sys
msg = json.load(sys.stdin)
kv = {}
for line in msg["input"]["content"].splitlines():
    if "=" in line:
        k, v = line.split("=", 1)
        kv[k.strip()] = v.strip()
print(json.dumps({
    "protocol_version": 1,
    "status": "success",
    "request": {
        "name": "KV Request",
        "curl": f"curl -G '{kv['url']}' --data-urlencode 'item_id={{{{item_id}}}}'",
        "variables": [{"name": "item_id", "type": "number", "value": kv.get("item_id")}]
    },
    "warnings": []
}))
"#,
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

    let installed = install_adapter(&pkg, &managed, false).expect("install");
    let conv = run_adapter(
        &installed.dir_path,
        installed.manifest.as_ref().unwrap(),
        &AdapterInput::new(
            "text",
            format!("method=GET\nurl=http://{addr}/api\nitem_id=12345"),
        ),
        AdapterLimits::default(),
        &AdapterCancellationHandle::new(),
    )
    .expect("run adapter");

    let secrets = Arc::new(MockSecretBackend::available());
    let mut storage = SqliteStorage::open_in_memory(secrets).expect("open mem");
    let req = RequestTemplate::from_adapter_conversion(None, conv.name.clone(), &conv);
    storage.import_request(&req).expect("import");

    // Удаляем адаптер полностью.
    remove_adapter(&managed, "kv-demo").expect("remove adapter");
    assert!(discover_adapters(&managed).is_empty());

    // Ранее импортированный запрос полностью независим и успешно выполняется.
    let (loaded, _) = storage.load_request(&req.id, true).expect("reload");
    let prepared = loaded.prepare_request().expect("prepare");
    let resp = execute_prepared_request(&prepared, &CancellationHandle::new()).expect("execute");
    assert_eq!(resp.status_code, 200);
    assert_eq!(resp.body, br#"{"ok":true}"#);

    let received = server.join().expect("server thread");
    assert!(
        received.contains("GET /api?item_id=12345 HTTP/1.1"),
        "got: {received}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn installs_python_example_adapter_and_verifies_full_lifecycle() {
    let example_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join("adapters")
        .join("kv-example");
    let root = temp_dir("py-example-e2e");
    let managed = root.join("adapters");

    let installed = install_adapter(&example_dir, &managed, false).expect("install kv-example");
    assert!(installed.is_ready());

    // Повторное обнаружение после перезапуска.
    let rediscovered = discover_adapters(&managed);
    assert_eq!(rediscovered.len(), 1);
    assert!(rediscovered[0].is_ready());

    // Успешное преобразование.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut buf = [0u8; 4096];
        let n = stream.read(&mut buf).expect("read");
        let req_text = String::from_utf8_lossy(&buf[..n]).to_string();
        let body = r#"{"status":"ok"}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(resp.as_bytes()).expect("write");
        req_text
    });

    let conv = run_adapter(
        &rediscovered[0].dir_path,
        rediscovered[0].manifest.as_ref().unwrap(),
        &AdapterInput::new(
            "text",
            format!("method=GET\nurl=http://{addr}/check\nitem_id=777"),
        ),
        AdapterLimits::default(),
        &AdapterCancellationHandle::new(),
    )
    .expect("run kv-example");

    let bad = run_adapter(
        &rediscovered[0].dir_path,
        rediscovered[0].manifest.as_ref().unwrap(),
        &AdapterInput::new("text", "method=DELETE\nurl=https://example.com"),
        AdapterLimits::default(),
        &AdapterCancellationHandle::new(),
    );
    assert!(matches!(
        bad,
        Err(super::adapter_runner::AdapterRunError::DomainError { .. })
    ));

    let secrets = Arc::new(MockSecretBackend::available());
    let mut storage = SqliteStorage::open_in_memory(secrets).expect("open mem");
    let req = RequestTemplate::from_adapter_conversion(None, conv.name.clone(), &conv);
    storage.import_request(&req).expect("import");

    // Удаляем адаптер и проверяем, что ранее импортированный запрос продолжает работать.
    remove_adapter(&managed, "kv-example").expect("remove");
    assert!(discover_adapters(&managed).is_empty());

    let (reloaded, _) = storage.load_request(&req.id, true).expect("reload");
    let prepared = reloaded.prepare_request().expect("prepare");
    let resp = execute_prepared_request(&prepared, &CancellationHandle::new()).expect("execute");
    assert_eq!(resp.status_code, 200);
    let raw_req = server.join().expect("server");
    assert!(
        raw_req.contains("GET /check?item_id=777 HTTP/1.1"),
        "got: {raw_req}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn imports_five_empty_variables_formats_curl_and_matches_http_semantics() {
    use super::curl_parser::format_curl_command;

    let raw_curl = r#"curl -X POST -H 'X-AUTH-EMAIL: {{exampleProviderEmail}}' -H 'X-AUTH-TOKEN: {{exampleProviderToken}}' -H 'Content-Type: application/json' -H 'Accept: application/json' --data-raw '{"report_type":6,"period":"{{dateFrom}} - {{dateTo}}","group_by":"day","event_types":[101],"item_ids":[{{exampleReportItemId}}]}' --url 'https://example.com/api/v2/report'"#;
    let formatted_curl = format_curl_command(raw_curl).expect("format curl");
    assert!(formatted_curl.contains(" \\\n  -X POST"));
    assert!(formatted_curl.contains("[{{exampleReportItemId}}]"));

    let conv = AdapterConversion {
        name: "example report 123".to_string(),
        curl: formatted_curl.clone(),
        variables: vec![
            AdapterVariableSpec {
                name: "exampleProviderToken".to_string(),
                var_type: VariableType::Secret,
                value: None,
            },
            AdapterVariableSpec {
                name: "exampleProviderEmail".to_string(),
                var_type: VariableType::Secret,
                value: None,
            },
            AdapterVariableSpec {
                name: "dateFrom".to_string(),
                var_type: VariableType::Date,
                value: None,
            },
            AdapterVariableSpec {
                name: "dateTo".to_string(),
                var_type: VariableType::Date,
                value: None,
            },
            AdapterVariableSpec {
                name: "exampleReportItemId".to_string(),
                var_type: VariableType::Number,
                value: None,
            },
        ],
        warnings: vec![],
    };

    // 1. Все 5 незаполненных переменных сразу видны в active_variables() ДО перезапуска.
    let mut req = RequestTemplate::from_adapter_conversion(None, conv.name.clone(), &conv);
    let immediate: Vec<(&str, VariableType, &str)> = req
        .active_variables()
        .into_iter()
        .map(|(d, v)| (d.name.as_str(), d.var_type, v.as_str()))
        .collect();
    assert_eq!(
        immediate.len(),
        5,
        "all 5 empty vars must appear immediately"
    );
    assert!(immediate.contains(&("exampleProviderToken", VariableType::Secret, "")));
    assert!(immediate.contains(&("exampleProviderEmail", VariableType::Secret, "")));
    assert!(immediate.contains(&("dateFrom", VariableType::Date, "")));
    assert!(immediate.contains(&("dateTo", VariableType::Date, "")));
    assert!(immediate.contains(&("exampleReportItemId", VariableType::Number, "")));

    // 2. Сохраняем в SQLite и загружаем заново: все 5 определений и форматированный шаблон на месте.
    let secrets = Arc::new(MockSecretBackend::available());
    let mut storage = SqliteStorage::open_in_memory(secrets).expect("open mem");
    storage.import_request(&req).expect("import");

    let (reloaded, _) = storage.load_request(&req.id, true).expect("reload");
    assert_eq!(reloaded.template, formatted_curl);
    assert_eq!(reloaded.active_variables().len(), 5);
    assert_eq!(reloaded.active_profile().name, "Default");

    // 3. Заполняем значения в Default и проверяем эквивалентность HTTP-запроса до и после форматирования.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    let server = thread::spawn(move || {
        let mut captured = Vec::new();
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).expect("read");
            captured.push(String::from_utf8_lossy(&buf[..n]).to_string());
            let resp = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]";
            stream.write_all(resp.as_bytes()).expect("write");
        }
        captured
    });

    let local_raw = raw_curl.replace("https://example.com", &format!("http://{addr}"));
    let local_fmt = format_curl_command(&local_raw).expect("format local");
    let mut raw_req_model = RequestTemplate::from_adapter_conversion(
        None,
        "raw".to_string(),
        &AdapterConversion {
            curl: local_raw,
            ..conv.clone()
        },
    );
    let mut fmt_req_model = RequestTemplate::from_adapter_conversion(
        None,
        "fmt".to_string(),
        &AdapterConversion {
            curl: local_fmt,
            ..conv
        },
    );
    for m in [&mut raw_req_model, &mut fmt_req_model] {
        m.set_variable_value("exampleProviderEmail", "developer@example.com")
            .unwrap();
        m.set_variable_value("exampleProviderToken", "tok-59")
            .unwrap();
        m.set_variable_value("dateFrom", "2026-12-10").unwrap();
        m.set_variable_value("dateTo", "2026-12-11").unwrap();
        m.set_variable_value("exampleReportItemId", "1958").unwrap();
        let prep = m.prepare_request().expect("prepare");
        let resp = execute_prepared_request(&prep, &CancellationHandle::new()).expect("execute");
        assert_eq!(resp.status_code, 200);
    }

    let captured = server.join().expect("server");
    assert_eq!(captured.len(), 2);
    for text in &captured {
        assert!(text.contains("POST /api/v2/report HTTP/1.1"), "got: {text}");
        assert!(
            text.contains(r#""item_ids":[1958]"#),
            "must stay numeric: {text}"
        );
        assert!(text.contains("2026-12-10 - 2026-12-11"), "got: {text}");
    }

    // 4. Повторное использование одной переменной не создаёт дубликатов.
    req.sync_template("curl 'https://example.com/?a={{dateFrom}}&b={{dateFrom}}'".to_string());
    let dup_count = req
        .active_variables()
        .iter()
        .filter(|(d, _)| d.name == "dateFrom")
        .count();
    assert_eq!(dup_count, 1);
}

#[test]
fn manual_text_to_secret_migrates_all_profiles_and_clears_sqlite_plaintext() {
    let dir = temp_dir("text-to-secret");
    let db_path = dir.join("curlforge.sqlite3");
    let secrets = Arc::new(MockSecretBackend::available());
    let secrets_dyn: Arc<dyn super::secrets::SecretBackend> = secrets.clone();
    let mut storage = SqliteStorage::open_at(&db_path, secrets_dyn.clone()).expect("open db");

    let mut req = RequestTemplate::from_adapter_conversion(
        None,
        "ManualSecret".to_string(),
        &AdapterConversion {
            name: "ManualSecret".to_string(),
            curl: "curl -H 'X-Note: {{note}}' 'https://example.com/'".to_string(),
            variables: vec![AdapterVariableSpec {
                name: "note".to_string(),
                var_type: VariableType::Text,
                value: Some(VariableValue::new("plain_val_default_111")),
            }],
            warnings: vec![],
        },
    );
    let staging_pid = req.create_profile("Staging").expect("create staging");
    req.select_profile(&staging_pid).expect("select staging");
    req.set_variable_value("note", "plain_val_staging_222")
        .expect("set staging val");

    storage.import_request(&req).expect("save initial plain");

    // Переводим существующую переменную `Text` -> `Secret` вручную.
    req.set_variable_type("note", VariableType::Secret)
        .expect("change type");
    let sync = storage
        .save_request_payload(&super::storage::RequestSavePayload::from_request(&req))
        .expect("save migrated secret");
    assert!(sync.failed_secrets.is_empty());
    apply_secret_sync_to_request(&mut req, &sync);
    assert_eq!(
        secrets.entry_count(),
        2,
        "both profiles migrated to keyring"
    );

    drop(storage);
    let reopened = SqliteStorage::open_at(&db_path, secrets_dyn).expect("reopen");
    let (loaded, _) = reopened.load_request(&req.id, true).expect("reload");
    assert_eq!(
        loaded.definition("note").unwrap().var_type,
        VariableType::Secret
    );
    assert_eq!(
        loaded.value("note").map(VariableValue::as_str),
        Some("plain_val_staging_222")
    );
    let default_pid = loaded
        .profiles()
        .iter()
        .find(|p| p.name == "Default")
        .unwrap()
        .id
        .clone();
    assert_eq!(
        loaded
            .profile(&default_pid)
            .unwrap()
            .values
            .get(&loaded.definition("note").unwrap().id)
            .map(VariableValue::as_str),
        Some("plain_val_default_111")
    );

    // Проверяем, что в таблице `profile_values` для `note` `plain_value` равен NULL во всех профилях.
    let conn = rusqlite::Connection::open(&db_path).expect("sql");
    let non_null: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM profile_values WHERE variable_id = ?1 AND plain_value IS NOT NULL",
            rusqlite::params![loaded.definition("note").unwrap().id.as_str()],
            |r| r.get(0),
        )
        .expect("count");
    assert_eq!(non_null, 0, "plain_value must be NULL for migrated Secret");

    // Проверяем безопасное поведение при недоступном Secret Service.
    secrets.set_unavailable(Some("Keyring down".to_string()));
    let mut mem_req = RequestTemplate::from_adapter_conversion(
        None,
        "MemSecret".to_string(),
        &AdapterConversion {
            name: "MemSecret".to_string(),
            curl: "curl -H 'X-Note: {{note}}' 'https://example.com/'".to_string(),
            variables: vec![AdapterVariableSpec {
                name: "note".to_string(),
                var_type: VariableType::Text,
                value: Some(VariableValue::new("keep_in_memory_val")),
            }],
            warnings: vec![],
        },
    );
    let mut storage2 = SqliteStorage::open_in_memory(secrets).expect("open mem2");
    storage2.import_request(&mem_req).expect("save plain");
    mem_req
        .set_variable_type("note", VariableType::Secret)
        .expect("to secret");
    let sync2 = storage2
        .save_request_payload(&super::storage::RequestSavePayload::from_request(&mem_req))
        .expect("save with unavailable keyring");
    assert_eq!(sync2.failed_secrets.len(), 1);
    assert!(sync2.warnings.iter().any(|w| w.unavailable));
    assert_eq!(
        mem_req.value("note").map(VariableValue::as_str),
        Some("keep_in_memory_val")
    );

    let _ = fs::remove_dir_all(&dir);
}
