// Fixed server format, one JSON data line per update. An open stream carries
// sequence numbers only. Replay remains authoritative across every restart.
export function liveFeed(base, refresh) {
  let current, active = false, reconnect = false, retryAfter = 0;
  function stop() {
    current?.abort();
    current = null;
    active = reconnect = false;
    retryAfter = 0;
  }
  async function start(token, context, cursor) {
    if (current || Date.now() < retryAfter) return;
    const controller = current = new AbortController();
    const timeout = setTimeout(() => controller.abort(), 65000);
    try {
      const response = await fetch(new URL('contexts/changes', base), {
        method:'POST', headers:{'Content-Type':'application/json',Accept:'text/event-stream',Authorization:`Bearer ${token}`},
        body:JSON.stringify({context_id:context,reconnect}), signal:controller.signal,
        cache:'no-store', credentials:'omit', redirect:'error'
      });
      if (!response.ok || !response.headers.get('content-type')?.startsWith('text/event-stream')) throw new Error();
      const reader = response.body.getReader(), decoder = new TextDecoder();
      let pending = '';
      for (;;) {
        const {value, done} = await reader.read();
        if (current !== controller) return;
        if (done) throw new Error();
        pending += decoder.decode(value,{stream:true});
        const lines = pending.split('\n');
        pending = lines.pop();
        if (pending.length > 1024) throw new Error();
        for (const line of lines) {
          if (!line.startsWith('data:')) continue;
          const event = JSON.parse(line.slice(5));
          if (event.closed) return;
          if (!Number.isSafeInteger(event.sequence) || event.sequence < 0) throw new Error();
          active = reconnect = true;
          if (event.sequence > cursor()) refresh();
        }
      }
    } catch {
      // Continue the normal polling schedule while the stream recovers.
      if (current === controller) retryAfter = Date.now() + 30000;
    } finally {
      clearTimeout(timeout);
      controller.abort();
      if (current === controller) {
        current = null;
        active = false;
        refresh();
      }
    }
  }
  return {start, stop, connected:()=>active};
}
