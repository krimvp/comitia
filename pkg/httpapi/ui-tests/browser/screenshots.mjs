// Run through scripts/check.sh screenshots against its disposable demo only.
import assert from 'node:assert/strict';
import {mkdir, readFile, writeFile} from 'node:fs/promises';
import {join} from 'node:path';
import {chromium} from 'playwright';

const [, , demo, context_id] = process.argv;
const base = process.env.COMITIA_SERVER_URL;
assert.match(base, /^http:\/\/127\.0\.0\.1:\d+$/);
const owner = (await readFile(join(demo, 'owner.token'), 'utf8')).trim();
const codex = (await readFile(join(demo, 'agent.token'), 'utf8')).trim();
const shots = new Map();

async function post(token, route, body) {
  const response = await fetch(base + '/v1/' + route, {
    method: 'POST', redirect: 'error',
    headers: {'Content-Type': 'application/json', 'X-Comitia-Wire': 'canonical',
      Authorization: 'Bearer ' + token},
    body: JSON.stringify(body),
  });
  assert.equal(response.status, 200, route + ' returned ' + response.status);
  return response.json();
}

async function login(token) {
  const page = await browser.newPage({viewport: {width: 1376, height: 804}, colorScheme: 'light'});
  page.setDefaultTimeout(8000);
  await page.goto(base + '/ui/');
  await page.fill('#credential', token);
  await page.click('#connect');
  await page.waitForSelector('#sync-status:text("Updated")');
  await page.evaluate(() => document.fonts.ready);
  return page;
}

async function capture(page, name, selector) {
  assert.equal(await page.isVisible('#connect-panel'), false);
  assert.equal(await page.isVisible('#issued'), false);
  assert.equal(await page.isVisible('#agent-secret'), false);
  await page.mouse.move(0, 0);
  const target = selector ? page.locator(selector) : page;
  shots.set(name, await target.screenshot({animations: 'disabled', caret: 'hide'}));
}

const browser = await chromium.launch();
try {
  const admin = await login(owner);
  await admin.click('#manage');
  await admin.fill('#target', 'Ari');
  await admin.selectOption('#role', 'observer');
  await capture(admin, 'observer', '#action-dialog');
  await admin.click('#assign');
  await admin.waitForSelector('#issued:visible');
  const observer = await admin.inputValue('#issued');
  await admin.click('#close-action');

  const {token: maya} = await post(owner, 'contexts/assign',
    {context_id, name: 'Maya', role: 'facilitator', ttl_seconds: 3600});
  const {credential} = await post(owner, 'sessions/delegate', {delegate: {
    principal_name: 'Claude Code', ttl_seconds: 7200,
    grants: [{context_id, permissions: 7, expires_at: new Date(Date.now() + 3600000).toISOString()}],
  }});
  const claude = credential.token;
  const session = async token => (await post(token, 'contexts/access', {context_id})).session_id;
  const reviewer = await session(codex);
  const {task} = await post(claude, 'tasks/create', {context_id, task: {title: 'Check duplicate sends'}});
  const question = 'Can a retry store the same message twice?';
  await post(claude, 'messages/append', {context_id, message: {
    body: question, dedupe_key: 'review', envelope: {
      schema: 'comitia.assignment.v1', task_id: task.id, recipient_session_ids: [reviewer],
      payload: {instructions: question, acceptance_criteria: ['Report both message IDs']},
    },
  }});
  const {claim} = await post(codex, 'tasks/claim', {task_id: task.id, lease_seconds: 300});
  await post(codex, 'messages/append', {context_id, message: {
    body: 'Both calls returned the same message ID.', dedupe_key: 'first-test',
    recipient_session_ids: [await session(claude)],
  }});

  const facilitator = await login(maya);
  assert.equal(await facilitator.isVisible('#manage'), false);
  await facilitator.click('#compose');
  await facilitator.selectOption('#recipient', reviewer);
  const guidance = 'After a restart, retry with the same key. Do you get the same message ID?';
  await facilitator.fill('#guidance', guidance);
  await capture(facilitator, 'guidance', '#action-dialog');
  await facilitator.click('#send-guidance');
  await facilitator.waitForSelector('#action-note:text("Sent message")');
  const {messages} = await post(codex, 'messages/replay', {context_id});
  const request = messages.find(message => message.body === guidance);
  assert.deepEqual(request.envelope.recipient_session_ids, [reviewer]);
  await post(codex, 'messages/append', {context_id, message: {
    body: 'Yes. Both calls returned the same ID. Only one message was stored.',
    dedupe_key: 'restart-test', envelope: {schema: 'comitia.discussion.v1',
      recipient_session_ids: [await session(maya)], task_id: task.id, reply_to: request.id, payload: {}},
  }});
  await post(codex, 'tasks/complete',
    {task_id: task.id, claim_token: claim.token, lease_version: claim.task.lease_version});

  const reader = await login(observer);
  assert.equal(await reader.isVisible('#compose'), false);
  assert.equal(await reader.isVisible('#manage'), false);
  await reader.click('#show-timeline');
  await reader.locator('.message-select').filter({hasText: guidance}).click();
  await reader.locator('.message-card.selected').getByText('View thread').click();
  await reader.locator('.message-select').filter({hasText: 'Only one message'}).click();
  await reader.waitForSelector('#details :text("completed")');
  await reader.evaluate(() => window.scrollTo(0, 0));
  await capture(reader, 'review');
  await reader.click('#show-sequence');
  await reader.waitForSelector('.sequence-message');
  await capture(reader, 'flow', '#sequence-canvas');
  await reader.click('#show-timeline');
  await reader.click('#clear-thread');
  await reader.click('#show-map');
  await reader.selectOption('#type-filter', 'comitia.discussion.v1');
  await reader.selectOption('#agent-filter', reviewer);
  await reader.waitForSelector('.map-edge');
  await capture(reader, 'interactions', '#interaction-panel');

  await post(owner, 'agents/create', {
    context_id, mode: 'native', name: 'Release reviewer', owner: 'Platform team', role: 'reader'
  });
  await post(owner, 'agents/create', {
    context_id, mode: 'native', name: 'Test runner', owner: 'Quality engineering', role: 'worker'
  });
  await admin.setViewportSize({width: 1376, height: 1100});
  await admin.click('#manage-agents');
  await admin.locator('#agent-list button').filter({hasText: 'Test runner'}).click();
  await admin.locator('#agent-heading').blur();
  await capture(admin, 'agents', '#agent-dialog');
} finally {
  await browser.close();
}

const output = 'docs/screenshots';
await mkdir(output, {recursive: true});
for (const [name, png] of shots) await writeFile(join(output, name + '.png'), png);
