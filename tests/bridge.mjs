// 用真的 TailRemote 網頁檢查 bridge.js（要先 npm i puppeteer-core，並用 CHROME 指定 Chrome 執行檔）
// 用法：node bridge.mjs <TailRemote 原始碼的 web 資料夾> ../src-tauri/src/bridge.js
import puppeteer from 'puppeteer-core';
import http from 'node:http'; import fs from 'node:fs'; import path from 'node:path';
const [web, bridge] = process.argv.slice(2);
const types = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.svg': 'image/svg+xml' };
const BENCH = `<script type="module">
import { installInput } from '/input.js';
document.querySelector('#connection').hidden = true;
const stage = document.querySelector('#stage');
window.wire = []; window.pastes = 0;
const frame = { left: 0, top: 0, width: innerWidth, height: innerHeight };
const zoom = new Proxy({ frame, viewport: frame }, { get: (t, k) => k in t ? t[k] : () => {} });
installInput({ stage, zoom, touchViewer: document.querySelector('#touchViewer'), touchCursor: document.querySelector('#touchCursor'), softKeyboard: document.querySelector('#softKeyboard'),
  send: (e) => { window.wire.push(e); return true; }, cancelPending() {}, mode: () => 'mouse', getHost: () => ({ platform: window.hostPlatform || 'windows' }), getSwapCtrlCmd: () => false,
  onBeforePaste: async (p) => { window.pastes++; await p; }, onRemoteClipboardAction() {} });
stage.focus(); window.ready = true;
</script>`;
let authTries = [], authed = false;
const srv = http.createServer((q, r) => {
  const u = new URL(q.url, 'http://x');
  if (u.pathname === '/api/auth') { let b = ''; q.on('data', d => b += d); return q.on('end', () => { const { token } = JSON.parse(b); authTries.push(token); authed = token === 'AB12CD'; r.writeHead(authed ? 200 : 401, { 'content-type': 'application/json' }); r.end(authed ? '{}' : '{"authRequired":true,"error":"bad"}'); }); }
  if (u.pathname.startsWith('/api/')) { r.writeHead(authed ? 503 : 401, { 'content-type': 'application/json' }); return r.end('{"authRequired":' + !authed + ',"error":"x"}'); }
  if (u.pathname === '/' || u.pathname === '/bench') {
    let html = fs.readFileSync(path.join(web, 'index.html'), 'utf8');
    if (u.pathname === '/bench') html = html.replace('<script type="module" src="/app.js"></script>', BENCH);
    r.setHeader('content-type', 'text/html'); return r.end(html);
  }
  const f = path.join(web, path.normalize(u.pathname)); if (!fs.existsSync(f)) { r.statusCode = 404; return r.end(); }
  r.setHeader('content-type', types[path.extname(f)] || 'application/octet-stream'); r.end(fs.readFileSync(f));
}).listen(4802);

