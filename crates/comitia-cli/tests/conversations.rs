use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use tempfile::{NamedTempFile, TempDir};

const BIN: &str = env!("CARGO_BIN_EXE_comitia");
const ALIAS: &str = env!("CARGO_BIN_EXE_comitia-rs");

struct Fixture {
    dir: TempDir,
    owner: String,
    cid: String,
}

struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn output(cmd: &mut Command, code: i32) -> Value {
    let result = cmd.output().unwrap();
    // Never print process output or command arguments containing tokens.
    assert_eq!(result.status.code(), Some(code));
    if code == 0 {
        assert!(result.stderr.is_empty());
        serde_json::from_slice(&result.stdout).unwrap()
    } else {
        assert!(result.stdout.is_empty());
        let error: Value = serde_json::from_slice(&result.stderr).unwrap();
        assert!(!error.to_string().contains("secret-marker"));
        error
    }
}

impl Fixture {
    fn new() -> Self {
        let mut f = Self {
            dir: tempfile::tempdir().unwrap(),
            owner: String::new(),
            cid: String::new(),
        };
        let result = output(
            f.local().env("COMITIA_BOOTSTRAP_CREDENTIAL", "test").args([
                "bootstrap",
                "--ttl",
                "1h30m",
            ]),
            0,
        );
        f.owner = result["credential"]["Token"].as_str().unwrap().to_owned();
        let ws = f.run(&["workspace-create", "--name", "team"]);
        let context = f.run(&[
            "context-create",
            "--name",
            "release",
            "--workspace-id",
            ws["ID"].as_str().unwrap(),
        ]);
        f.cid = context["ID"].as_str().unwrap().to_owned();
        f
    }

    fn local(&self) -> Command {
        let mut command = Command::new(BIN);
        command
            .env_clear()
            .env("COMITIA_DB", self.dir.path().join("db"))
            .env("COMITIA_SERVER_URL", "")
            .env("COMITIA_CREDENTIAL", &self.owner);
        command
    }

    fn run(&self, args: &[&str]) -> Value {
        output(self.local().args(args), 0)
    }

