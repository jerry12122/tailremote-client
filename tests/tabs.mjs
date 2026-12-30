// 兩個真的 TailRemote 網頁當兩個分頁，檢查切換時不卡鍵、按鍵只進目前的分頁
// 用法：cargo run -p trc-core --example switch > switch.txt，再 node tabs.mjs <TailRemote 的 web 資料夾> ../src-tauri/src/bridge.js switch.txt
import puppeteer from 'puppeteer-core';
import http from 'node:http'; import fs from 'node:fs'; import path from 'node:path';
const [web, bridge, script] = process.argv.slice(2);
const types = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.svg': 'image/svg+xml' };
const BENCH = `<script type="module">
import { installInput } from '/input.js';
document.querySelector('#connection').hidden = true;
const stage = document.querySelector('#stage'); window.wire = [];
const frame = { left: 0, top: 0, width: innerWidth, height: innerHeight };
const zoom = new Proxy({ frame, viewport: frame }, { get: (t, k) => k in t ? t[k] : () => {} });
installInput({ stage, zoom, touchViewer: document.querySelector('#touchViewer'), touchCursor: document.querySelector('#touchCursor'), softKeyboard: document.querySelector('#softKeyboard'),
  send: (e) => { window.wire.push(e); return true; }, cancelPending() {}, mode: () => 'mouse', getHost: () => ({ platform: 'windows' }), getSwapCtrlCmd: () => false, onBeforePaste: async (p) => { await p; }, onRemoteClipboardAction() {} });
stage.focus(); window.ready = true;
</script>`;
const srv = http.createServer((q, r) => {
  const u = new URL(q.url, 'http://x');
  if (u.pathname === '/') { r.setHeader('content-type', 'text/html'); return r.end(fs.readFileSync(path.join(web, 'index.html'), 'utf8').replace('<script type="module" src="/app.js"></script>', BENCH)); }
  const f = path.join(web, path.normalize(u.pathname)); if (!fs.existsSync(f)) { r.statusCode = 404; return r.end(); }
  r.setHeader('content-type', types[path.extname(f)] || 'application/octet-stream'); r.end(fs.readFileSync(f));
}).listen(4803);
const b = await puppeteer.launch({ executablePath: process.env.CHROME, headless: 'shell', args: ['--no-sandbox', '--no-proxy-server'] }); let failed = 0;
const ok = (name, cond, extra = '') => { console.log(cond ? 'PASS' : 'FAIL', name, cond ? '' : extra); if (!cond) failed++; };
const tabs = {};
for (const label of ['A', 'B']) { const p = tabs[label] = await b.newPage(); await p.evaluateOnNewDocument(fs.readFileSync(bridge, 'utf8')); await p.goto('http://127.0.0.1:4803/'); await p.waitForFunction('window.ready'); }
const wire = async (l) => (await tabs[l].evaluate(() => wire.splice(0))).filter(e => e.type === 'key').map(e => e.code + (e.action === 'down' ? '↓' : '↑'));
const stuck = (list) => { const held = new Set(); for (const k of list) k.endsWith('↓') ? held.add(k.slice(0, -1)) : held.delete(k.slice(0, -1)); return [...held].join(); };

const parts = fs.readFileSync(script, 'utf8').split('#\t').slice(1).map(t => { const [name, ...rows] = t.trim().split('\n'); return [name, rows.map(r => r.split('\t'))]; });
const results = {};
for (const [name, rows] of parts) {
  let steps = 0;
  for (const [to, js] of rows) if (to === 'step') steps++; else await tabs[to].evaluate(js);
  await new Promise(r => setTimeout(r, 60));
  results[name] = { A: await wire('A'), B: await wire('B'), steps };
}
let r = results['按著 Alt+Tab 切分頁'];
ok('按著 Alt+Tab 切走：舊分頁都放開', r.A.join(' ') === 'AltLeft↓ Tab↓ Tab↑ AltLeft↑' || (!stuck(r.A) && r.A.length === 4), r.A.join(' '));
ok('還沒放手的鍵不會漏進新分頁，之後的按鍵正常', r.B.join(' ') === 'MetaLeft↓ MetaLeft↑', r.B.join(' '));
r = results['焦點回到主機列表'];
ok('點到主機列表：遠端放開 Win，之後的 Alt+Tab 留在本機', r.A.join(' ') === 'MetaLeft↓ MetaLeft↑' && !r.B.length, JSON.stringify(r));
r = results['釋放後用 Ctrl+Tab 換分頁'];
ok('釋放後 Ctrl+Tab 換一次分頁，兩個遠端都收不到 Tab', r.steps === 1 && !stuck(r.A) && ![...r.A, ...r.B].some(k => k.startsWith('Tab')), JSON.stringify(r));
r = results['亂按亂切'];
ok(`亂按亂切 1500 次：兩個遠端都沒有卡鍵（收到 ${r.A.length} 和 ${r.B.length} 個按鍵）`, r.A.length > 100 && r.B.length > 100 && !stuck(r.A) && !stuck(r.B), stuck(r.A) + '|' + stuck(r.B));
// 沒有攔截的一般按鍵由網頁自己收；分頁藏起來時要由網頁自己放開
await tabs.A.bringToFront(); await tabs.A.evaluate(() => document.querySelector('#stage').focus()); await tabs.A.keyboard.down('ShiftLeft'); await tabs.A.keyboard.down('KeyA');
await tabs.A.evaluate(() => dispatchEvent(new Event('blur'))); await new Promise(r => setTimeout(r, 60));
r = await wire('A'); ok('一般按鍵按著時切走，網頁也會補放開', r.length >= 4 && !stuck(r), r.join(' ')); ok('另一個分頁什麼都沒收到', !(await wire('B')).length);
await b.close(); srv.close(); console.log(failed ? `${failed} 項失敗` : '全部通過'); process.exit(failed ? 1 : 0);
