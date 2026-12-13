use super::*;
use axum::{Router, response::Redirect};
use comitia_config::{Config, Database};
use comitia_service::{Service, Store};
use serde_json::json;
use tokio::{net::TcpListener, task::JoinHandle};

struct Fixture {
    _directory: tempfile::TempDir,
    task: JoinHandle<()>,
    url: String,
    token: String,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        production: false,
        database: Database::Sqlite {
            path: dir.path().join("comitia.db"),
        },
    };
    let service = Service::new(Store::open(&config, true).await.unwrap());
    let owner = service.bootstrap("owner", 7200).await.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let routes = Router::new()
        .fallback(server::handle)
        .with_state((service, comitia_telemetry::Telemetry::default()));
    let task = tokio::spawn(async move {
        axum::serve(listener::Bounded::new(listener), routes)
            .await
            .unwrap()
    });
    Fixture {
        _directory: dir,
        task,
        url,
        token: owner["credential"]["Token"].as_str().unwrap().to_owned(),
    }
}

#[tokio::test]
async fn public_probes_and_protected_posts_have_safe_headers() {
    let app = fixture().await;
    let client = Client::builder().no_proxy().build().unwrap();
    for path in ["healthz", "readyz"] {
        let res = client
            .get(format!("{}/{path}", app.url))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 200);
        assert_eq!(res.json::<Value>().await.unwrap(), json!({"ok":true}));
    }
    let endpoint = format!("{}/v1/contexts/list", app.url);
    for req in [
        client.post(&endpoint),
        client
            .post(&endpoint)
            .bearer_auth(&app.token)
            .bearer_auth(&app.token),
        client
            .post(&endpoint)
            .header("Authorization", "Bearer bad token"),
    ] {
        let res = req.json(&json!({})).send().await.unwrap();
        assert_eq!(res.status(), 401);
        let headers = res.headers();
        assert_eq!(headers["x-content-type-options"], "nosniff");
        assert_eq!(headers["referrer-policy"], "no-referrer");
        assert_eq!(headers["cache-control"], "no-store");
        assert_eq!(headers["www-authenticate"], "Bearer realm=\"comitia\"");
        let id = headers["x-request-id"].to_str().unwrap().to_owned();
        assert_eq!(id.len(), 32);
        let body = res.json::<Value>().await.unwrap();
        assert_eq!(body["request_id"], id);
        assert_eq!(body["code"], "unauthenticated");
    }
    let res = client
        .post(format!("{}/v1/bootstrap", app.url))
        .bearer_auth(&app.token)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 404);
}

