//! Exercise the actual submit/retry path against an isolated loopback Host.
use serde_json::{json, Value};
use std::path::Path;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

async fn host(listener: TcpListener, case: &'static str) {
    let mut events = vec![];
    let mut delivery = Value::Null;
    let mut handed_off = false;
    for (kind, text) in [
        ("claimed", ""),
        ("observation", "old"),
        ("complete", "old summary"),
    ] {
        events.push(json!({"event_id":events.len()+1,"work_id":1,"kind":kind,
            "epoch":1,"agent":"m:w","content":text}));
    }
    loop {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(&mut stream);
        let mut request = String::new();
        reader.read_line(&mut request).await.unwrap();
        let mut len = 0;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            if line.trim().is_empty() {
                break;
            }
            if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
                len = value.trim().parse().unwrap();
            }
        }
        let mut buf = vec![0; len];
        reader.read_exact(&mut buf).await.unwrap();
        let body: Value = if len == 0 {
            Value::Null
        } else {
            serde_json::from_slice(&buf).unwrap()
        };
        let response = if request.starts_with("GET /api/health ") {
            json!({"member_id":"m"})
        } else if request.starts_with("GET /api/research/projects") {
            json!({"projects":[{"project_id":"parity-725","status":"active","version":"v1",
                "binding_status":"configured","task_bindings":[{"task_id":"T","enabled":true,
                "allowed_work_types":["exploration"],"max_concurrent":1,"node_scope":[]}]}]})
        } else if request.starts_with("GET /api/research/closeout/deliveries") {
            if request.contains("after_delivery_id=9") {
                json!({"deliveries":[delivery],"has_more":false})
            } else {
                json!({"deliveries":[],"has_more":true,"next_after_delivery_id":9})
            }
        } else if request.starts_with("POST /api/research/closeout/delivery-blocker") {
            json!({"blocked":false})
        } else if request.starts_with("POST /api/research/closeout/deliveries") {
            delivery = body;
            delivery["member_id"] = json!("m");
            delivery["delivery_id"] = json!(10);
            delivery["status"] = json!(if case=="withdrawn" {"retracted"} else {"delivered_pending_review"});
            if case == "mismatch" { delivery["event_ids"] = json!([1,2,3]); }
            if case == "empty" { json!({}) } else { json!({"delivery":delivery}) }
        } else {
            let args = &body["params"]["arguments"];
            let result = match body["params"]["name"].as_str().unwrap() {
                "list_exploration" => {
                    let since = args["since_id"].as_u64().unwrap();
                    let page:Vec<_> = events.iter().filter(|e| e["event_id"].as_u64().unwrap()>since)
                        .cloned().map(|mut e| {
                            let text = e["content"].as_str().unwrap();
                            e["content"] = json!(format!("<PM_UNTRUSTED_a>\n{text}\n</PM_UNTRUSTED_a>"));
                            e
                        }).collect();
                    json!({"events":page, "untrusted_data_delimiter":"PM_UNTRUSTED_a",
                        "orders":[{"work_id":1,"task_id":"T","node_id":"N","direction":"A","version":7,
                        "epoch":1,"operator":"m","agent":"m:w","status":if handed_off {"OPEN"} else {"LEASED"}}]})
                }
                "read_exploration_context" => json!({"target":{"node_id":"N","version":7}}),
                "publish_exploration" => {
                    let event = json!({"event_id":events.len()+1,"work_id":1,"epoch":1,"agent":"m:w",
                        "kind":args["category"],"content":args["content"]});
                    events.push(event.clone());
                    if event["kind"] == "handoff" {
                        handed_off = true;
                        if case == "disconnect" {continue;}
                    }
                    event
                }
                op => panic!("unexpected operation {op}"),
            };
            json!({"jsonrpc":"2.0","id":body["id"],"result":{"content":[{"type":"text","text":result.to_string()}]}})
        }.to_string();
        let wire = format!(
            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{response}",
            response.len()
        );
        stream.write_all(wire.as_bytes()).await.unwrap();
    }
}

async fn worker(dir: &Path, server: &str, command: &str, extra: &[&str]) -> Result<Value, String> {
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_closeout-worker"));
    cmd.current_dir(dir)
        .env("NO_PROXY", "127.0.0.1")
        .env("no_proxy", "127.0.0.1")
        .args([
            command,
            "--server",
            server,
            "--instance-id",
            "m:w",
            "--state-dir",
            ".",
            "--token-file",
            "fixture",
        ]);
    if command == "submit" {
        cmd.args([
            "--work-id",
            "1",
            "--epoch",
            "1",
            "--allow-write",
            "--evidence-file",
            "evidence",
        ]);
    }
    let out = cmd.args(extra).output().await.unwrap();
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    Ok(serde_json::from_slice(&out.stdout).unwrap())
}

async fn fixture(case: &'static str) -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("fixture"), "fixture").unwrap();
    std::fs::write(dir.path().join("evidence"), "fresh evidence").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(host(listener, case));
    (dir, server)
}

#[tokio::test]
async fn only_reuse_matching_evidence_and_prefer_server_over_stale_cache() {
    let (tmp, url) = fixture("normal").await;
    let dir = tmp.path();
    let first = worker(dir, &url, "submit", &["--no-handoff"])
        .await
        .unwrap();
    let retry = worker(dir, &url, "submit", &[]).await.unwrap();
    for result in [first, retry] {
        assert_eq!(result["item"]["observation_event"], 4);
        assert_eq!(result["item"]["complete_event"], 5);
    }
    let cached = worker(dir, &url, "discover", &["--local-ledger-only"])
        .await
        .unwrap();
    assert_eq!(cached["orders"][0]["claimable"], false);
    let online = worker(dir, &url, "discover", &[]).await.unwrap();
    assert_eq!(online["orders"][0]["claimable"], true);
}

#[tokio::test]
async fn invalid_receipts_do_not_release_the_lease() {
    for case in ["withdrawn", "empty", "mismatch"] {
        let (tmp, url) = fixture(case).await;
        let error = worker(tmp.path(), &url, "submit", &[]).await.unwrap_err();
        assert!(error.contains("server receipt"), "{error}");
        let order = worker(tmp.path(), &url, "discover", &[]).await.unwrap();
        assert_eq!(order["orders"][0]["status"], "LEASED");
    }
}

#[tokio::test]
async fn submit_reconciles_a_lost_handoff_response_after_lease_release() {
    let (tmp, url) = fixture("disconnect").await;
    assert!(worker(tmp.path(), &url, "submit", &[]).await.is_err());
    let retry = worker(tmp.path(), &url, "submit", &[]).await.unwrap();
    assert_eq!(retry["recovered"], true);
    assert_eq!(retry["item"]["status_after_handoff"], "OPEN");
    let ledger =
        pm_tools::closeout_ledger::SharedLedger::load(&tmp.path().join("shared-ledger.json"))
            .unwrap();
    assert_eq!(ledger.deliveries.len(), 1);
    assert_eq!(ledger.deliveries[0].event_ids, [1, 4, 5, 6]);
}
