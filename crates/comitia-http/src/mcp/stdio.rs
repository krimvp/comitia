//! One writer preserves JSON lines. A long-lived listen request must not
//! prevent the next call (in particular cancellation) from being read.
use super::*;
use futures_util::{
    StreamExt,
    future::select_all,
    stream::{self, BoxStream},
};

type Streams<'a> = Vec<(Value, BoxStream<'a, Value>)>;

async fn read_frame(
    input: &mut (impl AsyncBufRead + Unpin),
) -> io::Result<Option<Result<Value, Value>>> {
    let mut line = Vec::new();
    let size = (&mut *input)
        .take((wire::MAX_BODY + 1) as u64)
        .read_until(b'\n', &mut line)
        .await?;
    if size == 0 {
        return Ok(None);
    }
    if size > wire::MAX_BODY {
        while !line.ends_with(b"\n") {
            line.clear();
            if (&mut *input)
                .take(wire::MAX_BODY as u64)
                .read_until(b'\n', &mut line)
                .await?
                == 0
            {
                break;
            }
        }
        return Ok(Some(Err(failure(&Value::Null, -32600, "frame too large"))));
    }
    Ok(Some(
        wire::decode(&line).map_err(|_| failure(&Value::Null, -32700, "parse error")),
    ))
}

async fn write(output: &mut (impl AsyncWrite + Unpin), value: Value) -> io::Result<()> {
    let mut bytes = value.to_string().into_bytes();
    bytes.push(b'\n');
    output.write_all(&bytes).await?;
    output.flush().await
}

async fn next(streams: &mut Streams<'_>) -> Option<Value> {
    let (value, index, others) = select_all(streams.iter_mut().map(|(_, s)| s.next())).await;
    drop(others);
    if value.as_ref().is_none_or(|v| v.get("id").is_some()) {
        drop(streams.swap_remove(index));
    }
    value
}

// Claude Code's optional channel bridge only emits a fixed wakeup. Neither
// the message text nor sender-supplied metadata can become an instruction.
fn channel<'a>(remote: &'a Remote<'a>, defaults: Option<&Value>) -> Option<BoxStream<'a, Value>> {
    let cid = std::env::var("COMITIA_CLAUDE_CONTEXT").ok()?;
    let sender = std::env::var("COMITIA_CLAUDE_SENDER").ok()?;
    if !resources::context_id(&cid) || !resources::context_id(&sender) {
        return None;
    }
    let instance = defaults?["id"].as_str()?;
    let mut query = json!({"context_id":cid,"from_session":sender,"for_instance":instance,
        "strict_recipients":true,"agent_instance":instance,"page":true,"limit":100,
        "from_cursor":true,"exclude_self":true,"timeout_seconds":30});
    Some(stream::unfold((remote,query.take()),|(remote,mut query)|async move{
        loop{
            let reply=remote.call("messages/wait",query.clone()).await.ok()?;
            let page=&reply["page"];
            query["after"]=json!(page["scanned_through"].as_u64()?);
            query["from_cursor"]=json!(false);
            if !page["messages"].as_array()?.is_empty(){
                let notice=json!({"jsonrpc":"2.0","method":"notifications/claude/channel",
                    "params":{"content":"Comitia has new activity. Check your cursor and replay before acting.",
                    "meta":{"context_id":query["context_id"]}}});
                return Some((notice,(remote,query)));
            }
        }
    }).boxed())
}

pub(crate) async fn run(
    remote: &Remote<'_>,
    mut input: impl AsyncBufRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
    defaults: Option<Value>,
) -> io::Result<()> {
    let mut streams: Streams<'_> = Vec::new();
    let mut pending = channel(remote, defaults.as_ref());
    let mut advertised = false;
    loop {
        let read = read_frame(&mut input);
        tokio::pin!(read);
        let packet = loop {
            tokio::select! {
                packet=&mut read=>break packet?,
                value=next(&mut streams),if !streams.is_empty()=>{
                    if let Some(value)=value{write(&mut output,value).await?;}
                }
            }
        };
        let Some(packet) = packet else { return Ok(()) };
        let request = match packet {
            Ok(msg) => msg,
            Err(reply) => {
                write(&mut output, reply).await?;
                continue;
            }
        };
        if request.get("method").is_none()
            && (request.get("result").is_some() || request.get("error").is_some())
        {
            continue;
        }
        let modern = match protocol::validate(&request, None) {
            Ok(m) => m,
            Err(reply) => {
                write(&mut output, reply).await?;
                continue;
            }
        };
        let method = &request["method"];
        let id = &request["id"];
        if request.get("id").is_none() {
            if method == "notifications/cancelled" {
                let target = &request["params"]["requestId"];
                streams.retain(|(active, _)| active.is_null() || active != target);
            }
            if method == "notifications/initialized"
                && advertised
                && let Some(s) = pending.take()
            {
                streams.push((Value::Null, s));
            }
            continue;
        }
        if streams.iter().any(|(active, _)| active == id) {
            write(&mut output, failure(id, -32600, "duplicate request id")).await?;
            continue;
        }
        let wait = method == "tools/call" && request["params"]["name"] == "wait_messages";
        if modern && (method == "subscriptions/listen" || wait) {
            if streams.len() >= 8 {
                write(&mut output, failure(id, -32000, "too many active requests")).await?;
                continue;
            }
            if wait {
                let defaults = defaults.clone();
                let key = id.clone();
                let pending = stream::once(async move {
                    frame(Endpoint::Stdio(remote), &request, defaults.as_ref(), true)
                        .await
                        .expect("validated request with id")
                });
                streams.push((key, pending.boxed()));
            } else {
                match subscriptions::stdio(remote, &request).await {
                    Ok(mut feed) => {
                        if let Some(ack) = feed.next().await {
                            write(&mut output, ack).await?;
                        }
                        streams.push((id.clone(), feed));
                    }
                    Err(reply) => write(&mut output, reply).await?,
                }
            }
            continue;
        }
        if let Some(mut reply) =
            frame(Endpoint::Stdio(remote), &request, defaults.as_ref(), modern).await
        {
            if method == "initialize" && reply.get("result").is_some() && pending.is_some() {
                reply["result"]["capabilities"]["experimental"]["claude/channel"] = json!({});
                advertised = true;
            }
            write(&mut output, reply).await?;
        }
    }
}
