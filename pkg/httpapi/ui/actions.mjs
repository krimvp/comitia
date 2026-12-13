// Access discovery only controls presentation. Each mutation is authorized
// again by the service, including when a role expires while a dialog is open.
export function conversationActions({request, sync, disconnect, participants}) {
  const $ = id => document.getElementById(id);
  const dialog = $('action-dialog'), status = $('action-status');
  let context, access, version = 0, review = 0, pending = false, retry;

  function clearDialog() {
    version++;
    review++;
    pending = false;
    retry = null;
    for (const id of ['issued','target','guidance']) $(id).value = '';
    for (const id of ['action-context','action-status','action-title']) $(id).textContent = '';
    for (const id of ['recipient','member','grant-list']) $(id).replaceChildren();
    reveal(false);
    $('handoff').hidden = true;
    $('role-form').hidden = false;
    $('assign').disabled = $('send-guidance').disabled = $('close-action').disabled = false;
    if (dialog.open) dialog.close();
  }
  function reset() {
    clearDialog();
    context = access = null;
    $('manage').hidden = $('compose').hidden = true;
    $('access-label').textContent = 'Disconnected';
    $('action-note').textContent = '';
  }
  async function load(selected) {
    const current = version;
    context = selected;
    $('access-label').textContent = 'Read only';
    try {
      const result = await request('contexts/access', {context_id:selected.ID});
      if (current !== version) return;
      access = result;
      $('manage').hidden = result.admin !== true;
      $('compose').hidden = result.can_post !== true;
      if (result.admin) $('access-label').textContent = 'Administrator';
      else if (result.can_post) $('access-label').textContent = 'Can post';
    } catch (error) {
      if (current !== version || error.name === 'AbortError') return;
      if (error.status === 401 || error.status === 403) disconnect(error.message);
      else if (error.status !== 404) $('action-note').textContent = 'Access details unavailable. Reopen this context to retry.';
    }
  }
  function open(manage) {
    if (!context || (manage ? !access?.admin : !access?.can_post)) return;
    clearDialog();
    $('action-title').textContent = manage ? 'Manage access' : 'Send guidance';
    $('action-context').textContent = context.Name + ' · ' + context.ID;
    $('management').hidden = !manage;
    $('guidance-form').hidden = manage;
    $('role-form').hidden = Boolean(context.Archived);
    $('target-type').value = 'name';
    $('target-label').textContent = 'Display name';
    $('role').value = 'observer';
    $('duration').value = '3600';
    const choices = participants().filter(p => p.SessionID !== access.session_id)
      .map(p => new Option(p.Name + ' · ' + p.SessionID, p.SessionID));
    $(manage ? 'member' : 'recipient').replaceChildren(new Option(manage ? 'Select a session' : 'Everyone', ''), ...choices);
    dialog.showModal();
  }
  $('compose').addEventListener('click', () => open(false));
  $('manage').addEventListener('click', () => open(true));
  $('close-action').addEventListener('click', clearDialog);
  dialog.addEventListener('cancel', event => { event.preventDefault(); if (!pending) clearDialog(); });
  $('target-type').addEventListener('change', () => {
    $('target').value = '';
    $('target-label').textContent = $('target-type').value === 'name' ? 'Display name' : 'Session ID';
  });
  function reveal(visible) {
    $('issued').type = visible ? 'text' : 'password';
    $('reveal').textContent = visible ? 'Hide credential' : 'Show credential';
    $('reveal').setAttribute('aria-pressed', String(visible));
    if (visible) $('issued').select();
  }
  $('reveal').addEventListener('click', () => reveal($('issued').type === 'password'));
  $('issued').addEventListener('click', () => $('issued').select());

  async function mutate(path, body, done) {
    if (pending || !dialog.open) return;
    const current = version;
    status.textContent = 'Saving…';
    pending = $('close-action').disabled = $('assign').disabled = $('send-guidance').disabled = true;
    try {
      const result = await request(path, body);
      if (current === version) done(result);
    } catch (error) {
      if (current !== version || error.name === 'AbortError') return;
      if (error.status === 401) return disconnect(error.message);
      status.textContent = ({
        400:'Check the input, session lifetime and context status.',
        403:'Access denied. Check your permissions and the target session.',
        404:'Session or grant unavailable.',
        409:'A grant already exists. Review it before assigning another role.'
      })[error.status] || 'Result unknown. Check the conversation or participants before retrying.';
    } finally {
      if (current === version) pending = $('close-action').disabled = $('assign').disabled = $('send-guidance').disabled = false;
    }
  }
  $('guidance-form').addEventListener('submit', event => {
    event.preventDefault();
    const body = $('guidance').value.trim(), target = $('recipient').value;
    if (!body || !access?.can_post) return;
    // Keep an identical retry idempotent after a lost response.
    if (!retry || retry.body !== body || retry.target !== target) {
      const key = Array.from(crypto.getRandomValues(new Uint8Array(16)), b => b.toString(16).padStart(2,'0')).join('');
      retry = {body, target, key};
    }
    const message = {body, dedupe_key:retry.key};
    if (target) message.recipient_session_ids = [target];
    return mutate('messages/append', {context_id:context.ID,message}, result => {
      clearDialog();
      $('action-note').textContent = 'Sent message #' + result.message.Sequence;
      sync();
    });
  });
  $('role-form').addEventListener('submit', event => {
    event.preventDefault();
    const target = $('target').value.trim(), type = $('target-type').value;
    if (!target || !access?.admin) return;
    const input = {context_id:context.ID, role:$('role').value, ttl_seconds:Number($('duration').value), [type]:target};
    return mutate('contexts/assign', input, ({token, grant}) => {
      $('role-form').hidden = true;
      $('handoff').hidden = !token;
      $('issued').value = token || '';
      status.textContent = 'Granted ' + grant.role + ' access to session ' + grant.session_id + ' until ' + new Date(grant.expires_at).toLocaleString();
      $('member').add(new Option(target + ' · ' + grant.session_id, grant.session_id));
      $('member').value = grant.session_id;
      review++;
      renderGrants([grant]);
      sync();
    });
  });
  function renderGrants(grants) {
    const list = $('grant-list');
    list.textContent = grants.length ? '' : 'No direct grants.';
    for (const grant of grants) {
      const row = document.createElement('p');
      row.textContent = grant.role + ' · expires ' + new Date(grant.expires_at).toLocaleString();
      if (grant.role !== 'custom') {
        const revoke = document.createElement('button');
        revoke.className = 'text-button';
        revoke.textContent = 'Revoke';
        revoke.addEventListener('click', () => {
          if (pending || !window.confirm('Revoke ' + grant.role + ' access for session ' + grant.session_id + ' and any dependent grants?')) return;
          mutate('grants/revoke', {grant_id:grant.id}, () => {
            row.remove();
            $('issued').value = '';
            $('handoff').hidden = true;
            status.textContent = 'Grant revoked.';
            sync();
          });
        });
        row.append(revoke);
      }
      list.append(row);
    }
  }
  $('member').addEventListener('change', async () => {
    const current = ++review, session_id = $('member').value;
    $('grant-list').replaceChildren();
    if (!session_id) return;
    try {
      const result = await request('contexts/access', {context_id:context.ID, session_id});
      if (current === review) renderGrants(result.grants);
    } catch (error) {
      if (current !== review) return;
      if (error.status === 401 || error.status === 403) disconnect(error.message);
      else $('grant-list').textContent = 'Could not load grants.';
    }
  });
  return {reset, load};
}
