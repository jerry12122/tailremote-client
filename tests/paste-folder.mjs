// 用真的 Chrome 和系統剪貼簿，把資料夾貼到主機網頁，對假主機檢查收到的東西。只能在 Windows 跑。
// 會暫時蓋掉本機剪貼簿，跑完放回原本的文字／HTML（原本是圖片或檔案的話回不去）。跑的時候不要動鍵盤。
// 用法：node paste-folder.mjs <web 資料夾>（要先 npm i puppeteer-core，並用 CHROME 指定 Chrome 執行檔）
import puppeteer from 'puppeteer-core';
import { execFileSync } from 'node:child_process';
import http from 'node:http'; import fs from 'node:fs'; import os from 'node:os'; import path from 'node:path';
const [web] = process.argv.slice(2);
const types = { '.html': 'text/html', '.js': 'text/javascript', '.json': 'application/json', '.css': 'text/css', '.svg': 'image/svg+xml' };
const BENCH = `<script type="module">
import { installInput } from '/input.js';
import { installTransfer } from '/transfer.js';
document.querySelector('#connection').hidden = true;
const stage = document.querySelector('#stage');
window.wire = [];
const frame = { left: 0, top: 0, width: innerWidth, height: innerHeight };
const zoom = new Proxy({ frame, viewport: frame }, { get: (t, k) => k in t ? t[k] : () => {} });
const session = { id: 'bench' };
const transfer = installTransfer({ stage, zoom, getCurrent: () => session, getDisplay: () => null, getHostName: () => 'pc', restoreStageFocus() {} });
installInput({ stage, zoom, touchViewer: document.querySelector('#touchViewer'), touchCursor: document.querySelector('#touchCursor'), softKeyboard: document.querySelector('#softKeyboard'),
  send: (e) => { window.wire.push(e); return true; }, cancelPending() {}, mode: () => 'mouse', getHost: () => ({ platform: 'windows' }), getSwapCtrlCmd: () => false,
  onBeforePaste: transfer.syncClipboardBeforePaste, onRemoteClipboardAction() {} });
stage.focus(); window.ready = true;
</script>`;

// 要貼的東西：中文檔名、巢狀、空資料夾、超過 readEntries 一批（100）的大量檔案，再加一個單檔
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'trc-paste-'));
const want = new Map(); // 相對路徑 → 大小；資料夾是 'dir'
const put = (rel, body) => { const f = path.join(tmp, rel); fs.mkdirSync(path.dirname(f), { recursive: true }); fs.writeFileSync(f, body); want.set(rel, Buffer.byteLength(body)); };
put('資料夾/甲.txt', '甲');
put('資料夾/子層/乙 空白 #%.txt', 'hello');
put('資料夾/子層/零.bin', '');
for (let i = 0; i < 250; i++) put(`資料夾/很多/${i}.txt`, String(i));
fs.mkdirSync(path.join(tmp, '資料夾/子層/空的'), { recursive: true }); want.set('資料夾/子層/空的', 'dir');
fs.mkdirSync(path.join(tmp, '整個空的')); want.set('整個空的', 'dir');
put('單檔.txt', 'single');

let got = new Map(), clipboard = null, refuse = '', places = new Set();
const srv = http.createServer((q, r) => {
  const u = new URL(q.url, 'http://x');
  const json = (status, body) => { r.writeHead(status, { 'content-type': 'application/json' }); r.end(JSON.stringify(body)); };
  if (u.pathname.startsWith('/api/')) {
    const chunks = [];
    q.on('data', (d) => chunks.push(d));
    return q.on('end', () => {
      const body = Buffer.concat(chunks), h = q.headers;
      if (u.pathname === '/api/clipboard' && q.method === 'POST') { clipboard = JSON.parse(body); return json(200, {}); }
      if (u.pathname !== '/api/files/upload') return json(200, {});
      const rel = decodeURIComponent(h['x-relative-path'] || h['x-filename']);
      if (refuse && rel.endsWith(refuse)) return json(500, { error: 'Could not create destination file' });
      places.add(h['x-destination']);
      got.set(rel, h['x-entry-type'] === 'directory' ? 'dir' : body.length);
      json(200, { path: `${h['x-transfer-id']}/${rel}`, size: body.length });
    });
  }
  if (u.pathname === '/') {
    r.setHeader('content-type', 'text/html; charset=utf-8');
    return r.end(fs.readFileSync(path.join(web, 'index.html'), 'utf8').replace('<script type="module" src="/app.js"></script>', BENCH));
  }
  const f = path.join(web, path.normalize(u.pathname)); if (!fs.existsSync(f)) { r.statusCode = 404; return r.end(); }
  r.setHeader('content-type', types[path.extname(f)] || 'application/octet-stream'); r.end(fs.readFileSync(f));
}).listen(4803);