    fn serve(&self) -> (Daemon, String) {
        let mut daemon = Daemon(
            self.local()
                .env_remove("COMITIA_CREDENTIAL")
                .args(["serve", "--listen", "127.0.0.1:0"])
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut address = String::new();
        BufReader::new(daemon.0.stderr.as_mut().unwrap())
            .read_line(&mut address)
            .unwrap();
        let bound = address
            .trim()
            .strip_prefix("listen=\"")
            .unwrap()
            .strip_suffix('"')
            .unwrap();
        (daemon, format!("http://{bound}"))
    }
}

#[test]
fn installer_delegation_permissions_and_revocation() {
    let f = Fixture::new();
    let cid = &f.cid;
    let child = f.run(&["context-create", "--parent-id", cid, "--name", "private"]);
    let other = child["ID"].as_str().unwrap();
    let delegated = f.run(&[
        "delegate",
        "--name",
        "reader",
        "--ttl",
        "600s",
        "--context-id",
        cid,
        "--permissions",
        "read",
        "--grant-ttl",
        "9m",
    ]);
    let token = delegated["credential"]["Token"].as_str().unwrap();
    let sid = delegated["credential"]["Session"]["ID"].as_str().unwrap();
    let reader = || {
        let mut cmd = f.local();
        cmd.env("COMITIA_CREDENTIAL", token);
        cmd
    };
    assert_eq!(delegated["grants"][0]["ContextID"], *cid);
    assert_eq!(
        output(reader().args(["context-list", "--limit", "1"]), 0)[0]["ID"],
        *cid
    );
    output(
        reader().args([
            "credential-check",
            "--context-id",
            cid,
            "--permissions",
            "read",
        ]),
        0,
    );
    output(
        reader().args([
            "credential-check",
            "--context-id",
            cid,
            "--permissions",
            "read,write",
        ]),
        4,
    );
    output(reader().args(["context-get", "--context-id", other]), 4);
    let grant = f.run(&[
        "grant",
        "--session-id",
        sid,
        "--context-id",
        other,
        "--ttl",
        "60s",
    ]);
    assert_eq!(grant["ContextID"], other);
    output(reader().args(["context-get", "--context-id", other]), 0);
    f.run(&["grant-revoke", "--grant-id", grant["ID"].as_str().unwrap()]);
    output(reader().args(["context-get", "--context-id", other]), 4);
    f.run(&["revoke", "--session-id", sid]);
    output(reader().arg("context-list"), 3);
    let multi = f.run(&[
        "delegate",
        "--grant",
        &format!("{cid}:read:2m"),
        "--grant",
        &format!("{other}:read:1m"),
    ]);
    assert_eq!(multi["grants"].as_array().unwrap().len(), 2);
}

#[test]
fn remote_facilitator_and_observer_and_pinned_credentials() {
    let f = Fixture::new();
    let (_daemon, url) = f.serve();
    let remote = |token: &str| {
        let mut cmd = Command::new(BIN);
        cmd.env_clear()
            .env("COMITIA_SERVER_URL", &url)
            .env("COMITIA_CREDENTIAL", token);
        cmd
    };
    let grant = |role: &str| {
        output(
            remote(&f.owner).args([
                "context-assign",
                "--context-id",
                &f.cid,
                "--name",
                role,
                "--role",
                role,
            ]),
            0,
        )
    };
    let observer = grant("observer");
    let facilitator = grant("facilitator");
    let reader = observer["token"].as_str().unwrap();
    let status = output(remote(&f.owner).arg("storage-status"), 0);
    assert_eq!(status["write_ready"], true);
    assert_eq!(status["write_attempts"], 3);
    output(remote(reader).arg("storage-status"), 4);
    let server = output(remote(reader).arg("server-info"), 0);
    assert!(
        server["features"]
            .as_array()
            .unwrap()
            .contains(&json!("storage_status"))
    );
    let human = facilitator["token"].as_str().unwrap();
    let send = [
        "send",
        "--context-id",
        &f.cid,
        "--dedupe-key",
        "review",
        "--body",
        "Check release notes",
        "--recipient-session-id",
        observer["grant"]["session_id"].as_str().unwrap(),
    ];
    output(remote(reader).args(send), 4);
    let message = output(remote(human).args(send), 0);
    assert_eq!(message["Body"], "Check release notes");
    let replay = output(
        remote(reader).args([
            "wait",
            "--context-id",
            &f.cid,
            "--timeout-seconds",
            "0",
            "--page",
        ]),
        0,
    );
    assert_eq!(replay["messages"][0]["ID"], message["ID"]);
    output(
        remote("secret-marker").args(["context-list", "--server-url", "http://127.0.0.1:1"]),
        1,
    );
    let mut alias = Command::new(ALIAS);
    let canonical = output(
        alias.env_clear().env("COMITIA_CREDENTIAL", reader).args([
            "--server-url",
            &url,
            "replay",
            "--context-id",
            &f.cid,
        ]),
        0,
    );
    assert_eq!(canonical[0]["id"], message["ID"]);
}

#[test]
fn private_lease_file_recovery_and_fencing() {
    let f = Fixture::new();
    let t = f.run(&["task-create", "--context-id", &f.cid, "--title", "release"]);
    let id = t["ID"].as_str().unwrap();
    let claim = f.run(&[
        "task-claim",
        "--task-id",
        id,
        "--lease",
        "60s",
        "--agent-instance",
        "worker",
    ]);
    assert_eq!(claim["Task"]["LeaseVersion"], 1);
    let conflict = output(f.local().args(["task-claim", "--task-id", id]), 6);
    assert_eq!(conflict, json!({"error":"conflict"}));
    output(
        f.local().args([
            "task-recover",
            "--task-id",
            id,
            "--lease-version",
            "1",
            "--agent-instance",
            "different",
        ]),
        6,
    );
    let new = f.run(&[
        "task-recover",
        "--task-id",
        id,
        "--lease-version",
        "1",
        "--agent-instance",
        "worker",
    ]);
    assert!(claim["Token"] != new["Token"]);
    let mut file = NamedTempFile::new().unwrap();
    writeln!(file, "{}", new["Token"].as_str().unwrap()).unwrap();
    let path = file.path().to_str().unwrap();
    let renewed = f.run(&[
        "task-renew",
        "--task-id",
        id,
        "--lease-version",
        "1",
        "--claim-token-file",
        path,
        "--open-ended",
    ]);
    assert_eq!(renewed["Task"]["LeaseVersion"], 2);
    output(
        f.local().args([
            "task-complete",
            "--task-id",
            id,
            "--lease-version",
            "1",
            "--claim-token-file",
            path,
        ]),
        6,
    );
    std::fs::write(path, renewed["Token"].as_str().unwrap()).unwrap();
    let complete = f.run(&[
        "task-complete",
        "--task-id",
        id,
        "--lease-version",
        "2",
        "--claim-token-file",
        path,
    ]);
    assert_eq!(complete["Status"], "completed");
    assert_eq!(
        f.run(&["task-list", "--context-id", &f.cid, "--page"])["tasks"][0]["ID"],
        id
    );
}

#[test]
fn scoped_cursors_and_envelope_files() {
    let f = Fixture::new();
    let mut file = NamedTempFile::new().unwrap();
    writeln!(
        file,
        "{}",
        json!({"schema":"comitia.discussion.v1","payload":{}})
    )
    .unwrap();
    let args = [
        "send",
        "--context-id",
        &f.cid,
        "--body",
        "Review",
        "--dedupe-key",
        "once",
        "--envelope-file",
        file.path().to_str().unwrap(),
    ];
    let worker = || {
        let mut cmd = f.local();
        cmd.env("COMITIA_AGENT_INSTANCE", "worker");
        cmd
    };
    let sent = output(worker().args(args), 0);
    assert_eq!(sent["Sequence"], 1);
    output(
        worker().args(["ack", "--context-id", &f.cid, "--sequence", "1"]),
        0,
    );
    assert_eq!(
        output(worker().args(["cursor", "--context-id", &f.cid]), 0)["sequence"],
        1
    );
    assert_eq!(
        output(
            worker().args(["cursor", "--context-id", &f.cid, "--agent-instance", ""]),
            0
        )["sequence"],
        0
    );
    assert_eq!(
        output(
            worker().args(["replay", "--context-id", &f.cid, "--from-cursor"]),
            0
        ),
        json!([])
    );
    std::fs::write(
        file.path(),
        br#"{"schema":"secret-marker","schema":"duplicate"}"#,
    )
    .unwrap();
    output(worker().args(args), 2);
}
