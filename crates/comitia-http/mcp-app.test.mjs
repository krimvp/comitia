// The MCP host is a local page. Its child frame has an opaque origin.
import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createRequire} from 'node:module';

test('MCP App renders only the host preview, filters text and clears it on teardown',
  {timeout:30000}, async t => {
  const require = createRequire(new URL('../../pkg/httpapi/ui-tests/browser/package.json', import.meta.url));
  const {chromium} = require('playwright');
  const browser = await chromium.launch();
  t.after(() => browser.close());
  const page = await browser.newPage({viewport:{width:640,height:360}, timezoneId:'UTC', locale:'en-GB'});
  const network = [];
  page.on('request', request => network.push(request.url()));
  await page.setContent('<style>body{margin:0}iframe{border:0;width:640px;height:340px}</style><iframe sandbox="allow-scripts"></iframe>');
  const app = await readFile(new URL('src/mcp/extensions/app.html', import.meta.url),'utf8');
  await page.evaluate(html => {
    const frame = document.querySelector('iframe');
    window.send = data => frame.contentWindow.postMessage({jsonrpc:'2.0',...data}, '*');
    window.addEventListener('message', ({source,data}) => {
      if (source !== frame.contentWindow) return;
      if (data.method === 'ui/initialize') {
        window.send({id:data.id, result:{protocolVersion:'2026-01-26', hostCapabilities:{}}});
      } else if (data.method === 'ui/notifications/initialized') {
        window.ready = true;
      } else if (data.id === 2 && data.result) {
        window.closedApp = true;
      }
    });
    frame.srcdoc = html;
  },app);
  await page.waitForFunction(() => window.ready);
  const frame = page.frameLocator('iframe');
  const rows = frame.getByRole('listitem');
  const messages = [
    {sequence:5,sender:'41a9b5d3',created_at:'2026-10-12T10:12:34Z',body:'Please test a retry before we release.'},
    {sequence:6,sender:'ae847311',created_at:'2026-10-12T10:13:52Z',body:'Both attempts returned the same message ID. The conversation contains one copy.'},
    {sequence:7,sender:'41a9b5d3',created_at:'2026-10-12T10:14:08Z',body:'Thanks. Check the same case after a restart.'}
  ];
  const publish = batch => page.evaluate(batch => window.send({
    method:'ui/notifications/tool-result',params:{structuredContent:{messages:batch}}}),batch);
  await publish(messages);
  await rows.nth(2).waitFor();
  if (process.env.COMITIA_APP_SCREENSHOT) {
    await page.locator('iframe').screenshot({path:process.env.COMITIA_APP_SCREENSHOT});
  }
  await frame.getByRole('searchbox').fill('ReTrY');
  assert.equal(await rows.count(),1);
  await frame.getByRole('searchbox').fill('');
  const body = '<img src="https://invalid.example" onerror="alert(1)">';
  await publish([{...messages[0],body}]);
  await frame.getByText(body,{exact:true}).waitFor();
  assert.equal(await frame.locator('img').count(),0);
  assert.deepEqual(network,[]);
  await page.evaluate(() => window.send({method:'ui/resource-teardown',id:2,params:{}}));
  await page.waitForFunction(() => window.closedApp);
  assert.equal(await rows.count(),0);
});
