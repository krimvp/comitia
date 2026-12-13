// Run from the repository root after cargo build and the Go inspector's browser setup.
// No operator state, credentials or logs are used.
import test from 'node:test';
import {randomBytes} from 'node:crypto';
import {spawn,execFileSync} from 'node:child_process';
import {mkdtemp,rm} from 'node:fs/promises';
import {join,resolve} from 'node:path';
import {tmpdir} from 'node:os';
import {setTimeout as delay} from 'node:timers/promises';
import {chromium} from '../../pkg/httpapi/ui-tests/browser/node_modules/playwright/index.mjs';

function check(value,message) {
  if (!value) throw new Error(message);
}

test('Inspector authorizes human guidance, clears secrets and revokes observer access', {timeout:45000}, async t=>{
  const binary=resolve(process.env.COMITIA_RS_BINARY || 'target/debug/comitia-rs');
  const home=await mkdtemp(join(tmpdir(),'comitia-rs-ui-'));
  const opts={env:{HOME:home},cwd:home};
  const args=['--db','fixture.sqlite'];
  const bootstrap=execFileSync(binary,[...args,'bootstrap','--name','owner','--ttl-seconds','7200'],{
    ...opts,env:{...opts.env,COMITIA_BOOTSTRAP_CREDENTIAL:randomBytes(32).toString('hex')},
    timeout:10000,stdio:['ignore','pipe','ignore']
  });
  const owner=JSON.parse(bootstrap).credential.Token;
  const daemon=spawn(binary,[...args,'serve','--listen','127.0.0.1:0'],{...opts,stdio:['ignore','ignore','pipe']});
  let log='';
  daemon.stderr.on('data',data=>{log+=data;});
  let browser;
  t.after(async()=>{
    await browser?.close();
    if(daemon.exitCode===null){
      const exited=new Promise(done=>daemon.once('exit',done));
      daemon.kill();
      await exited;
    }
    await rm(home,{recursive:true,force:true});
  });
  for(let i=0;i<200 && !log.includes('listen=');i++) await delay(25);
  const match=log.match(/listen="127\.0\.0\.1:(\d+)"/);
  check(match,'listener unavailable');
  const url='http://127.0.0.1:'+match[1];
  async function post(route,body){
    const res=await fetch(url+'/v1/'+route,{method:'POST',headers:{
      Authorization:'Bearer '+owner,'Content-Type':'application/json','X-Comitia-Wire':'canonical'
    },body:JSON.stringify(body)});
    check(res.ok,route+' failed');
    return res.json();
  }
  const {workspace}=await post('workspaces/create',{name:'UI trial'});
  const {context}=await post('contexts/create',{create_context:{workspace_id:workspace.id,name:'Daily sync'}});
  await post('messages/append',{context_id:context.id,message:{body:'Ready for review',dedupe_key:'before'}});
  browser=await chromium.launch({headless:true});
  let failed=false;
  async function login(token,path='/'){
    const page=await browser.newPage({viewport:{width:1440,height:900}});
    page.setDefaultTimeout(7500);
    page.on('pageerror',()=>{failed=true;});
    await page.goto(url+path);
    // Keep sensitive values out of Playwright assertion and timeout diagnostics.
    try {
      await page.locator('#credential').fill(token);
    } catch {throw new Error('Inspector credential entry failed');}
    await page.locator('#connect').click();
    await page.locator('#show-timeline').click();
    await page.locator('#messages').getByText('Ready for review').first().waitFor();
    check(await page.evaluate(()=>!localStorage.length && !sessionStorage.length &&
      document.getElementById('credential').value===''),'unexpected browser persistence');
    return page;
  }
  const admin=await login(owner);
  async function issue(role){
    await admin.locator('#manage').click();
    await admin.locator('#role').selectOption(role);
    await admin.locator('#target').fill('Test '+role);
    await admin.locator('#assign').click();
    await admin.locator('#reveal').click();
    const issued=await admin.locator('#issued').inputValue();
    const session=await admin.locator('#member').inputValue();
    check(issued && session,'role missing session or credential');
    await admin.locator('#close-action').click();
    check((await admin.locator('#issued').inputValue())==='','credential not erased on close');
    return {issued,session};
  }
  const observer=await issue('observer');
  const reader=await login(observer.issued,'/ui/');
  check(await reader.locator('#compose').isHidden() && await reader.locator('#manage').isHidden(),
    'reader can see write controls');
  const facilitator=await issue('facilitator');
  const writer=await login(facilitator.issued);
  check(await writer.locator('#manage').isHidden(),'facilitator can manage access');
  await writer.locator('#compose').click();
  await writer.locator('#guidance').fill('Please pause and review the plan.');
  await writer.locator('#send-guidance').click();
  await reader.locator('#messages').getByText('Please pause and review the plan.').first().waitFor();
  await admin.locator('#manage').click();
  await admin.locator('#member').selectOption(observer.session);
  admin.once('dialog',dialog=>dialog.accept());
  await admin.locator('#grant-list button').click();
  await admin.getByText('Grant revoked.').waitFor();
  await reader.locator('#connect-panel').waitFor();
  check((await reader.locator('#messages').textContent())==='','reader retained revoked messages');
  await writer.locator('#disconnect').click();
  await writer.locator('#connect-panel').waitFor();
  await admin.reload();
  await admin.locator('#connect-panel').waitFor();
  check(!failed,'unexpected inspector JavaScript error');
  for(const secret of [owner,observer.issued,facilitator.issued]){
    check(!log.includes(secret),'secret found in diagnostic output');
  }
});
