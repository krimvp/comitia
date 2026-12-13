use super::*;

#[derive(Args, Serialize)]
pub struct TaskList {
    #[command(flatten)]
    #[serde(flatten)]
    pagination: Page,
    #[arg(long, default_value = "")]
    status: String,
    #[arg(long)]
    claimable: bool,
    #[arg(long)]
    mine: bool,
    #[arg(long, default_value = "")]
    owner_session: String,
    #[arg(long, default_value = "")]
    owner_instance: String,
}

impl TaskList {
    pub fn request(mut self) -> Request {
        if self.mine && self.owner_instance.is_empty() {
            self.owner_instance = instance_id(None);
        }
        Request(
            "tasks/list",
            json!(self),
            if self.pagination.paged() {
                "task_page"
            } else {
                "tasks"
            },
        )
    }
}

#[derive(Args)]
struct Lease {
    /// Duration in seconds or with s, m or h suffix. Defaults to 5m.
    #[arg(long,value_parser=duration,conflicts_with="open_ended")]
    lease: Option<i64>,
    /// Hold until released, completed or the session ends.
    #[arg(long)]
    open_ended: bool,
    #[arg(long, default_value = "")]
    operation_id: String,
}

impl Lease {
    fn apply(self, target: &mut Value) {
        target["operation_id"] = json!(self.operation_id);
        if self.open_ended {
            target["open_ended"] = json!(true);
        }
        if let Some(duration) = self.lease {
            target["lease_seconds"] = json!(duration);
        }
    }
}

#[derive(Args)]
pub struct Claim {
    #[arg(long)]
    task_id: String,
    #[command(flatten)]
    instance: Instance,
    #[command(flatten)]
    lease: Lease,
}

impl Claim {
    pub fn request(self) -> Request {
        let mut body = json!({"task_id":self.task_id,"claim_instance":self.instance.value()});
        self.lease.apply(&mut body);
        Request("tasks/claim", body, "claim")
    }
}

#[derive(Args)]
pub struct Recover {
    #[arg(long)]
    task_id: String,
    #[arg(long)]
    lease_version: i64,
    #[command(flatten)]
    instance: Instance,
}

impl Recover {
    pub fn request(self) -> Request {
        Request(
            "tasks/recover",
            json!({"task_id":self.task_id,"claim_instance":self.instance.value(),"lease_version":self.lease_version}),
            "claim",
        )
    }
}

#[derive(Args)]
pub(super) struct Token {
    /// Prefer --claim-token-file to avoid exposing the token in process arguments.
    #[arg(long, conflicts_with = "claim_token_file")]
    claim_token: Option<String>,
    /// A private regular file containing only the current claim token.
    #[arg(long)]
    claim_token_file: Option<PathBuf>,
}

impl Token {
    pub(super) fn read(self) -> Result<Option<String>, Error> {
        match self.claim_token_file.as_deref() {
            Some(path) => crate::runtime::read_secret(path)
                .map(Some)
                .map_err(|_| Error::Invalid),
            None => Ok(self.claim_token),
        }
    }
}

#[derive(Args)]
pub struct Finish {
    #[arg(long)]
    task_id: String,
    #[arg(long)]
    lease_version: i64,
    #[command(flatten)]
    token: Token,
}

impl Finish {
    pub fn value(self) -> Result<Value, Error> {
        Ok(
            json!({"task_id":self.task_id,"lease_version":self.lease_version,"claim_token":self.token.read()?.unwrap_or_default()}),
        )
    }
}

#[derive(Args)]
pub struct Renew {
    #[command(flatten)]
    finish: Finish,
    #[command(flatten)]
    lease: Lease,
}

impl Renew {
    pub fn request(self) -> Result<Request, Error> {
        let mut body = self.finish.value()?;
        self.lease.apply(&mut body);
        Ok(Request("tasks/renew", body, "claim"))
    }
}

#[derive(Args)]
pub struct Outcome {
    #[command(flatten)]
    finish: Finish,
    #[arg(long)]
    reason: String,
    #[arg(long, default_value = "")]
    operation_id: String,
}

impl Outcome {
    pub fn value(self) -> Result<Value, Error> {
        let mut body = self.finish.value()?;
        body["reason"] = json!(self.reason);
        body["operation_id"] = json!(self.operation_id);
        Ok(body)
    }
}
