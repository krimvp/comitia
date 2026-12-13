const roles = {
  none:'No direct access', reader:'Reader · read', writer:'Writer · read and write',
  worker:'Worker · read, write and claim tasks'
};
const methods = {native:'Comitia', managed:'Managed service account', external:'Existing service account'};
const pending = agent => agent.mode === 'managed' && agent.synced !== agent.generation;
const date = value => new Date(value).toLocaleString();

function element(tag, text) {
  const node = document.createElement(tag);
  node.textContent = text;
  return node;
}

export function agentRegistry({request, sync, disconnect}) {
  const $ = id => document.getElementById('agent-' + id);
  const dialog = $('dialog'), close = document.getElementById('close-agents');
  const status = $('status'), form = $('new'), list = $('list');
  let context, page, selected, issuedSession, version = 0, cursors = [];

  function reveal(visible) {
    $('secret').type = visible ? 'text' : 'password';
    $('reveal').textContent = visible ? 'Hide credential' : 'Show credential';
    $('reveal').setAttribute('aria-pressed', visible);
    if (visible) $('secret').select();
  }
  function show(view) {
    issuedSession = null;
    $('secret').value = '';
    reveal(false);
    form.reset();
    status.textContent = '';
    $('handoff').hidden = view !== 'handoff';
    $('controls').hidden = view === 'handoff';
    form.hidden = view !== 'create';
    $('inventory').hidden = view !== 'list';
  }
  function reset() {
    if (!context) return;
    version++;
    if (dialog.open) dialog.close();
    context = page = selected = null;
    cursors = [];
    show('list');
    for (const id of ['context','identity','heading','pending','instances','activity','list','method']) $(id).replaceChildren();
    $('edit-owner').value = '';
    $('detail').hidden = true;
    $('controls').disabled = close.disabled = false;
  }
  function open(current) {
    context = current;
    $('context').textContent = 'Conversation · ' + (current.Name || current.ID);
    for (const id of ['role','new-role']) {
      $(id).replaceChildren(...Object.entries(roles).map(([role,label]) => new Option(label, role)));
    }
    dialog.showModal();
    load([]);
  }

  function describeMode() {
    const mode = $('mode').value;
    $('method').textContent = {
      native:'Comitia shows the new credential once.',
      managed:'Comitia requests a service account from ' + page.issuer + '. Get credentials through your identity provider.',
      external:'Enter the exact claims issued by ' + page.issuer + '. Comitia reserves client IDs with comitia- followed by 32 lowercase hex digits. Rotate credentials at the provider.'
    }[mode];
    $('external').hidden = mode !== 'external';
    for (const id of ['subject','client']) {
      $(id).required = mode === 'external';
      if (mode !== 'external') $(id).value = '';
    }
  }

  function select(agent) {
    selected = agent;
    $('detail').hidden = !agent;
    if (!agent) return;
    [...list.children].forEach((button,i) => button.setAttribute('aria-pressed', page.agents[i] === agent));
    $('heading').textContent = agent.name;
    const fields = [
      ['Identity', methods[agent.mode]], ['Session', agent.session_id], ['Issuer', agent.issuer],
      ['Client', agent.client_id], ['Subject', agent.subject], ['Status', agent.status],
      ['Updated', agent.updated_at && date(agent.updated_at)],
      ['Access ends', agent.access_expires_at && date(agent.access_expires_at)]
    ];
    $('identity').replaceChildren(...fields.filter(([,v]) => v).flatMap(([k,v]) => [element('dt',k),element('dd',v)]));
    $('pending').hidden = !pending(agent);
    $('pending').textContent = pending(agent) ? 'Pending at provider · ' + agent.action + '. Refresh to check progress.' : '';
    $('role').value = agent.role;
    $('edit-owner').value = agent.owner;
    $('changes').hidden = agent.status === 'retired';
    $('disable').hidden = agent.status !== 'active';
    $('enable').hidden = agent.status !== 'disabled' || pending(agent);
    $('rotate').hidden = agent.status !== 'active' || agent.mode === 'external' || pending(agent);
    const instances = (agent.instances || []).map(i => element('li',
      (i.label ? i.label + ' · ' : '') + i.id + ' (self-reported) · ' + date(i.last_seen)));
    const activity = (agent.activity || []).map(a => element('li', a.operation + ' · ' + date(a.created_at)));
    $('instances').replaceChildren(...(instances.length ? instances : [element('li','No recent instances.')]));
    $('activity').replaceChildren(...(activity.length ? activity : [element('li','No recent activity.')]));
  }

  function render(session) {
    list.replaceChildren();
    for (const agent of page.agents) {
      const button = document.createElement('button');
      const badge = element('span', pending(agent) ? 'Pending' : agent.status);
      badge.className = pending(agent) ? 'pending' : agent.status;
      button.append(element('strong',agent.name), badge,
        element('small',agent.owner + ' · ' + roles[agent.role].split(' · ')[0]));
      button.addEventListener('click', () => {
        status.textContent = '';
        select(agent);
        $('heading').focus();
      });
      list.append(button);
    }
    if (!page.agents.length) list.textContent = 'No registered agents.';
    $('prev').hidden = !cursors.length;
    $('next').hidden = !page.has_more;
    select(session ? page.agents.find(agent => agent.session_id === session) : page.agents[0]);
  }

  function failure(error, writing) {
    if (error.status === 401 || error.status === 403) return disconnect(error.message);
    if (error.status === 400) status.textContent = 'Check the fields and identity settings. Names and owners allow 128 bytes, subjects and client IDs 512.';
    else if (error.status === 409) status.textContent = 'Identity conflict or pending change. Refresh the registry and check the account.';
    else status.textContent = writing ? 'Could not confirm the change. Refresh before trying again.' : error.message;
  }

  async function load(stack, session = selected?.session_id, notice = '') {
    const current = ++version;
    show('list');
    $('controls').disabled = true;
    status.textContent = 'Loading agents…';
    try {
      const result = await request('agents/list', {context_id:context.ID, after_id:stack.at(-1), limit:20});
      if (current !== version) return;
      page = result;
      cursors = stack;
      render(session);
      status.textContent = session && !selected ? 'Session ' + session + ' is on another page. Select an agent to continue.' : notice;
    } catch (error) {
      if (current !== version) return;
      // A stale row may have just been retired. Require a refresh before editing it.
      page = selected = null;
      list.replaceChildren();
      $('detail').hidden = $('prev').hidden = $('next').hidden = true;
      failure(error, false);
    } finally {
      if (current === version) {
        $('controls').disabled = false;
        $('add').disabled = !page;
      }
    }
  }

  async function save(fields) {
    if ($('controls').disabled) return;
    const current = ++version;
    $('controls').disabled = close.disabled = true;
    status.textContent = 'Saving…';
    try {
      const path = fields.action ? 'agents/update' : 'agents/create';
      const result = await request(path, {context_id:context.ID, ...fields});
      if (current !== version) return;
      close.disabled = $('controls').disabled = false;
      sync();
      if (result.token) {
        show('handoff');
        issuedSession = result.session_id;
        $('secret').value = result.token;
        status.textContent = 'Credential issued for session ' + result.session_id;
        $('reveal').focus();
      } else {
        load(cursors, result.session_id, 'Saved · ' + result.session_id);
      }
    } catch (error) {
      if (current !== version) return;
      close.disabled = $('controls').disabled = false;
      failure(error, true);
    }
  }

  $('add').addEventListener('click', () => {
    show('create');
    for (const mode of ['managed','external']) {
      $('mode').querySelector('[value="' + mode + '"]').disabled = !page[mode + '_enabled'];
    }
    describeMode();
    $('name').focus();
  });
  $('mode').addEventListener('change', describeMode);
  $('cancel').addEventListener('click', () => { show('list'); $('add').focus(); });
  form.addEventListener('submit', event => {
    event.preventDefault();
    const mode = $('mode').value;
    const fields = {name:$('name').value.trim(), owner:$('owner').value.trim(), mode, role:$('new-role').value};
    if (mode === 'external') {
      fields.subject = $('subject').value.trim();
      fields.client_id = $('client').value.trim();
    }
    save(fields);
  });
  $('role-form').addEventListener('submit', event => {
    event.preventDefault();
    save({session_id:selected.session_id, action:'access', role:$('role').value});
  });
  $('owner-form').addEventListener('submit', event => {
    event.preventDefault();
    save({session_id:selected.session_id, action:'owner', owner:$('edit-owner').value.trim()});
  });
  const prompts = {
    rotate:'Replace the credential across all conversations? Existing credentials will stop working.',
    disable:'Disable this agent across all conversations?',
    enable:'Enable this agent across all conversations?',
    retire:'Permanently retire this agent across all conversations? This cannot be undone.'
  };
  for (const [action, message] of Object.entries(prompts)) {
    $(action).addEventListener('click', () => {
      if (window.confirm(selected.name + ' · ' + selected.session_id + '\n' + message)) save({session_id:selected.session_id, action});
    });
  }
  $('prev').addEventListener('click', () => load(cursors.slice(0,-1), null));
  $('next').addEventListener('click', () => load([...cursors,page.next_after], null));
  $('refresh').addEventListener('click', () => load(cursors));
  $('reveal').addEventListener('click', () => reveal($('secret').type === 'password'));
  $('done').addEventListener('click', () => load(cursors, issuedSession));
  close.addEventListener('click', reset);
  dialog.addEventListener('cancel', event => {
    event.preventDefault();
    if (!close.disabled) reset();
  });
  return {open, reset};
}