const b = await puppeteer.launch({ executablePath: process.env.CHROME, headless: 'shell', args: ['--no-sandbox', '--no-proxy-server'] }); let failed = 0;
const ok = (name, cond, extra = '') => { console.log(cond ? 'PASS' : 'FAIL', name, cond ? '' : extra); if (!cond) failed++; };
const page = async (url) => { const p = await b.newPage(); await p.setUserAgent({ userAgent: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36 Edg/140.0.0.0', platform: 'Win32' }); await p.evaluateOnNewDocument(fs.readFileSync(bridge, 'utf8')); p.on('pageerror', e => console.log('  pageerror', e.message)); await p.goto('http://127.0.0.1:4802' + url); return p; };
const wait = (ms) => new Promise(r => setTimeout(r, ms));

const p = await page('/bench'); await p.waitForFunction('window.ready');
const keys = async (list) => { await p.evaluate((l) => __trc.keys(l), list); await wait(20); };
const wire = async () => { const w = await p.evaluate(() => wire.splice(0)); return w.filter(e => e.type === 'key').map(e => `${e.code}${e.action === 'down' ? '↓' : '↑'}${e.repeat ? 'r' : ''}${e.modifiers}`).join(' '); };
const CASES = [
  ['Win 單鍵', [['MetaLeft', 1, 0, 8], ['MetaLeft', 0, 0, 0]], 'MetaLeft↓8 MetaLeft↑0'],
  ['Alt+Tab 兩下', [['AltLeft', 1, 0, 4], ['Tab', 1, 0, 4], ['Tab', 0, 0, 4], ['Tab', 1, 0, 4], ['Tab', 0, 0, 4], ['AltLeft', 0, 0, 0]], 'AltLeft↓4 Tab↓4 Tab↑4 Tab↓4 Tab↑4 AltLeft↑0'],
  ['Alt+Esc', [['AltLeft', 1, 0, 4], ['Escape', 1, 0, 4], ['Escape', 0, 0, 4], ['AltLeft', 0, 0, 0]], 'AltLeft↓4 Escape↓4 Escape↑4 AltLeft↑0'],
  ['Win+Shift+S', [['MetaLeft', 1, 0, 8], ['ShiftLeft', 1, 0, 9], ['KeyS', 1, 0, 9], ['KeyS', 0, 0, 9], ['ShiftLeft', 0, 0, 8], ['MetaLeft', 0, 0, 0]], 'MetaLeft↓8 ShiftLeft↓9 KeyS↓9 KeyS↑9 ShiftLeft↑8 MetaLeft↑0'],
  ['按住連發', [['AltLeft', 1, 0, 4], ['AltLeft', 1, 1, 4], ['AltLeft', 0, 0, 0]], 'AltLeft↓4 AltLeft↓r4 AltLeft↑0'],
];
for (const [name, list, want] of CASES) { await keys(list); const got = await wire(); ok(name, got === want, got); }

// 本機 Ctrl＋攔截的 Esc
await p.keyboard.down('Control'); await keys([['Escape', 1, 0, 2], ['Escape', 0, 0, 2]]); await p.keyboard.up('Control'); let got = await wire();
ok('Ctrl+Esc（Ctrl 走本機）', got === 'ControlLeft↓2 Escape↓2 Escape↑2 ControlLeft↑0', got);
// 一般打字還是走本機
await p.keyboard.type('a'); got = await wire(); ok('一般打字', got === 'KeyA↓0 KeyA↑0', got);
// Alt 攔截中，滑鼠事件要帶 Alt
await keys([['AltLeft', 1, 0, 4]]); await p.mouse.move(200, 200); await p.mouse.down(); await p.mouse.up(); await wait(50);
let ev = await p.evaluate(() => wire.splice(0).filter(e => e.type === 'pointer' && e.action === 'down')); ok('Alt+滑鼠點擊帶 Alt', ev.length === 1 && (ev[0].modifiers & 4) === 4, JSON.stringify(ev));
await keys([['AltLeft', 0, 0, 0]]); await p.mouse.down(); await p.mouse.up(); await wait(50);
ev = await p.evaluate(() => wire.splice(0).filter(e => e.type === 'pointer' && e.action === 'down')); ok('放開 Alt 後不再帶', ev.length === 1 && !(ev[0].modifiers & 4), JSON.stringify(ev));
// Ctrl+V 走瀏覽器原生貼上
await p.evaluate(() => navigator.clipboard?.writeText?.('x').catch(() => {})); await p.keyboard.down('Control'); await p.keyboard.press('KeyV', { commands: ['paste'] }); await p.keyboard.up('Control'); await wait(200); got = await wire();
ok('Ctrl+V 有觸發貼上流程', (await p.evaluate(() => pastes)) === 1 && got.includes('KeyV↓2'), got);
// Ctrl+Alt+End → 遠端 Ctrl+Alt+Del（TailRemote 自己的功能）
await p.keyboard.down('Control'); await keys([['AltLeft', 1, 0, 6], ['End', 1, 0, 6], ['End', 0, 0, 6], ['AltLeft', 0, 0, 2]]); await p.keyboard.up('Control');
let raw = await p.evaluate(() => wire.splice(0)); ok('Ctrl+Alt+End 觸發遠端 SAS', JSON.stringify(raw).includes('Delete') || raw.some(e => /sas/i.test(JSON.stringify(e))), JSON.stringify(raw));
// 補送放開後遠端沒有卡鍵
await keys([['AltLeft', 1, 0, 4], ['Tab', 1, 0, 4], ['Tab', 0, 0, 0], ['AltLeft', 0, 0, 0]]); got = await wire(); ok('失焦補放開', got.endsWith('Tab↑4 AltLeft↑0') || got.endsWith('Tab↑0 AltLeft↑0'), got);
// DOM 事件欄位
const fields = await p.evaluate(() => new Promise(r => { stage.addEventListener('keydown', e => r({ key: e.key, code: e.code, alt: e.altKey, ctrl: e.ctrlKey, meta: e.metaKey, shift: e.shiftKey, kc: e.keyCode }), { once: true }); __trc.keys([['KeyD', 1, 0, 9]]); }));
ok('事件欄位 key/code/修飾鍵', JSON.stringify(fields) === '{"key":"D","code":"KeyD","alt":false,"ctrl":false,"meta":true,"shift":true,"kc":68}', JSON.stringify(fields));
await p.evaluate(() => __trc.locked(false)); ok('切換提示', await p.evaluate(() => [...document.querySelectorAll('[role=status]')].some(e => e.textContent.includes('已釋放') && getComputedStyle(e).pointerEvents === 'none')));
ok('網頁改不掉轉送介面', await p.evaluate(() => { try { window.__trc = 1; } catch {} try { delete window.__trc; } catch {} return typeof window.__trc?.keys === 'function'; }));

// 真的登入頁：代填存取碼
const a = await page('/'); await a.waitForSelector('#authForm:not([hidden])'); await a.evaluate(() => __trc.fill('ab12cd')); await wait(900);
ok('代填正確存取碼並送出一次', JSON.stringify(authTries) === '["AB12CD"]', JSON.stringify(authTries));
authTries = []; authed = false;
const w = await page('/'); await w.waitForSelector('#authForm:not([hidden])'); await w.evaluate(() => __trc.fill('ZZZZZZ')); await wait(2000); await w.evaluate(() => __trc.fill('ZZZZZZ')); await wait(800);
ok('錯的存取碼不會重試', authTries.length === 1, JSON.stringify(authTries));
await b.close(); srv.close(); process.exitCode = failed ? 1 : 0; console.log(failed ? `${failed} 項失敗` : '全部通過');
