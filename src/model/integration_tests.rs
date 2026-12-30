//! Интеграционные тесты выполнения HTTP-запросов на локальном эфемерном сервере.
//!
//! Не используют внешние API или фиксированные порты. Проверяют фактическое поведение
//! системного `curl`, эквивалентность Send и скопированного Resolved, таймауты, отмену,
//! лимит 20 МиБ и отсутствие утечек секретов.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::executor::{
    CancellationHandle, execute_prepared_request, execute_prepared_request_with_bin,
};
use super::formatters::{BodyFormat, parse_json, parse_xml, pretty_print_json, pretty_print_xml};
use super::prepared_request::{MAX_RESPONSE_BYTES, prepare_request};
use super::response::ExecutionErrorKind;
use super::variable::{VariableDefinition, VariableType, VariableValue};

/// Зафиксированный на стороне локального сервера входящий HTTP-запрос.
#[derive(Debug, Clone, Default)]
struct CapturedRequest {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl CapturedRequest {
    fn header_values(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect()
    }
}

/// Простой локальный HTTP-сервер на эфемерном порту (`127.0.0.1:0`).
struct LocalHttpServer {
    port: u16,
    captured: Arc<Mutex<Vec<CapturedRequest>>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl LocalHttpServer {
    fn start<F>(handler: F) -> Self
    where
        F: Fn(&CapturedRequest, &mut TcpStream) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();

        let captured = Arc::new(Mutex::new(Vec::new()));
        let captured_bg = Arc::clone(&captured);
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let handler = Arc::new(handler);

        let handle = thread::spawn(move || {
            while !stop_bg.load(std::sync::atomic::Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        let cap = Arc::clone(&captured_bg);
                        let h = Arc::clone(&handler);
                        thread::spawn(move || {
                            if let Some(req) = read_http_request(&mut stream) {
                                cap.lock().unwrap().push(req.clone());
                                h(&req, &mut stream);
                            }
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            port,
            captured,
            stop,
            handle: Some(handle),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn captured(&self) -> Vec<CapturedRequest> {
        self.captured.lock().unwrap().clone()
    }
}

impl Drop for LocalHttpServer {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn read_http_request(stream: &mut TcpStream) -> Option<CapturedRequest> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        let n = stream.read(&mut tmp).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            break pos;
        }
        if buf.len() > 1024 * 1024 {
            return None;
        }
    };

    let head = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = head.split("\r\n");
    let req_line = lines.next()?;
    let mut parts = req_line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();

    let mut headers = Vec::new();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_string();
            let val = v.trim().to_string();
            if key.eq_ignore_ascii_case("content-length") {
                content_length = val.parse().unwrap_or(0);
            }
            headers.push((key, val));
        }
    }

    let body_start = header_end + 4;
    while buf.len() - body_start < content_length {
        let n = stream.read(&mut tmp).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    let body_end = (body_start + content_length).min(buf.len());
    let body = String::from_utf8_lossy(&buf[body_start..body_end]).into_owned();

    Some(CapturedRequest {
        method,
        target,
        headers,
        body,
    })
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn send_response(stream: &mut TcpStream, status: &str, headers: &[(&str, &str)], body: &[u8]) {
    let mut resp = format!("HTTP/1.1 {status}\r\nConnection: close\r\n");
    for (k, v) in headers {
        resp.push_str(&format!("{k}: {v}\r\n"));
    }
    resp.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn defs(items: &[(&str, VariableType)]) -> Vec<VariableDefinition> {
    items
        .iter()
        .map(|(n, t)| VariableDefinition::new(*n, *t))
        .collect()
}

fn vals(items: &[(&str, &str)]) -> BTreeMap<String, VariableValue> {
    items
        .iter()
        .map(|(k, v)| ((*k).to_string(), VariableValue::new(*v)))
        .collect()
}

#[test]
fn executes_get_with_query_params_and_duplicate_headers() {
    let server = LocalHttpServer::start(|_req, stream| {
        send_response(
            stream,
            "200 OK",
            &[
                ("Content-Type", "application/json"),
                ("X-Resp-Dup", "alpha"),
                ("X-Resp-Dup", "beta"),
            ],
            br#"{"ok":true}"#,
        );
    });

    let tpl = format!(
        "curl -G '{}' -H 'Authorization: Bearer {{{{token}}}}' -H 'X-Req-Dup: one' -H 'X-Req-Dup: two' --data-urlencode 'q={{{{query}}}}' --data-urlencode 'feed={{{{feed_id}}}}'",
        server.url("/search")
    );
    let prepared = prepare_request(
        &tpl,
        &defs(&[
            ("token", VariableType::Secret),
            ("query", VariableType::Text),
            ("feed_id", VariableType::Number),
        ]),
        &vals(&[
            ("token", "tok_test_123"),
            ("query", "привет мир & x=1"),
            ("feed_id", "42"),
        ]),
    )
    .unwrap();

    let resp = execute_prepared_request(&prepared, &CancellationHandle::new()).unwrap();
    assert_eq!(resp.status_code, 200);
    assert_eq!(resp.status_text.as_deref(), Some("OK"));
    assert_eq!(resp.format, BodyFormat::Json);
    let resp_dups: Vec<_> = resp
        .headers
        .iter()
        .filter(|h| h.name.eq_ignore_ascii_case("x-resp-dup"))
        .map(|h| h.value.as_str())
        .collect();
    assert_eq!(resp_dups, vec!["alpha", "beta"]);

    let req = &server.captured()[0];
    assert_eq!(req.method, "GET");
    assert_eq!(
        req.header_values("authorization"),
        vec!["Bearer tok_test_123"]
    );
    assert_eq!(req.header_values("x-req-dup"), vec!["one", "two"]);
    assert!(req.target.starts_with("/search?"));
    assert!(req.target.contains("feed=42"));
    assert!(req.target.contains("%26"));
}

#[test]
fn verifies_send_and_copied_resolved_equivalence() {
    let server = LocalHttpServer::start(|_req, stream| {
        send_response(
            stream,
            "200 OK",
            &[("Content-Type", "application/json")],
            br#"{"matched":true}"#,
        );
    });

    let tpl = format!(
        "curl -X POST '{}' -H 'Content-Type: application/json' -H 'X-Custom: a' -H 'X-Custom: b' -H 'Authorization: Bearer {{{{token}}}}' -A 'CurlForge-Test/2.0' -b 'sid=abc' -d '{{\"name\":\"{{{{name}}}}\",\"feed_id\":{{{{feed_id}}}},\"note\":\"{{{{note}}}}\"}}'",
        server.url("/items?raw=1")
    );
    let prepared = prepare_request(
        &tpl,
        &defs(&[
            ("token", VariableType::Secret),
            ("name", VariableType::Text),
            ("feed_id", VariableType::Number),
            ("note", VariableType::Text),
        ]),
        &vals(&[
            ("token", "eq_secret_token!"),
            ("name", "John \"Smith\" \\ 'Jr'"),
            ("feed_id", "12345"),
            ("note", "line1\nline2\t{{literal}} 🚀"),
        ]),
    )
    .unwrap();

    // 1. Отправка через CurlForge.
    let resp = execute_prepared_request(&prepared, &CancellationHandle::new()).unwrap();
    assert_eq!(resp.status_code, 200);

    // 2. Выполнение скопированного Resolved через POSIX shell (ТОЛЬКО в тесте!).
    let resolved = prepared.to_resolved_curl();
    let out = Command::new("/bin/sh")
        .arg("-c")
        .arg(format!("{resolved} -s -S"))
        .output()
        .expect("run resolved curl via /bin/sh in test");
    assert!(
        out.status.success(),
        "resolved curl failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let captured = server.captured();
    assert_eq!(captured.len(), 2);
    let a = &captured[0];
    let b = &captured[1];
    assert_eq!(a.method, b.method);
    assert_eq!(a.target, b.target);
    assert_eq!(a.body, b.body);
    assert_eq!(
        a.header_values("authorization"),
        b.header_values("authorization")
    );
    assert_eq!(
        a.header_values("content-type"),
        b.header_values("content-type")
    );
    assert_eq!(a.header_values("user-agent"), b.header_values("user-agent"));
    assert_eq!(a.header_values("cookie"), b.header_values("cookie"));
    assert_eq!(a.header_values("x-custom"), b.header_values("x-custom"));
    assert!(parse_json(&a.body).is_ok());
}

#[test]
fn executes_post_form_urlencoded_and_put_patch_delete_and_basic_auth() {
    let server = LocalHttpServer::start(|req, stream| {
        let body = format!("{}:{}", req.method, req.body);
        send_response(
            stream,
            "200 OK",
            &[("Content-Type", "text/plain")],
            body.as_bytes(),
        );
    });

    // POST form-urlencoded без двойного кодирования.
    let form_tpl = format!(
        "curl '{}' --data-urlencode 'msg=a b&c=d%20e'",
        server.url("/form")
    );
    let form_prep = prepare_request(&form_tpl, &[], &BTreeMap::new()).unwrap();
    let form_resp = execute_prepared_request(&form_prep, &CancellationHandle::new()).unwrap();
    assert_eq!(form_resp.status_code, 200);
    let cap = &server.captured()[0];
    assert_eq!(cap.method, "POST");
    // curl --data-urlencode кодирует пробел как `+`, а `&`, `=` и `%` — один раз без двойного кодирования.
    assert_eq!(cap.body, "msg=a+b%26c%3Dd%2520e");

    // PUT, PATCH, DELETE и Basic Auth.
    for method in ["PUT", "PATCH", "DELETE"] {
        let tpl = format!(
            "curl -X {method} -u 'alice:s3cr3t' '{}' -d 'ok=1'",
            server.url("/res")
        );
        let prep = prepare_request(&tpl, &[], &BTreeMap::new()).unwrap();
        let resp = execute_prepared_request(&prep, &CancellationHandle::new()).unwrap();
        assert_eq!(resp.status_code, 200);
        let last = server.captured().pop().unwrap();
        assert_eq!(last.method, method);
        assert!(last.header_values("authorization")[0].starts_with("Basic "));
    }
}

#[test]
fn follows_redirects_and_keeps_http_error_bodies() {
    let server = LocalHttpServer::start(|req, stream| match req.target.as_str() {
        "/redir" => send_response(stream, "302 Found", &[("Location", "/final")], b""),
        "/final" => send_response(
            stream,
            "200 OK",
            &[("Content-Type", "application/json")],
            br#"{"arrived":true}"#,
        ),
        "/s204" => send_response(stream, "204 No Content", &[], b""),
        "/s400" => send_response(
            stream,
            "400 Bad Request",
            &[("Content-Type", "application/json")],
            br#"{"err":"bad"}"#,
        ),
        "/s401" => send_response(
            stream,
            "401 Unauthorized",
            &[("Content-Type", "text/plain")],
            b"unauthorized body",
        ),
        "/s403" => send_response(
            stream,
            "403 Forbidden",
            &[("Content-Type", "text/plain")],
            b"forbidden body",
        ),
        "/s404" => send_response(
            stream,
            "404 Not Found",
            &[("Content-Type", "text/plain")],
            b"not found body",
        ),
        "/s429" => send_response(
            stream,
            "429 Too Many Requests",
            &[("Retry-After", "5")],
            b"rate limited",
        ),
        "/s500" => send_response(
            stream,
            "500 Internal Server Error",
            &[("Content-Type", "text/plain")],
            b"server crash",
        ),
        _ => send_response(stream, "404 Not Found", &[], b"unknown"),
    });

    // Redirect 302 -> 200.
    let redir_prep = prepare_request(
        &format!("curl -L '{}'", server.url("/redir")),
        &[],
        &BTreeMap::new(),
    )
    .unwrap();
    let redir_resp = execute_prepared_request(&redir_prep, &CancellationHandle::new()).unwrap();
    assert_eq!(redir_resp.status_code, 200);
    assert_eq!(redir_resp.num_redirects, 1);
    assert!(redir_resp.final_url.ends_with("/final"));

    // HTTP 204, 400, 401, 403, 404, 429, 500 — все полноценные ответы.
    for (path, expected_code, expected_substr) in [
        ("/s204", 204, ""),
        ("/s400", 400, "bad"),
        ("/s401", 401, "unauthorized body"),
        ("/s403", 403, "forbidden body"),
        ("/s404", 404, "not found body"),
        ("/s429", 429, "rate limited"),
        ("/s500", 500, "server crash"),
    ] {
        let prep = prepare_request(
            &format!("curl '{}'", server.url(path)),
            &[],
            &BTreeMap::new(),
        )
        .unwrap();
        let resp = execute_prepared_request(&prep, &CancellationHandle::new()).unwrap();
        assert_eq!(resp.status_code, expected_code);
        let text = String::from_utf8_lossy(&resp.body);
        assert!(
            text.contains(expected_substr),
            "missing {expected_substr:?} in {text:?}"
        );
    }
}

#[test]
fn handles_timeout_and_cancellation_promptly() {
    let server = LocalHttpServer::start(|_req, stream| {
        thread::sleep(Duration::from_secs(2));
        send_response(stream, "200 OK", &[], b"late");
    });

    // Таймаут через -m 0.2.
    let to_prep = prepare_request(
        &format!("curl -m 0.2 '{}'", server.url("/slow")),
        &[],
        &BTreeMap::new(),
    )
    .unwrap();
    let started = Instant::now();
    let err = execute_prepared_request(&to_prep, &CancellationHandle::new())
        .expect_err("expected timeout");
    assert_eq!(err.kind, ExecutionErrorKind::Timeout);
    assert!(started.elapsed() < Duration::from_millis(1500));

    // Отмена во время ожидания.
    let cancel_prep = prepare_request(
        &format!("curl '{}'", server.url("/slow")),
        &[],
        &BTreeMap::new(),
    )
    .unwrap();
    let handle = CancellationHandle::new();
    let handle_bg = handle.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(120));
        handle_bg.cancel();
    });
    let cancel_started = Instant::now();
    let cancel_err =
        execute_prepared_request(&cancel_prep, &handle).expect_err("expected cancellation");
    assert_eq!(cancel_err.kind, ExecutionErrorKind::Cancelled);
    assert!(cancel_started.elapsed() < Duration::from_millis(1500));
}

#[test]
fn enforces_streaming_response_size_limit() {
    let server = LocalHttpServer::start(|_req, stream| {
        // Chunked ответ без Content-Length, превышающий 20 МиБ.
        let _ = stream.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nTransfer-Encoding: chunked\r\n\r\n",
        );
        let chunk = vec![b'A'; 64 * 1024];
        let header = format!("{:x}\r\n", chunk.len());
        let total_chunks = (MAX_RESPONSE_BYTES / chunk.len()) + 16;
        for _ in 0..total_chunks {
            if stream.write_all(header.as_bytes()).is_err()
                || stream.write_all(&chunk).is_err()
                || stream.write_all(b"\r\n").is_err()
            {
                break;
            }
        }
        let _ = stream.write_all(b"0\r\n\r\n");
    });

    let prep = prepare_request(
        &format!("curl '{}'", server.url("/huge")),
        &[],
        &BTreeMap::new(),
    )
    .unwrap();
    let err = execute_prepared_request(&prep, &CancellationHandle::new())
        .expect_err("expected size limit error");
    assert_eq!(err.kind, ExecutionErrorKind::ResponseTooLarge);
}

#[test]
fn handles_invalid_json_xml_plain_text_and_missing_curl() {
    let server = LocalHttpServer::start(|req, stream| match req.target.as_str() {
        "/bad-json" => send_response(
            stream,
            "200 OK",
            &[("Content-Type", "application/json")],
            b"{not valid json",
        ),
        "/xml" => send_response(
            stream,
            "200 OK",
            &[("Content-Type", "application/xml")],
            br#"<root id="1"><item>hi</item></root>"#,
        ),
        "/text" => send_response(
            stream,
            "200 OK",
            &[("Content-Type", "text/plain")],
            b"hello plain text",
        ),
        _ => send_response(stream, "404 Not Found", &[], b""),
    });

    let bad_json = execute_prepared_request(
        &prepare_request(
            &format!("curl '{}'", server.url("/bad-json")),
            &[],
            &BTreeMap::new(),
        )
        .unwrap(),
        &CancellationHandle::new(),
    )
    .unwrap();
    assert_eq!(bad_json.format, BodyFormat::Json);
    assert_eq!(bad_json.body_as_utf8(), Some("{not valid json"));
    assert!(pretty_print_json(bad_json.body_as_utf8().unwrap()).is_err());

    let xml = execute_prepared_request(
        &prepare_request(
            &format!("curl '{}'", server.url("/xml")),
            &[],
            &BTreeMap::new(),
        )
        .unwrap(),
        &CancellationHandle::new(),
    )
    .unwrap();
    assert_eq!(xml.format, BodyFormat::Xml);
    assert!(parse_xml(xml.body_as_utf8().unwrap()).is_ok());
    assert!(pretty_print_xml(xml.body_as_utf8().unwrap()).is_ok());

    let text = execute_prepared_request(
        &prepare_request(
            &format!("curl '{}'", server.url("/text")),
            &[],
            &BTreeMap::new(),
        )
        .unwrap(),
        &CancellationHandle::new(),
    )
    .unwrap();
    assert_eq!(text.format, BodyFormat::Text);
    assert_eq!(text.body_as_utf8(), Some("hello plain text"));

    let missing_err = execute_prepared_request_with_bin(
        &prepare_request(
            &format!("curl '{}'", server.url("/text")),
            &[],
            &BTreeMap::new(),
        )
        .unwrap(),
        Path::new("/nonexistent/missing-curl-binary"),
        &CancellationHandle::new(),
    )
    .unwrap_err();
    assert_eq!(missing_err.kind, ExecutionErrorKind::MissingCurl);
}

#[test]
fn does_not_leak_secret_in_connection_error() {
    let tpl = "curl 'http://127.0.0.1:1/unreachable' -H 'Authorization: Bearer {{secret_tok}}'";
    let prepared = prepare_request(
        tpl,
        &defs(&[("secret_tok", VariableType::Secret)]),
        &vals(&[("secret_tok", "ultra_secret_never_leak_777")]),
    )
    .unwrap();
    let err = execute_prepared_request(&prepared, &CancellationHandle::new())
        .expect_err("port 1 should refuse connection");
    assert!(!err.message.contains("ultra_secret_never_leak_777"));
}

#[test]
fn verifies_resolved_equivalence_with_curlrc_brackets_timeouts_redirects_and_reimport() {
    let server = LocalHttpServer::start(|req, stream| {
        if req.target.starts_with("/redir") {
            send_response(stream, "302 Found", &[("Location", "/final")], b"");
        } else {
            send_response(
                stream,
                "200 OK",
                &[("Content-Type", "application/json")],
                br#"{"ok":true}"#,
            );
        }
    });

    // Создаём временный `.curlrc`, который НЕ должен загружаться ни при Send, ни при Resolved.
    let fake_home =
        std::env::temp_dir().join(format!("curlforge-curlrc-test-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&fake_home);
    let curlrc = fake_home.join(".curlrc");
    std::fs::write(&curlrc, "header = \"X-Curlrc-Injected: pwned\"\n").unwrap();

    // 1. URL с квадратными и фигурными скобками + стандартные таймауты + .curlrc.
    let bracket_url = server.url("/items[1-2]{a,b}");
    let bracket_tpl = format!("curl '{bracket_url}' -H 'X-Origin: test'");
    let bracket_prep = prepare_request(&bracket_tpl, &[], &BTreeMap::new()).unwrap();
    assert!(!bracket_prep.diagnostics.is_empty());

    let bracket_resolved = bracket_prep.to_resolved_curl();
    assert!(bracket_resolved.starts_with("curl -q"));
    assert!(bracket_resolved.contains("--globoff"));
    assert!(bracket_resolved.contains("--connect-timeout '10'"));
    assert!(bracket_resolved.contains("-m '60'"));

    let out_bracket = Command::new("/bin/sh")
        .env("HOME", &fake_home)
        .arg("-c")
        .arg(format!("{bracket_resolved} -s -S"))
        .output()
        .unwrap();
    assert!(
        out_bracket.status.success(),
        "resolved bracket request failed: {}",
        String::from_utf8_lossy(&out_bracket.stderr)
    );
    let send_bracket = execute_prepared_request(&bracket_prep, &CancellationHandle::new()).unwrap();
    assert_eq!(send_bracket.status_code, 200);

    // 2. HTTP-перенаправление + пользовательский таймаут + повторный импорт Resolved.
    let redir_tpl = format!(
        "curl -L '{}' -H 'X-Step: one' --connect-timeout 3 -m 12",
        server.url("/redir")
    );
    let redir_prep = prepare_request(&redir_tpl, &[], &BTreeMap::new()).unwrap();
    let redir_resolved = redir_prep.to_resolved_curl();
    assert_eq!(redir_resolved.matches("--connect-timeout").count(), 1);
    assert_eq!(redir_resolved.matches("-m ").count(), 1);

    // Повторно импортируем скопированный Resolved обратно в CurlForge и выполняем.
    let reimported_prep = prepare_request(&redir_resolved, &[], &BTreeMap::new()).unwrap();
    assert_eq!(reimported_prep.to_resolved_curl(), redir_resolved);
    let reimported_resp =
        execute_prepared_request(&reimported_prep, &CancellationHandle::new()).unwrap();
    assert_eq!(reimported_resp.status_code, 200);
    assert_eq!(reimported_resp.num_redirects, 1);

    let out_redir = Command::new("/bin/sh")
        .env("HOME", &fake_home)
        .arg("-c")
        .arg(format!("{redir_resolved} -s -S"))
        .output()
        .unwrap();
    assert!(out_redir.status.success());

    let captured = server.captured();
    // Ни один запрос не должен содержать заголовок из `.curlrc`.
    for req in &captured {
        assert!(
            req.header_values("x-curlrc-injected").is_empty(),
            "unexpected .curlrc header in {req:?}"
        );
    }
    // Проверяем литеральную передачу `[1-2]{a,b}` в обоих запросах.
    let bracket_reqs: Vec<_> = captured
        .iter()
        .filter(|r| r.target.contains("[1-2]"))
        .collect();
    assert_eq!(bracket_reqs.len(), 2);
    assert_eq!(bracket_reqs[0].target, bracket_reqs[1].target);

    // Проверяем совпадение финальных запросов после редиректа.
    let final_reqs: Vec<_> = captured.iter().filter(|r| r.target == "/final").collect();
    assert_eq!(final_reqs.len(), 2);
    assert_eq!(
        final_reqs[0].header_values("x-step"),
        final_reqs[1].header_values("x-step")
    );

    let _ = std::fs::remove_file(&curlrc);
    let _ = std::fs::remove_dir(&fake_home);
}
