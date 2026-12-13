use super::*;
use crate::runtime::Endpoint;
use std::{
    io::{Read, Write},
    path::Path,
};

fn read_file(path: &Path, limit: u64) -> Result<Vec<u8>, Error> {
    let file: Box<dyn Read> = if path == Path::new("-") {
        Box::new(std::io::stdin())
    } else {
        Box::new(std::fs::File::open(path).map_err(|_| Error::Invalid)?)
    };
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Invalid)?;
    if bytes.len() as u64 > limit {
        return Err(Error::Invalid);
    }
    Ok(bytes)
}

pub(super) fn file_json(path: &Path, limit: u64) -> Result<Value, Error> {
    let value = comitia_http::decode_request(&read_file(path, limit)?)?;
    if !value.is_object() {
        return Err(Error::Invalid);
    }
    Ok(value)
}

#[derive(Args)]
pub struct Send {
    #[arg(long)]
    context_id: String,
    #[arg(long)]
    dedupe_key: String,
    #[arg(long, conflicts_with = "body_file")]
    body: Option<String>,
    /// Read verbatim UTF-8 from a file or - for stdin.
    #[arg(long)]
    body_file: Option<PathBuf>,
    /// Read an envelope JSON object from a file or - for stdin.
    #[arg(long)]
    envelope_file: Option<PathBuf>,
    #[arg(long)]
    recipient_session_id: Vec<String>,
    #[arg(long)]
    recipient_instance: Vec<String>,
    #[command(flatten)]
    instance: Instance,
    #[command(flatten)]
    token: tasks::Token,
    #[arg(long)]
    lease_version: Option<i64>,
}

impl Send {
    pub fn request(self) -> Result<Request, Error> {
        if self.body_file.as_deref() == Some(Path::new("-")) && self.envelope_file == self.body_file
        {
            return Err(Error::Invalid);
        }
        let body = match self.body_file {
            Some(path) => {
                String::from_utf8(read_file(&path, 1 << 20)?).map_err(|_| Error::Invalid)?
            }
            None => self.body.unwrap_or_default(),
        };
        let envelope = self
            .envelope_file
            .map(|p| file_json(&p, 65536))
            .transpose()?;
        if body.is_empty() && envelope.is_none() {
            return Err(Error::Invalid);
        }
        let fence = match (self.token.read()?, self.lease_version) {
            (None, None) => Value::Null,
            (Some(token), Some(version)) => {
                let task = envelope
                    .as_ref()
                    .and_then(|e| e["task_id"].as_str())
                    .ok_or(Error::Invalid)?;
                json!({"task_id":task,"claim_token":token,"lease_version":version})
            }
            _ => return Err(Error::Invalid),
        };
        Ok(Request(
            "messages/append",
            json!({"context_id":self.context_id,
            "message":{"dedupe_key":self.dedupe_key,"body":body,"envelope":envelope,
            "recipient_session_ids":self.recipient_session_id,"recipient_instances":self.recipient_instance,
            "agent_instance":self.instance.value(),"task_fence":fence}}),
            "message",
        ))
    }
}

#[derive(Args, Serialize)]
struct Filters {
    #[arg(long)]
    context_id: String,
    #[arg(long)]
    #[serde(skip)]
    agent_instance: Option<String>,
    #[arg(long, default_value_t = 100)]
    limit: usize,
    #[arg(long, default_value_t = 0)]
    max_bytes: usize,
    #[arg(long, default_value = "")]
    for_instance: String,
    #[arg(long, default_value = "")]
    from_instance: String,
    #[arg(long, default_value = "")]
    from_session: String,
    #[arg(long)]
    strict_recipients: bool,
    #[arg(long)]
    exclude_self: bool,
    #[arg(long, default_value = "")]
    task_id: String,
    #[arg(long, default_value = "")]
    reply_to: String,
    #[arg(long, default_value = "")]
    thread_id: String,
    #[arg(long = "schema")]
    schemas: Vec<String>,
}