const ps = (script, env = {}) => execFileSync('powershell', ['-NoProfile', '-Sta', '-Command', `Add-Type -AssemblyName System.Windows.Forms; ${script}`], { encoding: 'utf8', env: { ...process.env, ...env } });
const saved = path.join(tmp, '.clipboard');
ps(`$o = [Windows.Forms.Clipboard]::GetDataObject(); $k = @{}; foreach ($f in 'UnicodeText','HTML Format') { if ($o -and $o.GetDataPresent($f)) { $k[$f] = $o.GetData($f) } }; $k | Export-Clixml $env:SAVED`, { SAVED: saved });
const copy = (names) => ps(`$l = New-Object Collections.Specialized.StringCollection; $env:NAMES -split '\\|' | % { [void]$l.Add((Join-Path $env:ROOT $_)) }; [Windows.Forms.Clipboard]::SetFileDropList($l)`, { ROOT: tmp, NAMES: names.join('|') });

const b = await puppeteer.launch({ executablePath: process.env.CHROME, headless: false, args: ['--no-sandbox', '--no-proxy-server', '--window-position=-2000,0'] });
let failed = 0;
const ok = (name, cond, extra = '') => { console.log(cond ? 'PASS' : 'FAIL', name, cond ? '' : extra); if (!cond) failed++; };
const paste = async (names) => {
  got = new Map(); clipboard = null; copy(names);
  const p = await b.newPage(); await p.goto('http://127.0.0.1:4803/'); await p.waitForFunction('window.ready');
  // 錯誤提示幾秒就收掉，出現過的都記下來
  await p.evaluate(() => { window.toasts = []; const t = document.querySelector('#transferToast'); new MutationObserver(() => toasts.push(t.textContent.trim())).observe(t, { subtree: true, childList: true, characterData: true }); });
  await p.keyboard.down('Control'); await p.keyboard.press('KeyV', { commands: ['paste'] }); await p.keyboard.up('Control');
  // 成功會把 V 送去遠端；失敗不送，改出現提示
  await p.waitForFunction((bad) => wire.some((e) => e.code === 'KeyV' && e.action === 'down') || (bad && toasts.some((t) => t.includes(bad))), { timeout: 30000 }, refuse).catch(() => {});
  const toast = await p.evaluate(() => toasts.at(-1) || '');
  await p.close();
  return toast;
};
const roots = () => (clipboard?.files || []).map((f) => f.slice(f.indexOf('/') + 1)).sort().join();
const missing = (prefix) => [...want].filter(([k, v]) => k.startsWith(prefix) && got.get(k) !== v).map(([k]) => k);

try {
  let toast = await paste(['單檔.txt']);
  ok('單一檔案', got.get('單檔.txt') === 6 && roots() === '單檔.txt', `${toast} ${roots()}`);
  toast = await paste(['資料夾']);
  const lost = missing('資料夾/');
  ok('資料夾：每個檔案和空資料夾都到了', !lost.length, `少 ${lost.length} 項，例如 ${lost[0]}　畫面訊息：${toast}`);
  ok('資料夾：剪貼簿只放最上層', roots() === '資料夾', roots());
  toast = await paste(['整個空的', '單檔.txt']);
  ok('空資料夾加單檔', got.get('整個空的') === 'dir' && got.get('單檔.txt') === 6 && roots() === ['單檔.txt', '整個空的'].sort().join(), `${toast} ${roots()}`);
  // 拖放和貼上共用同一套走訪
  got = new Map(); places = new Set();
  const d = await b.newPage(); await d.goto('http://127.0.0.1:4803/'); await d.waitForFunction('window.ready');
  const cdp = await d.createCDPSession();
  for (const type of ['dragEnter', 'dragOver', 'drop']) await cdp.send('Input.dispatchDragEvent', { type, x: 50, y: 50, data: { items: [], files: [path.join(tmp, '資料夾')], dragOperationsMask: 1 } });
  for (let i = 0; i < 100 && missing('資料夾/').length; i++) await new Promise((r) => setTimeout(r, 100));
  ok('拖放資料夾', !missing('資料夾/').length, `少 ${missing('資料夾/').length} 項`);
  ok('拖放沒指到資料夾時送到家目錄', [...places].join() === 'home', [...places].join());
  const said = await d.waitForFunction(() => document.body.textContent.includes('Saved to the Home folder'), { timeout: 10000 }).then(() => true, () => false);
  ok('完成提示寫家目錄', said, await d.$eval('#transferQueue', (t) => t.textContent.trim().replace(/\s+/g, ' ')));
  await d.close();
  refuse = '甲.txt';
  toast = await paste(['資料夾']);
  ok('失敗時指出是哪個檔案，且不改遠端剪貼簿', toast.includes('資料夾/甲.txt') && !clipboard, toast);
} finally {
  await b.close(); srv.close();
  ps(`$k = Import-Clixml $env:SAVED; if ($k.Count) { $d = New-Object Windows.Forms.DataObject; foreach ($f in $k.Keys) { $d.SetData($f, $k[$f]) }; [Windows.Forms.Clipboard]::SetDataObject($d, $true) } else { [Windows.Forms.Clipboard]::Clear() }`, { SAVED: saved });
  fs.rmSync(tmp, { recursive: true, force: true });
}
process.exitCode = failed ? 1 : 0; console.log(failed ? `${failed} 項失敗` : '全部通過');
