// End-to-end OAuth provider and TLS gateway. All keys, codes and test users
// stay on loopback. Responses from the daemon are never logged.
import {test} from 'node:test';
import assert from 'node:assert/strict';
import {generateKeyPairSync, randomBytes, sign, createHash} from 'node:crypto';
import {createServer} from 'node:https';
import {request} from 'node:http';
import {once} from 'node:events';
import {setTimeout as delay} from 'node:timers/promises';
import {execFileSync, spawn} from 'node:child_process';
import {mkdtemp, readFile, rm, writeFile} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';

const binary = process.env.COMITIA_BINARY;
const encode = value => Buffer.from(JSON.stringify(value)).toString('base64url');

test('inspector exchanges a one-time PKCE code for a verified short-lived access token',
  {skip:!binary, timeout:45000}, async t => {
  const {chromium} = await import(process.env.COMITIA_PLAYWRIGHT_MODULE || 'playwright');
  const home = await mkdtemp(join(tmpdir(), 'comitia-browser-auth-'));
  const servers = [];
  let browser, daemon;
  t.after(async () => {
    // Drop browser streams before stopping their gateway and database.
    await browser?.close();
    for (const server of servers) {
      server.close();
      server.closeAllConnections();
    }
    if (daemon?.exitCode===null && daemon.kill()) await once(daemon, 'exit');
    await rm(home, {recursive:true, force:true});
  });
  const env = {HOME:home, PATH:process.env.PATH};
  const command = (...args) => JSON.parse(execFileSync(resolve(binary),
    ['--db','fixture.db', ...args], {cwd:home, env, stdio:['ignore','pipe','ignore']}));
  env.COMITIA_BOOTSTRAP_CREDENTIAL = randomBytes(32).toString('hex');
  env.COMITIA_CREDENTIAL = command('bootstrap').credential.Token;
  delete env.COMITIA_BOOTSTRAP_CREDENTIAL;
  const workspace = command('workspace-create','--name','Demo');
  const context = command('context-create','--workspace-id',workspace.ID,'--name','Release review');
  const admin = env.COMITIA_CREDENTIAL;
  delete env.COMITIA_CREDENTIAL;

  const openssl = (...args) => execFileSync('openssl',args,{cwd:home, stdio:'ignore'});
  openssl('req','-x509','-newkey','rsa:2048','-nodes','-days','1','-subj','/CN=Test CA',
    '-keyout','ca.key','-out','ca.crt','-addext','basicConstraints=critical,CA:TRUE');
  openssl('req','-new','-newkey','rsa:2048','-nodes','-subj','/CN=localhost',
    '-keyout','tls.key','-out','tls.csr');
  await writeFile(join(home,'ext'),'subjectAltName=IP:127.0.0.1\nbasicConstraints=CA:FALSE\n');
  openssl('x509','-req','-in','tls.csr','-CA','ca.crt','-CAkey','ca.key','-CAcreateserial',
    '-out','tls.crt','-days','1','-extfile','ext');
  const tls = {key:await readFile(join(home,'tls.key')), cert:await readFile(join(home,'tls.crt'))};
  async function listen(handler) {
    const server = createServer(tls, handler);
    server.listen(0,'127.0.0.1');
    await once(server,'listening');
    servers.push(server);
    return 'https://127.0.0.1:' + server.address().port;
  }
  let backend;
  const origin = await listen((req,res) => {
    // Forward the inspector's event stream without buffering. Cancelling a
    // tab's subscription must also close its upstream connection.
    const headers = {};
    for (const field of ['accept','content-type','authorization','origin']) {
      if (req.headers[field]) headers[field] = req.headers[field];
    }
    const upstream = request(backend+req.url, {method:req.method, headers, agent:false}, result => {
      res.writeHead(result.statusCode, result.headers);
      result.on('error', () => res.destroy());
      result.pipe(res);
    });
    upstream.on('error', () => {
      if (res.destroyed) return;
      if (res.headersSent) res.destroy();
      else res.writeHead(502).end();
    });
    res.on('close', () => upstream.destroy());
    req.pipe(upstream);
  });
  let {publicKey, privateKey} = generateKeyPairSync('rsa',{modulusLength:2048});
  let jwk = {kid:'one', alg:'RS256', use:'sig', ...publicKey.export({format:'jwk'})};
  let mode = 'ok', exchanges = 0, requests = 0, challenge, code, fetched;
  const issuer = await listen(async (req,res) => {
    const url = new URL(req.url,issuer);
    const params = url.searchParams;
    const respond = data => {
      res.setHeader('content-type','application/json');
      res.end(JSON.stringify(data));
    };
    if (url.pathname === '/.well-known/openid-configuration') {
      return respond({issuer, authorization_endpoint:issuer+'/authorize', token_endpoint:issuer+'/token',
        jwks_uri:issuer+'/keys', code_challenge_methods_supported:['S256']});
    }
    if (url.pathname === '/keys') {
      requests++;
      fetched = Date.now();
      return respond({keys:[jwk]});
    }
    if (url.pathname === '/authorize' && params.get('response_mode')==='fragment'
        && params.get('response_type')==='code' && params.get('scope')==='review'
        && params.get('client_id')==='inspector' && params.get('redirect_uri')===origin+'/ui/'
        && params.get('code_challenge_method')==='S256') {
      challenge = params.get('code_challenge');
      code = randomBytes(16).toString('hex');
      const hash = new URLSearchParams({iss:issuer,code,state:mode==='state'?'other':params.get('state')});
      res.writeHead(302,{Location:origin+'/ui/#'+hash});
      return res.end();
    }
    if (url.pathname === '/token' && req.method==='POST') {
      exchanges++;
      let input = '';
      for await (const chunk of req) input += chunk;
      const body = new URLSearchParams(input);
      if (body.get('code')===code && body.get('client_id')==='inspector'
          && body.get('grant_type')==='authorization_code' && body.get('redirect_uri')===origin+'/ui/'
          && createHash('sha256').update(body.get('code_verifier')||'').digest('base64url')===challenge) {
        code = null;
        const now = Math.floor(Date.now()/1000);
        const jwt = encode({alg:'RS256',kid:jwk.kid,typ:'at+jwt'}) + '.' +
          encode({iss:issuer, aud:'api', sub:'ari', groups:['reviewers'], client_id:mode==='wrong-client'?'other':'inspector',
            iat:now, exp:now+300});
        return respond({token_type:'Bearer',
          access_token:jwt+'.'+sign('sha256',Buffer.from(jwt),privateKey).toString('base64url')});
      }
    }
    res.writeHead(400).end();
  });
  const policy = `issuer = "${issuer}"
audience = "api"
[[group_roles]]
group = "reviewers"
context_id = "${context.ID}"
role = "observer"
[browser]
client_id = "inspector"
scope = "review"
redirect_uri = "${origin}/ui/"
issuer_ca_pem = '''${await readFile(join(home,'ca.crt'),'utf8')}'''
`;
  await writeFile(join(home,'policy.toml'),policy,{mode:0o600});
  daemon = spawn(resolve(binary),['--db','fixture.db','--identity-policy','policy.toml',
    'serve','--listen','127.0.0.1:0'],{cwd:home, env, stdio:['ignore','ignore','pipe']});
  for await (const line of daemon.stderr.iterator({destroyOnReturn:false})) {
    const address = line.toString().match(/listen="(127\.0\.0\.1:\d+)"/);
    if (address) {backend = 'http://'+address[1];break;}
  }
  daemon.stderr.resume();
  assert.ok(backend, 'fixture server failed to start');
  browser = await chromium.launch({headless:true,
    ...(process.env.COMITIA_CHROMIUM?{executablePath:process.env.COMITIA_CHROMIUM}:{})});
  const page = await browser.newPage({ignoreHTTPSErrors:true});
  page.setDefaultTimeout(6000);
  await page.goto(origin+'/ui/');
  const denied = await page.evaluate(async () => (await fetch('/auth/exchange',
    {method:'POST', headers:{'content-type':'application/json'},body:'{}'})).status);
  assert.equal(denied,400);
  const spoofed = await fetch(backend+'/auth/exchange',
    {method:'POST',headers:{origin:'https://example.invalid','content-type':'application/json'}, body:'{}'});
  assert.equal(spoofed.status,403);
  for (mode of ['state','wrong-client']) {
    await page.click('#sso');
    await page.waitForSelector('#connect-error:text("Sign-in failed")');
    assert.equal(exchanges,mode==='state'?0:1);
    assert.equal(await page.evaluate(()=>location.hash.length+sessionStorage.length+localStorage.length),0);
  }
  mode = 'ok';
  const live = page.waitForResponse(r=>r.url()===origin+'/v1/contexts/changes');
  await page.click('#sso');
  await page.waitForSelector('#context-title:text("Release review")');
  assert.match((await live).headers()['content-type'], /^text\/event-stream/);
  assert.equal(requests,1);
  assert.equal(exchanges,2);
  assert.equal(await page.evaluate(()=>location.hash.length+sessionStorage.length+localStorage.length),0);
  assert.equal(await page.isVisible('#manage'),false);
  assert.equal(await page.isVisible('#compose'),false);
  await page.reload();
  await page.waitForSelector('#sso:visible');
  assert.equal(await page.isVisible('#workspace'),false);

  // The key rotates without a daemon restart. Allow the initial refresh
  // cooldown to pass, then let an unseen kid trigger discovery.
  ({publicKey, privateKey} = generateKeyPairSync('rsa',{modulusLength:2048}));
  jwk = {kid:'two', alg:'RS256', use:'sig', ...publicKey.export({format:'jwk'})};
  await delay(Math.max(0, fetched+15100-Date.now()));
  await page.click('#sso');
  await page.waitForSelector('#context-title:text("Release review")');
  assert.equal(requests,2);

  const owner = await browser.newPage({ignoreHTTPSErrors:true});
  owner.setDefaultTimeout(6000);
  await owner.goto(origin+'/ui/');
  await owner.fill('#credential',admin);
  await owner.click('#connect');
  await owner.click('#manage');
  assert.equal(await owner.innerText('#directory-list'),'');
  await owner.click('#directory summary');
  await owner.waitForSelector('#directory-list :text("ari")');
  owner.once('dialog',d=>d.dismiss());
  await owner.click('#directory-list button');
  owner.once('dialog',d=>d.accept());
  await owner.click('#directory-list button');
  await owner.waitForSelector('#directory-list :text("Revoked")');
  await owner.click('#close-action');
  assert.equal(await owner.innerText('#directory-list'),'');
  await page.waitForSelector('#connect-panel:visible');
  await page.click('#sso');
  await page.waitForSelector('#connect-error:text("Session expired")');
});