impl Filters {
    fn body(self) -> Value {
        let mut body = json!(self);
        body["agent_instance"] = json!(instance_id(self.agent_instance));
        body
    }
}

#[derive(Args)]
pub struct Replay {
    #[command(flatten)]
    filters: Filters,
    #[arg(long, conflicts_with = "from_cursor")]
    after: Option<i64>,
    #[arg(long)]
    from_cursor: bool,
    #[arg(long)]
    page: bool,
}

impl Replay {
    pub fn request(self, timeout: Option<f64>) -> Result<Request, Error> {
        let mut body = self.filters.body();
        body["from_cursor"] = json!(self.from_cursor);
        body["after"] = json!(self.after.unwrap_or_default());
        body["page"] = json!(self.page);
        let route = if let Some(seconds) = timeout {
            if !seconds.is_finite() || seconds < 0. {
                return Err(Error::Invalid);
            }
            body["timeout_seconds"] = json!(seconds);
            "messages/wait"
        } else {
            "messages/replay"
        };
        Ok(Request(
            route,
            body,
            if self.page { "page" } else { "messages" },
        ))
    }
}

#[derive(Args)]
pub struct Watch {
    #[command(flatten)]
    filters: Filters,
    #[arg(long, default_value_t = 30.)]
    timeout_seconds: f64,
    /// Print full records. Requires --manual-ack.
    #[arg(long, requires = "manual_ack")]
    json_lines: bool,
    #[arg(long, alias = "no-ack")]
    manual_ack: bool,
}

// Only reissue idempotent cursor reads, waits and acknowledgements. In
// particular, finish a pending acknowledgement before requesting a new page.
async fn watch_call(endpoint: &Endpoint<'_>, route: &str, body: &Value) -> Result<Value, Error> {
    use std::time::Duration;
    let mut delay = Duration::from_millis(250);
    loop {
        match endpoint.call(route, body.clone()).await {
            Err(Error::Internal) => {
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(Duration::from_secs(5));
            }
            result => return result,
        }
    }
}

impl Watch {
    pub async fn run(self, endpoint: &Endpoint<'_>, v1: bool) -> Result<(), Error> {
        if !self.timeout_seconds.is_finite() || self.timeout_seconds <= 0. {
            return Err(Error::Invalid);
        }
        let mut body = self.filters.body();
        body["timeout_seconds"] = json!(self.timeout_seconds);
        body["page"] = json!(true);
        let mut cursor =
            json!({"context_id":body["context_id"],"agent_instance":body["agent_instance"]});
        let current = watch_call(endpoint, "messages/cursor", &cursor).await?;
        let mut after = current["cursor"].as_i64().ok_or(Error::Internal)?;
        loop {
            body["after"] = json!(after);
            let result = watch_call(endpoint, "messages/wait", &body).await?;
            let page = &result["page"];
            for message in page["messages"].as_array().ok_or(Error::Internal)? {
                let text = if self.json_lines {
                    if v1 {
                        comitia_http::legacy_response("messages/get",json!({"message":message}))?["message"].to_string()
                    } else {
                        message.to_string()
                    }
                } else {
                    let display = |s: &Value| {
                        s.as_str()
                            .unwrap_or("-")
                            .lines()
                            .next()
                            .unwrap_or("")
                            .escape_debug()
                            .to_string()
                    };
                    format!(
                        "{}\t{}\t{}\t{}",
                        message["sequence"],
                        display(&message["agent_instance"]["id"]),
                        display(&message["envelope"]["schema"]),
                        display(&message["body"])
                    )
                };
                let mut output = std::io::stdout().lock();
                writeln!(output, "{text}")
                    .and_then(|_| output.flush())
                    .map_err(|_| Error::Internal)?;
            }
            let next = page["scanned_through"].as_i64().ok_or(Error::Internal)?;
            if next > after {
                after = next;
                if !self.manual_ack {
                    cursor["after"] = json!(after);
                    watch_call(endpoint, "messages/ack", &cursor).await?;
                }
            }
        }
    }
}
