// Run only against the disposable stack started by scripts/check.sh sso.
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {createHash, randomUUID, X509Certificate} from 'node:crypto';
import {chromium} from '../../../../pkg/httpapi/ui-tests/browser/node_modules/playwright/index.mjs';

const origin = 'https://127.0.0.1:8443';
function read(service, path) {
  return execFileSync('docker', ['compose', 'exec', '-T', service, 'cat', path],
    {encoding:'utf8', stdio:['ignore','pipe','ignore']}).trim();
}
const passwords = new Map(read('keycloak','/opt/keycloak/data/import/accounts')
  .split('\n').map(line=>line.split(' ')));
const cert = new X509Certificate(read('proxy','/tls/server.crt'));
const pin = createHash('sha256').update(cert.publicKey.export({type:'spki',format:'der'})).digest('base64');
const browser = await chromium.launch({args:['--ignore-certificate-errors-spki-list='+pin]});

async function login(username) {
  const page = await browser.newPage();
  page.setDefaultTimeout(12000);
  await page.goto(origin+'/ui/');
  await page.click('#sso');
  await page.waitForSelector('#username');
  assert.equal(new URL(page.url()).origin, origin);
  await page.fill('#username', username);
  await page.fill('#password', passwords.get(username));
  const result = page.waitForResponse(r=>r.url()===origin+'/auth/exchange');
  await page.click('#kc-login');
  const exchange = await result;
  assert.equal(exchange.status(), username==='casey' ? 401 : 200);
  if (username==='alice') {
    // Check server enforcement even if a client bypasses the hidden button.
    const {access_token} = await exchange.json();
    const status = await page.evaluate(async ({token,context}) => {
      const result = await fetch('/v1/messages/append', {
        method:'POST', headers:{'Content-Type':'application/json', Authorization:'Bearer '+token},
        body: JSON.stringify({context_id:context, message:{body:'Denied',dedupe_key:'denied'}})
      });
      return result.status;
    }, {token:access_token,context:read('comitia','/data/local/context')});
    assert.equal(status,403);
  }
  if (username==='casey') {
    await page.waitForSelector('#connect-error:text("Sign-in failed")');
    assert.equal(await page.isVisible('#workspace'), false);
  } else {
    await page.waitForSelector('#context-title:text("Review")');
    assert.equal(await page.isVisible('#manage'), false);
    assert.equal(await page.isVisible('#compose'), username==='bob');
  }
  assert.equal(await page.evaluate(()=>location.hash.length+sessionStorage.length+localStorage.length), 0);
  return page;
}

try {
  const alice = await login('alice');
  // A reload with the same provider session needs no second password.
  await alice.reload();
  await alice.click('#sso');
  await alice.waitForSelector('#context-title:text("Review")');
  const bob = await login('bob');
  await alice.click('#show-timeline');
  await bob.click('#compose');
  const message = 'Recheck the release notes ' + randomUUID();
  await bob.fill('#guidance', message);
  await bob.click('#send-guidance');
  await bob.waitForSelector('#action-note:text("Sent message")');
  await alice.locator('.message-body').filter({hasText:message}).waitFor();
  await login('casey');
  const logs = execFileSync('docker',['compose','logs'],{encoding:'utf8'});
  for (const secret of [...passwords.values(), message, read('comitia','/data/local/owner.token')]) {
    assert.ok(!logs.includes(secret), 'private input in demo logs');
  }
  console.log('Keycloak login, observer, facilitator, live guidance and denied access passed');
} finally {
  await browser.close();
}
