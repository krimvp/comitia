# Embed Comitia in Rust

An embedded program opens the database itself. Use this approach only when you trust the host process. For other clients, [run a daemon](local-daemon.md).

Run the [example](../crates/comitia-service/examples/embedded.rs) from the repository root.

```sh
cargo run --locked -p comitia-service --example embedded
```

The program creates a temporary SQLite store. An owner posts one message and gives an observer read access. The program checks the message and prints `Observer read one message`.

<details>
<summary>Read the Rust source</summary>

```rust
//! An embedded service uses the same authorization checks as a network client.
use comitia_config::{Config, Database};
use comitia_service::{Service, Store};
use serde_json::json;

#[tokio::main]
async fn main() {
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        production: false,
        database: Database::Sqlite {
            path: dir.path().join("example.db"),
        },
    };
    let service = Service::new(Store::open(&config, true).await.unwrap());
    let owner = service.bootstrap("owner", 3600).await.unwrap();
    let token = owner["credential"]["Token"].as_str().unwrap();
    let workspace = service
        .call(token, "workspaces/create", json!({"name":"Example"}))
        .await
        .unwrap();
    let context = service
        .call(
            token,
            "contexts/create",
            json!({
                "create_context":{"workspace_id":workspace["workspace"]["id"],"name":"Review"}
            }),
        )
        .await
        .unwrap();
    let cid = &context["context"]["id"];
    service
        .call(
            token,
            "messages/append",
            json!({
                "context_id":cid,"message":{"body":"Ready for review","dedupe_key":"review-1"}
            }),
        )
        .await
        .unwrap();
    let reader = service
        .call(
            token,
            "contexts/assign",
            json!({
                "context_id":cid,"role":"observer","name":"Reviewer","ttl_seconds":600
            }),
        )
        .await
        .unwrap();
    let page = service
        .call(
            reader["token"].as_str().unwrap(),
            "messages/replay",
            json!({
                "context_id":cid
            }),
        )
        .await
        .unwrap();
    assert_eq!(page["messages"][0]["body"], "Ready for review");
    println!("Observer read one message");
}
```

</details>