#[tokio::test]
async fn strict_wire_and_alias_checks() {
    let app = fixture().await;
    let client = Client::builder().no_proxy().build().unwrap();
    let endpoint = format!("{}/v1/contexts/create", app.url);
    for input in [
        r#"{"create_context":{"name":"first","Name":"second"}}"#.to_string(),
        r#"{"create_context":{"name":"first","n\u0061me":"second"}}"#.to_string(),
        "{}{}".to_string(),
        " ".repeat(wire::MAX_BODY + 1),
    ] {
        let res = client
            .post(&endpoint)
            .bearer_auth(&app.token)
            .header("content-type", "application/json")
            .body(input)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 400);
    }
    let ws = super::client(
        &app.url,
        &app.token,
        "workspaces/create",
        json!({"name":"work"}),
    )
    .await
    .unwrap();
    let res = client
        .post(&endpoint)
        .bearer_auth(&app.token)
        .json(&json!({"create_context":{"Name":"discussion","WorkspaceID":ws["workspace"]["id"]}}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let ctx = res.json::<Value>().await.unwrap();
    assert_eq!(ctx["context"]["Name"], "discussion");
    assert!(ctx["context"]["ID"].is_string());
    let canonical = super::client(&app.url, &app.token, "contexts/list", json!({}))
        .await
        .unwrap();
    assert_eq!(ctx["context"]["ID"], canonical["contexts"][0]["id"]);
}

#[tokio::test]
async fn remote_refuses_insecure_or_ambiguous_destinations_and_redirects() {
    for url in [
        "http://example.test",
        "http://localhost",
        "https://user:pw@example.test",
        "https://example.test/v1",
        "https://example.test/?q",
        "https://example.test/#fragment",
    ] {
        assert!(Remote::new(url, "token").is_err());
    }
    let app = fixture().await;
    let location = format!("{}/v1/contexts/list", app.url);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let routes = Router::new().fallback(move || async move { Redirect::temporary(&location) });
    let task = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    assert_eq!(
        client(&url, &app.token, "contexts/list", json!({})).await,
        Err(Error::Internal)
    );
    task.abort();
}

#[tokio::test]
async fn mcp_bounds_frames_rejects_bad_ids_and_uses_fixed_session() {
    let app = fixture().await;
    let remote = Remote::new(&app.url, &app.token).unwrap();
    let mut frames = "x".repeat(wire::MAX_BODY + 20);
    frames.push('\n');
    for message in [
        json!({"method":"notifications/initialized"}),
        json!({"method":"ping","id":[]}),
        json!({"method":"tools/call","id":1,"params":{"name":"list_contexts","arguments":{"credential":"ignored"}}}),
        json!({"method":"tools/call","id":2,"params":{"name":"list_contexts","arguments":{}}}),
        json!({"method":"tools/call","id":3,"params":{"name":"bootstrap"}}),
    ] {
        let mut frame = message;
        frame["jsonrpc"] = json!("2.0");
        frames.push_str(&frame.to_string());
        frames.push('\n');
    }
    let mut out = Vec::new();
    mcp::run(&remote, frames.as_bytes(), &mut out, None)
        .await
        .unwrap();
    let replies = std::str::from_utf8(&out).unwrap();
    assert!(!replies.contains(&app.token));
    let out: Vec<Value> = replies
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(out.len(), 5);
    assert_eq!(out[0]["error"]["code"], -32600);
    assert_eq!(out[1]["error"]["code"], -32600);
    assert_eq!(out[2]["result"]["isError"], true);
    assert_eq!(out[3]["result"]["structuredContent"]["result"], json!([]));
    assert_eq!(out[4]["error"]["code"], -32602);
}

#[tokio::test]
async fn inspector_serves_only_static_assets_under_same_origin_policy() {
    let app = fixture().await;
    let client = Client::builder().no_proxy().build().unwrap();
    for path in [
        "/",
        "/ui/",
        "/ui/app.js",
        "/actions.mjs",
        "/style.css",
        "/ui/OFL.txt",
    ] {
        let res = client
            .get(format!("{}{path}", app.url))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 200);
        let headers = res.headers();
        assert_eq!(headers["x-frame-options"], "DENY");
        assert_eq!(headers["cache-control"], "no-store");
        let csp = headers["content-security-policy"].to_str().unwrap();
        for policy in [
            "default-src 'none'",
            "connect-src 'self'",
            "form-action 'none'",
            "frame-ancestors 'none'",
        ] {
            assert!(csp.contains(policy));
        }
        assert!(!res.text().await.unwrap().contains(&app.token));
    }
    for path in [
        "/ui/README.md",
        "/ui/%2E%2E/Cargo.toml",
        "/ui/app.js?query=ignored",
    ] {
        let res = client
            .get(format!("{}{path}", app.url))
            .send()
            .await
            .unwrap();
        assert!(!res.status().is_success());
    }
}

#[tokio::test]
async fn http_mcp_verifies_every_frame_and_never_issues_files() {
    let app = fixture().await;
    let client = Client::builder().no_proxy().build().unwrap();
    let url = format!("{}/mcp", app.url);
    let list = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
    let request = || client.post(&url).bearer_auth(&app.token);
    assert_eq!(
        client.post(&url).json(&list).send().await.unwrap().status(),
        401
    );
    assert_eq!(
        client
            .post(format!("{url}/secret"))
            .json(&list)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        request()
            .header("Origin", "https://example.invalid")
            .json(&list)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        request()
            .header("mcp-protocol-version", "unknown")
            .json(&list)
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    let rpc = |id, name: &str, args: Value| json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}});
    let post = |frame: Value| {
        let req = request().json(&frame);
        async move { req.send().await.unwrap().json::<Value>().await.unwrap() }
    };
    let tools = post(list.clone()).await;
    let tools = tools["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|t| t["name"] == "list_contexts"));
    assert!(!tools.iter().any(|t| t["name"] == "delegate_session"));
    assert_eq!(
        post(rpc(2, "delegate_session", json!({}))).await["error"]["code"],
        -32602
    );
    assert_eq!(
        post(rpc(3, "list_contexts", json!({}))).await["result"]["structuredContent"]["result"],
        json!([])
    );
    let notice = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
    assert_eq!(request().json(&notice).send().await.unwrap().status(), 202);
    let logs = super::client(&app.url, &app.token, "audit/list", json!({}))
        .await
        .unwrap();
    let sid = &logs["events"][0]["session_id"];
    super::client(
        &app.url,
        &app.token,
        "sessions/revoke",
        json!({"session_id":sid}),
    )
    .await
    .unwrap();
    assert_eq!(request().json(&list).send().await.unwrap().status(), 401);
}
