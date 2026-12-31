// 用假的後端測主控台和連線畫面，同時截圖（要先 npm i puppeteer-core，並用 CHROME 指定 Chrome 執行檔）
// 用法：node hub.mjs [截圖資料夾]
import puppeteer from 'puppeteer-core';
import http from 'node:http'; import fs from 'node:fs'; import path from 'node:path';
const out = process.argv[2] || 'shots'; fs.mkdirSync(out, { recursive: true });
const root = path.join(import.meta.dirname, '..');
const dist = path.join(root, 'ui/dist');
const CSP = JSON.parse(fs.readFileSync(path.join(root, 'src-tauri/tauri.conf.json'))).app.security.csp;
const types = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css' };
const srv = http.createServer((q, r) => { const u = new URL(q.url, 'http://x').pathname; const f = path.join(dist, u === '/' ? 'index.html' : u); if (!fs.existsSync(f)) { r.statusCode = 404; return r.end(); } r.setHeader('content-type', types[path.extname(f)]); r.setHeader('content-security-policy', CSP); r.end(fs.readFileSync(f)); }).listen(4801);
const b = await puppeteer.launch({ executablePath: process.env.CHROME, args: ['--no-sandbox', '--no-proxy-server'] }); const errs = []; let failed = 0;
const ok = (n, c, x = '') => { console.log(c ? 'PASS' : 'FAIL', n, c ? '' : x); if (!c) failed++; };
const wait = (ms) => new Promise(r => setTimeout(r, ms));
async function open(scheme = 'light', extra = [], size = { width: 1000, height: 640 }) {
  const p = await b.newPage();
  p.on('pageerror', e => errs.push(e.message)); p.on('console', m => m.type() === 'error' && !m.text().includes('404') && errs.push(m.text()));
  await p.setViewport({ ...size, deviceScaleFactor: 2 });
  await p.emulateMediaFeatures([{ name: 'prefers-color-scheme', value: scheme }, ...extra]);
  await p.evaluateOnNewDocument(() => {
    const base = { ownWindow: false, capture: true, allowInvalidCert: false, hasCredential: false };
    window.snap = { platform: 'windows', version: '0.9.0', captureReady: true, tailnet: { state: 'ok' }, hosts: [
      { ...base, id: 'url:http://192.168.1.20:8080', name: '客廳電腦', originalName: '客廳電腦', url: 'http://192.168.1.20:8080/', detail: 'http://192.168.1.20:8080', manual: true, hasCredential: true, health: 'online' },
      { ...base, id: 'ts:a', name: 'office-pc', originalName: 'office-pc', url: 'https://office-pc.tail1234.ts.net:7443/', detail: 'office-pc.tail1234.ts.net · 100.64.0.2 · windows', manual: false, health: 'offline' },
      { ...base, id: 'ts:b', name: '<img src=x onerror=alert(1)>', originalName: '<img src=x onerror=alert(1)>', url: 'https://b.ts.net:7443/', detail: 'b.ts.net · 100.64.0.5 · linux', manual: false, health: 'online' },
      { ...base, id: 'ts:c', name: 'nas', originalName: 'nas', url: 'https://nas.ts.net:7443/', detail: 'nas.ts.net · 100.64.0.9 · linux', manual: false, health: 'badCert' },
      { ...base, id: 'ts:d', name: 'studio-mac', originalName: 'studio-mac', url: 'https://studio-mac.ts.net:7443/', detail: 'studio-mac.ts.net · 100.64.0.11 · macOS', manual: false, health: 'online' },
      { ...base, id: 'ts:e', name: 'build-10', originalName: 'build-10', url: 'https://build-10.ts.net:7443/', detail: 'build-10.ts.net · 100.64.0.20 · linux', manual: false, health: 'checking' },
      { ...base, id: 'ts:f', name: 'build-9', originalName: 'build-9', url: 'https://build-9.ts.net:7443/', detail: 'build-9.ts.net · 100.64.0.19 · linux', manual: false, health: 'checking' },
    ] };
    window.calls = []; const cbs = {}; let n = 0; window.on = {}; window.held = {};
    window.fire = (e, x) => window.on[e]({ event: e, id: 1, payload: x });
    window.layout = { tabs: [], active: null, windows: [] };
    window.setTabs = (ids, active, windows = []) => { window.layout = { tabs: ids.map((i) => ({ label: 'session-' + i, id: 'ts:' + i, name: window.snap.hosts.find(h => h.id === 'ts:' + i).name, status: window.tabStatus?.[i] ?? 'ready' })), active: active ? 'session-' + active : null, windows }; window.fire('tabs', window.layout); };
    window.__TAURI_INTERNALS__ = { transformCallback: (f) => (cbs[++n] = f, n), unregisterCallback() {}, invoke: async (cmd, args) => {
      if (cmd === 'plugin:event|listen') { window.on[args.event] = cbs[args.handler]; return 1; }
      if (cmd === 'snapshot') { if (window.hang) await new Promise(() => {}); return window.snap; }
      if (cmd === 'tabs') return window.layout; if (cmd === 'transfer_summary') return { running: 0, failed: 0, sent: 0, total: 0 }; if (cmd === 'transfers') return window.queue ?? [];
      if (cmd === 'set_inset') { window.inset = args; return null; } if (cmd === 'cover') { (window.covers ??= []).push(args.on); return null; }
      if (cmd === 'machine_status') return { installed: false, enabled: false };
      if (cmd === 'check_update') { window.checks = (window.checks ?? 0) + 1; const r = localStorage.getItem('test.update'); if (r === 'offline') throw '連不上 GitHub，請確認網路'; return r && { version: r, installable: !!localStorage.getItem('test.installable') }; }
      window.calls.push([cmd, args]);
      if (cmd === 'install_update') throw '下載或驗證失敗，沒有安裝：簽章不符';
      if (window.slow) await new Promise(r => setTimeout(r, window.slow));
      if (cmd === 'add_host') { if (args.address === 'bad') throw '看不懂這個位址'; window.snap = { ...window.snap, hosts: [...window.snap.hosts, { ...base, id: 'url:new', name: args.name || args.address, originalName: args.name || args.address, url: 'https://new:7443/', detail: 'https://new:7443', manual: true, health: 'checking' }] }; window.fire('state', window.snap); }
      if (cmd === 'rename_host') { if (args.name === 'fail') throw '無法寫入 hosts.json'; window.snap = { ...window.snap, hosts: window.snap.hosts.map(h => h.id === args.id ? { ...h, name: args.name.trim() || h.originalName } : h) }; window.fire('state', window.snap); }
      if (cmd === 'open_host' && args.id === 'ts:c') throw '找不到這台主機';
      return null; } };
  });
  return p;
}
const go = async (p) => { await p.goto('http://127.0.0.1:4801/'); await p.waitForSelector('[data-id]'); await wait(60); };
const names = (p) => p.$$eval('.row:not([hidden]) .name', e => e.map(x => x.textContent));
const calls = (p) => p.evaluate(() => window.calls.splice(0));
const text = (p, s) => p.$eval(s, e => e.textContent);
const active = (p) => p.evaluate(() => document.activeElement.closest('[data-id]')?.dataset.id ?? document.activeElement.id);

const p = await open(); await go(p);
let n = await names(p); ok('排序：在線優先、同狀態按名稱、數字照大小', n.join() === '<img src=x onerror=alert(1)>,客廳電腦,studio-mac,nas,build-9,build-10,office-pc', n.join());
ok('狀態有文字', (await p.$$eval('.sub', e => e.map(x => x.textContent.split(' ')[0]).join())).includes('憑證無法驗證'));
await p.screenshot({ path: `${out}/list-light.png` });
const row = (i) => p.$$('.row:not([hidden])').then(r => r[i]);
await (await row(0)).click(); ok('點一下只選取', (await calls(p)).length === 0 && await p.$eval('[data-id="ts:b"]', e => e.getAttribute('aria-selected')) === 'true');
await p.mouse.move(600, 300); await p.screenshot({ path: `${out}/selected-light.png` });
await (await row(0)).click({ count: 2 }); ok('連按兩下開啟一次', JSON.stringify(await calls(p)) === '[["open_host",{"id":"ts:b"}]]');
for (let k = 0; k < 3; k++) await p.keyboard.press('ArrowDown'); ok('方向鍵移動', await active(p) === 'ts:c', await active(p));
await p.keyboard.press('Enter'); await wait(50); ok('開啟失敗的說明', (await text(p, '#alert h3')) === '無法開啟「nas」' && (await text(p, '#alert .lead')) === '找不到這台主機');
await wait(200); await p.screenshot({ path: `${out}/alert-light.png` });
ok('提示還開著（同一次按鍵不會把它按掉）', await p.$eval('#alert', d => d.open)); await p.keyboard.press('Enter'); await wait(50); ok('Return 關掉提示並回到清單', await active(p) === 'ts:c' && !(await p.$eval('#alert', d => d.open)));
await calls(p); await p.keyboard.press('End'); ok('End 到最後', await active(p) === 'ts:a'); await p.keyboard.press('Home'); ok('Home 到第一', await active(p) === 'ts:b', await active(p)); await p.keyboard.press('ArrowDown');
await p.keyboard.press('ArrowRight'); await p.keyboard.press('Enter'); await wait(50); ok('鍵盤打開設定', (await text(p, '#sheet h3')) === '客廳電腦');
await wait(200); await p.screenshot({ path: `${out}/settings-light.png` });
await p.focus('#sheet [role=switch]'); await p.keyboard.press('Space'); await p.type('#f-code', 'AB12CD'); await p.keyboard.press('Enter'); await wait(60);
ok('儲存設定和存取碼', JSON.stringify(await calls(p)) === JSON.stringify([['set_prefs', { id: 'url:http://192.168.1.20:8080', capture: false, allowInvalidCert: false }], ['set_credential', { id: 'url:http://192.168.1.20:8080', code: 'AB12CD' }]]));
ok('關閉後焦點回到按鈕', (await active(p)).startsWith('url:'), await active(p));
// 忘記存取碼
await p.hover('[data-id^="url:"]'); await p.click('[data-id^="url:"] .info'); await wait(30); await (await p.$('#sheet .with-button .btn')).click(); await wait(50);
ok('忘記存取碼立即生效、對話框留著', (await calls(p))[0][0] === 'clear_credential' && await p.$eval('#sheet', d => d.open) && !(await p.$('#sheet .with-button .btn')));
await (await p.$('#sheet .lead-end')).click(); await wait(250); await p.screenshot({ path: `${out}/remove-light.png` });
ok('移除前先問、Return 不會刪', (await p.evaluate(() => document.activeElement.textContent)) === '取消'); await p.keyboard.press('Enter'); await wait(30);
ok('取消後什麼都沒刪', (await calls(p)).length === 0 && await p.$eval('#sheet', d => d.open));
await (await p.$('#sheet .lead-end')).click(); await (await p.$('#alert .danger')).click(); await wait(50); ok('確認後才移除', (await calls(p))[0][0] === 'remove_host' && !(await p.$eval('#sheet', d => d.open)));
// 新增
await p.keyboard.down('Control'); await p.keyboard.press('n'); await p.keyboard.up('Control'); await wait(30);
ok('Ctrl+N 開啟新增、沒填不能按', await p.$eval('#sheet .main', b => b.disabled)); await wait(200); await p.screenshot({ path: `${out}/add-light.png` });
await p.type('#f-address', 'bad'); await p.keyboard.press('Enter'); await wait(60); ok('錯誤顯示在欄位旁', (await text(p, '#f-address-error')) === '看不懂這個位址' && await p.$eval('#f-address', e => e.getAttribute('aria-invalid')) === 'true');
await p.screenshot({ path: `${out}/add-error-light.png` });
await p.keyboard.down('Control'); await p.keyboard.press('a'); await p.keyboard.up('Control'); await p.type('#f-address', 'new'); ok('改字後錯誤消失', await p.$eval('#f-address-error', e => e.hidden)); await p.keyboard.press('Enter'); await wait(60);
ok('新增後關閉並選取新主機', !(await p.$eval('#sheet', d => d.open)) && await p.$eval('[data-id="url:new"]', e => e.getAttribute('aria-selected')) === 'true');
await calls(p);
// 右鍵選單
await (await row(2)).click({ button: 'right' }); let c = (await calls(p))[0]; ok('右鍵選單送出螢幕像素座標', c[0] === 'host_menu' && c[1].id === 'ts:d' && c[1].x > 100 && c[1].tab === false, JSON.stringify(c));
await p.evaluate(() => fire('menu', 'edit|ts:d')); await wait(30); ok('選單動作：設定', (await text(p, '#sheet h3')) === 'studio-mac'); 
ok('https 主機才有自簽憑證選項', (await p.$$('#sheet [role=switch]')).length === 2); await p.keyboard.press('Escape'); await wait(30);
await p.evaluate(() => fire('menu', 'edit|__proto__')); await wait(30); ok('不存在的主機不動作', !(await p.$eval('#sheet', d => d.open)));
// 重新命名
await p.evaluate(() => fire('menu', 'rename|ts:d')); await wait(30); ok('選單：重新命名，文字先全選', (await text(p, '#sheet h3')) === '重新命名「studio-mac」' && await p.evaluate(() => document.activeElement.id === 'f-name' && document.activeElement.selectionEnd === 10));
await wait(200); await p.screenshot({ path: `${out}/rename-light.png` });
await p.keyboard.type('fail'); await p.keyboard.press('Enter'); await wait(60); ok('存不了時說明原因、對話框留著', (await text(p, '#f-name-error')) === '無法寫入 hosts.json' && await p.$eval('#sheet', d => d.open));
await calls(p); await p.$eval('#f-name', e => e.select()); await p.keyboard.type('<b>剪輯機'); await p.keyboard.press('Enter'); await wait(60);
ok('改名後列表立刻更新，名稱只當文字', JSON.stringify(await calls(p)) === '[["rename_host",{"id":"ts:d","name":"<b>剪輯機"}]]' && (await names(p)).includes('<b>剪輯機') && !(await p.$eval('#sheet', d => d.open)));
await p.type('#filter', 'studio-mac'); ok('用原本的名字也搜尋得到', (await names(p)).join() === '<b>剪輯機'); await p.click('#clear');
await p.evaluate(() => fire('state', { ...window.snap, hosts: window.snap.hosts.map(h => ({ ...h })) })); ok('重新整理後名字還在', (await names(p)).includes('<b>剪輯機'));
await p.focus('[data-id="ts:d"]'); await p.keyboard.press('F2'); await wait(30); await p.keyboard.press('Backspace'); await p.keyboard.press('Enter'); await wait(60); ok('F2 改名，清空就恢復原名', (await names(p)).includes('studio-mac'));
await p.evaluate(() => fire('menu', 'edit|ts:d')); await wait(30); await calls(p); await p.$eval('#f-name', e => e.select()); await p.keyboard.type('剪輯'); await p.keyboard.press('Enter'); await wait(60);
ok('設定裡也能改名', (await calls(p)).map(c => c[0]).join() === 'rename_host,set_prefs' && (await names(p)).includes('剪輯')); await p.evaluate(() => { window.snap = { ...window.snap, hosts: window.snap.hosts.map(h => h.id === 'ts:d' ? { ...h, name: h.originalName } : h) }; fire('state', window.snap); }); await calls(p);
// 健康更新：滑鼠在清單上不換順序，離開後才換
await p.evaluate(() => document.activeElement.blur()); await (await row(4)).hover(); const before = (await names(p)).join();
await p.evaluate(() => fire('health', [['ts:a', 'online'], ['ts:b', 'offline']])); await wait(400); ok('滑鼠在清單上時順序不動、文字有更新', (await names(p)).join() === before && (await text(p, '[data-id="ts:a"] .sub')).startsWith('在線'));
await p.mouse.move(600, 300); await wait(450); n = await names(p); ok('離開後重新排序', n.at(-1).startsWith('<img') && n.indexOf('office-pc') < n.indexOf('nas'), n.join());
ok('頁尾統計', (await text(p, '#footer')) === '3 台在線，共 8 台', await text(p, '#footer'));
// 搜尋
await p.keyboard.down('Control'); await p.keyboard.press('f'); await p.keyboard.up('Control'); await p.keyboard.type('BUILD'); ok('搜尋不分大小寫', (await names(p)).join() === 'build-9,build-10');
await p.screenshot({ path: `${out}/search-light.png` });
await p.keyboard.type('zz'); await wait(30); ok('沒有結果的說明', (await text(p, '#empty h3')) === '沒有符合「BUILDzz」的主機'); await p.screenshot({ path: `${out}/noresult-light.png` });
await p.keyboard.press('Escape'); ok('Esc 清除搜尋', (await names(p)).length === 8);
await p.keyboard.type('office'); await calls(p); await p.keyboard.press('Enter'); await wait(30); ok('只剩一台時 Enter 開啟', JSON.stringify(await calls(p)) === '[["open_host",{"id":"ts:a"}]]'); await p.click('#clear'); ok('清除按鈕', (await names(p)).length === 8 && await active(p) === 'filter');
// 重新整理
await p.evaluate(() => window.slow = 700); await p.click('#refresh'); await p.click('#refresh'); await wait(100); ok('重新整理時轉圈、不重複送', await p.$eval('#refresh', e => e.classList.contains('spin')) && (await calls(p)).length === 1); await wait(800); ok('更新完停止', !(await p.$eval('#refresh', e => e.classList.contains('spin'))));
// 開啟中
await (await row(2)).click({ count: 2 }); await wait(50); ok('開啟中的提示', (await p.$eval('.opening .sub', e => e.textContent)).startsWith('開啟中')); await wait(800); ok('開好後恢復', !(await p.$('.opening'))); await p.evaluate(() => window.slow = 0);
// 被移除的主機原本有焦點
await p.evaluate(() => { snap = { ...snap, hosts: snap.hosts.filter(h => h.id !== document.activeElement.dataset.id) }; fire('state', snap); }); ok('主機消失時焦點移到隔壁', (await active(p)) !== '' && (await names(p)).length === 7, await active(p));
// 失去焦點
await p.evaluate(() => dispatchEvent(new Event('blur'))); await p.screenshot({ path: `${out}/inactive-light.png` });
// Tab 順序只有一個列
ok('清單只佔一個 Tab 位置', (await p.$$('.row[tabindex="0"]')).length === 1);
await p.close();

// 側邊欄、分頁列
{
  const t = await open(); await go(t);
  const inset = () => t.evaluate(() => window.inset);
  const tabs = () => t.$$eval('.tab', e => e.map(x => x.querySelector('.label').textContent + (x.getAttribute('aria-selected') === 'true' ? '*' : '')).join());
  const combo = async (...keys) => { for (const k of keys.slice(0, -1)) await t.keyboard.down(k); await t.keyboard.press(keys.at(-1)); for (const k of keys.slice(0, -1).reverse()) await t.keyboard.up(k); await wait(40); };
  let i = await inset(); ok('回報遠端畫面的位置（實體像素）', i.left === 241 * 2 && i.top === 44 * 2, JSON.stringify(i));
  ok('沒有分頁時說明怎麼開', (await text(t, '#stage')).includes('連按兩下'));
  await t.evaluate(() => { window.tabStatus = { d: 'connecting', a: 'failed' }; setTabs(['b', 'd', 'a'], 'b', ['ts:f']); }); await wait(30);
  ok('分頁順序和目前的分頁', await tabs() === '<img src=x onerror=alert(1)>*,studio-mac,office-pc', await tabs());
  ok('列表跟著選到目前的分頁', await t.$eval('[data-id="ts:b"]', e => e.getAttribute('aria-selected')) === 'true');
  ok('列表標出已開啟的主機，含獨立視窗', (await t.$$eval('.row.open', e => e.map(x => x.dataset.id).sort().join())) === 'ts:a,ts:b,ts:d,ts:f' && (await text(t, '[data-id="ts:f"] .sub')).startsWith('已開啟'));
  ok('連線狀態唸得出來', (await t.$$eval('.tab', e => e.map(x => x.getAttribute('aria-label')).slice(1).join())) === 'studio-mac，連線中,office-pc，連不上');
  await calls(t); await (await t.$$('.tab .label'))[1].click(); ok('點分頁切換', JSON.stringify(await calls(t)) === '[["select_tab",{"id":"ts:d"}]]');
  await t.click('[data-id="ts:f"] .name'); ok('點列表裡已開啟的主機就切過去', JSON.stringify(await calls(t)) === '[["select_tab",{"id":"ts:f"}]]');
  await t.click('[data-id="ts:e"] .name'); ok('點沒開的主機只選取', (await calls(t)).length === 0);
  await (await t.$$('.tab button'))[0].click(); ok('關閉按鈕只關不切', JSON.stringify(await calls(t)) === '[["close_host",{"id":"ts:b"}]]');
  await (await t.$$('.tab .label'))[2].click({ button: 'middle' }); ok('中鍵關閉', JSON.stringify(await calls(t)) === '[["close_host",{"id":"ts:a"}]]');
  await (await t.$$('.tab .label'))[1].click({ button: 'right' }); let m = (await calls(t))[0]; ok('分頁右鍵選單', m[0] === 'host_menu' && m[1].id === 'ts:d' && m[1].tab === true, JSON.stringify(m));
  await t.focus('.tab[aria-selected="true"]'); await t.keyboard.press('ArrowRight'); await t.keyboard.press('Enter'); ok('鍵盤在分頁列移動和切換', JSON.stringify(await calls(t)) === '[["select_tab",{"id":"ts:d"}]]');
  await t.keyboard.press('Delete'); ok('Delete 關閉分頁', JSON.stringify(await calls(t)) === '[["close_host",{"id":"ts:d"}]]');
  await combo('Control', 'Tab'); ok('Ctrl+Tab 下一個', JSON.stringify(await calls(t)) === '[["select_tab",{"id":"ts:d"}]]');
  await combo('Control', 'Shift', 'Tab'); ok('Ctrl+Shift+Tab 上一個（繞回最後）', JSON.stringify(await calls(t)) === '[["select_tab",{"id":"ts:a"}]]');
  await combo('Control', 'w'); ok('Ctrl+W 關目前的分頁', JSON.stringify(await calls(t)) === '[["close_host",{"id":"ts:b"}]]');
  await t.evaluate(() => fire('menu', 'window|ts:d')); await wait(30); ok('選單：移到新視窗', JSON.stringify(await calls(t)) === '[["place_host",{"id":"ts:d","ownWindow":true}]]');
  await t.evaluate(() => fire('menu', 'tab|ts:f')); await wait(30); ok('選單：放回分頁', JSON.stringify(await calls(t)) === '[["place_host",{"id":"ts:f","ownWindow":false}]]');
  await t.evaluate(() => fire('menu', 'others|ts:d')); await wait(30); ok('選單：關閉其他分頁', (await calls(t)).map(([c, a]) => c + a.id).join() === 'select_tabts:d,close_hostts:b,close_hostts:a');
  await t.evaluate(() => fire('menu', 'send|ts:d')); await wait(30); ok('選單：傳送檔案', JSON.stringify(await calls(t)) === '[["show_transfers",{"id":"ts:d"}]]');
  await t.click('#transfers'); await wait(30); ok('傳輸按鈕帶目前的主機', JSON.stringify(await calls(t)) === '[["show_transfers",{"id":"ts:b"}]]');
  // 對話框開著時遠端畫面讓開
  await t.evaluate(() => { window.covers = []; fire('menu', 'edit|ts:d'); }); await wait(30); await t.click('#sheet .lead-end'); await t.keyboard.press('Escape'); await wait(30); await t.keyboard.press('Escape'); await wait(60); ok('對話框開關時通知遠端畫面讓開', (await t.evaluate(() => covers.join())) === 'true,false', await t.evaluate(() => covers.join()));
  // 側邊欄：拖寬、鍵盤、隱藏、變窄自動收起
  await t.mouse.move(239, 300); await t.mouse.down(); await t.mouse.move(300, 300, { steps: 4 }); await t.mouse.up(); await wait(60); i = await inset(); ok('拖分隔線改寬度', i.left === 302 * 2, JSON.stringify(i));
  await t.mouse.move(300, 300); await t.mouse.down(); await t.mouse.move(900, 300, { steps: 4 }); await t.mouse.up(); await wait(60); ok('寬度有上限', (await inset()).left === 401 * 2);
  await t.focus('#divider'); await t.keyboard.press('Home'); await wait(60); ok('鍵盤調寬度、有下限', (await inset()).left === 201 * 2 && await t.$eval('#divider', d => d.getAttribute('aria-valuenow')) === '200');
  await combo('Control', 'Shift', 'B'); await wait(60); ok('Ctrl+Shift+B 隱藏側邊欄，遠端畫面往左補滿', (await inset()).left === 0 && await t.$eval('#sidebar', e => e.hidden)); await t.screenshot({ path: `${out}/nosidebar.png` });
  await combo('Control', 'f'); await wait(60); ok('Ctrl+F 把側邊欄叫回來並進搜尋', !(await t.$eval('#sidebar', e => e.hidden)) && await active(t) === 'filter');
  await t.setViewport({ width: 520, height: 500, deviceScaleFactor: 2 }); await wait(120); ok('視窗變窄自動收起', await t.$eval('#sidebar', e => e.hidden) && (await inset()).left === 0);
  await t.setViewport({ width: 1000, height: 640, deviceScaleFactor: 1.5 }); await wait(120); i = await inset(); ok('變寬再打開；換到 150% 螢幕重新回報', !(await t.$eval('#sidebar', e => e.hidden)) && i.left === 301.5 && i.top === 75 * 1.5, JSON.stringify(i));
  await t.reload(); await t.waitForSelector('[data-id]'); await wait(80); ok('記住側邊欄寬度', (await inset()).left === 301.5); await t.evaluate(() => localStorage.clear());
  await t.setViewport({ width: 520, height: 500, deviceScaleFactor: 1.5 }); await wait(80); ok('窄視窗沒有分頁時列表留著', !(await t.$eval('#sidebar', e => e.hidden))); await t.setViewport({ width: 1000, height: 640, deviceScaleFactor: 1.5 }); await wait(80);
  // 拖檔案到主機上
  await calls(t); const at = await t.$eval('[data-id="ts:d"]', e => { const r = e.getBoundingClientRect(); return { x: (r.left + 40) * devicePixelRatio, y: (r.top + 10) * devicePixelRatio }; });
  await t.evaluate((position) => { fire('tauri://drag-enter', { paths: ['C:\\a.txt'], position }); fire('tauri://drag-over', { position }); }, at); ok('只標出滑鼠下的主機', (await t.$$eval('.drop', e => e.map(x => x.dataset.id).join())) === 'ts:d'); await t.screenshot({ path: `${out}/drop-row.png` });
  await t.evaluate((position) => fire('tauri://drag-drop', { paths: ['C:\\a.txt'], position }), at); await wait(40); let d = await calls(t); ok('放開後送到那一台並打開傳輸視窗', JSON.stringify(d) === JSON.stringify([['send_files', { id: 'ts:d', to: 'downloads', paths: ['C:\\a.txt'] }], ['show_transfers', { id: 'ts:d' }]]) && !(await t.$('.drop')), JSON.stringify(d));
  await t.evaluate(() => fire('tauri://drag-drop', { paths: ['C:\\a.txt'], position: { x: 1200, y: 600 } })); await wait(30); ok('放在別的地方不會亂送', (await calls(t)).length === 0);
  // 很多分頁
  await t.evaluate(() => { snap = { ...snap, hosts: [...snap.hosts, ...Array.from({ length: 20 }, (_, k) => ({ ...snap.hosts[1], id: 'ts:x' + k, name: 'server-' + k }))] }; fire('state', snap); setTabs(Array.from({ length: 20 }, (_, k) => 'x' + k), 'x19'); }); await wait(60);
  ok('分頁太多時捲動，目前的看得到、傳輸按鈕還在', await t.evaluate(() => { const r = document.querySelector('.tab[aria-selected="true"]').getBoundingClientRect(); const s = document.querySelector('#tabs').getBoundingClientRect(); return r.left >= s.left && r.right <= s.right + 1 && document.querySelector('#transfers').getBoundingClientRect().right <= innerWidth && document.documentElement.scrollWidth <= innerWidth; })); await t.screenshot({ path: `${out}/many-tabs.png` });
  await t.evaluate(() => fire('summary', { running: 2, failed: 0, sent: 45, total: 100 })); ok('按鈕上的進度', (await t.$eval('#transfers', b => b.getAttribute('aria-label'))) === '傳輸檔案，2 個進行中，完成 45%' && await t.$eval('#total', x => x.value) === 0.45);
  await t.close();
}

// 傳輸視窗
for (const scheme of ['light', 'dark']) {
  const f = await open(scheme, [], { width: 560, height: 520 }); await f.goto('http://127.0.0.1:4801/transfers.html#ts%3Ad'); await wait(80);
  const pick = (s) => f.$eval(s, e => e.value);
  await f.screenshot({ path: `${out}/transfers-empty-${scheme}.png` });
  if (scheme === 'light') {
    ok('傳輸視窗：先選好指定的主機', await pick('#host') === 'ts:d' && await pick('#to') === 'downloads');
    ok('離線的主機排後面並標示', (await f.$$eval('#host option', o => o.map(x => x.textContent))).at(-1) === 'office-pc（離線）');
    await calls(f); await f.click('#files'); await f.select('#to', 'desktop'); await f.click('#folder'); let c = await calls(f); ok('加入檔案和資料夾', JSON.stringify(c) === JSON.stringify([['pick_files', { id: 'ts:d', to: 'downloads', folder: false }], ['pick_files', { id: 'ts:d', to: 'desktop', folder: true }]]), JSON.stringify(c));
    await f.evaluate(() => fire('tauri://drag-over', { position: { x: 300, y: 600 } })); ok('拖曳時整區亮起', await f.$eval('body', b => b.classList.contains('dropping'))); await f.screenshot({ path: `${out}/transfers-drop.png` });
    await f.evaluate(() => fire('tauri://drag-drop', { paths: ['C:\\b & c'], position: { x: 300, y: 600 } })); await wait(30); c = await calls(f); ok('拖放送出', JSON.stringify(c) === JSON.stringify([['send_files', { id: 'ts:d', to: 'desktop', paths: ['C:\\b & c'] }]]) && !(await f.$eval('body', b => b.classList.contains('dropping'))));
    await f.evaluate(() => fire('target', 'ts:e')); ok('從別台打開時換主機', await pick('#host') === 'ts:e');
    await f.evaluate(() => fire('state', { ...snap, hosts: snap.hosts.filter(h => h.id !== 'ts:a') })); ok('清單更新後選的主機不變', await pick('#host') === 'ts:e');
  }
  await f.evaluate(() => { const j = { receive: false, host: 'office-pc', to: 'downloads', files: [0, 1], left: null, current: '', message: '' }; window.queue = [
    { ...j, id: 1, title: '舊的 <b>報告</b>.pdf', state: 'done', sent: 2400000, total: 2400000, files: [1, 1] },
    { ...j, id: 2, title: 'screenshot.png', receive: true, host: '客廳電腦', to: '', state: 'done', sent: 812000, total: 812000, files: [1, 1] },
    { ...j, id: 3, title: 'backup.zip', state: 'failed', sent: 41000000, total: 90000000, message: '連線中斷了。確認「office-pc」還開著，再試一次。' },
    { ...j, id: 4, title: '專案資料', to: 'desktop', state: 'active', sent: 318400000, total: 734000000, files: [128, 342], left: 96 },
    { ...j, id: 5, title: 'video.mp4', host: 'studio-mac', state: 'waiting', sent: 0, total: 0 } ]; fire('transfers', queue); }); await wait(60);
  await f.screenshot({ path: `${out}/transfers-${scheme}.png` });
  if (scheme === 'light') {
    ok('新的在上面、名稱只當文字', (await f.$$eval('.job .name', e => e.map(x => x.textContent).join())) === 'video.mp4,專案資料,backup.zip,screenshot.png,舊的 <b>報告</b>.pdf');
    ok('進度文字', (await f.$$eval('.job .sub', e => e.map(x => x.textContent)))[2] === '到 office-pc 的桌面 · 318.4 MB，共 734.0 MB · 128／342 個檔案 · 剩 2 分鐘', (await f.$$eval('.job .sub', e => e.map(x => x.textContent)))[2]);
    ok('進度條', Math.abs(await f.$$eval('.job progress', e => e[1].value) - 0.4338) < 0.001);
    await calls(f); for (const s of ['取消 專案資料', '重試 backup.zip', '顯示 screenshot.png']) await f.click(`[aria-label="${s}"]`); await f.click('#clear'); ok('取消、重試、顯示、清除', (await calls(f)).map(([c, a]) => c + (a?.id ?? '')).join() === 'cancel_transfer4,retry_transfer3,reveal_transfer2,clear_transfers');
    await f.evaluate(() => { queue[3] = { ...queue[3], state: 'canceled' }; fire('transfers', queue.slice(1)); }); ok('更新後清掉不在的', (await f.$$('.job')).length === 4 && !!(await f.$('[aria-label="重試 專案資料"]')));
    await f.setViewport({ width: 280, height: 260, deviceScaleFactor: 2 }); ok('放大 200% 不會左右捲動', await f.evaluate(() => document.documentElement.scrollWidth <= innerWidth && document.querySelector('main').scrollWidth <= document.querySelector('main').clientWidth)); await f.screenshot({ path: `${out}/transfers-200.png` });
    await f.setViewport({ width: 560, height: 520, deviceScaleFactor: 2 });
    await f.evaluate(() => { fire('state', { ...snap, hosts: [] }); fire('transfers', []); }); ok('沒有主機時不能加檔案', await f.$eval('#files', x => x.disabled) && (await text(f, '#empty')).includes('還沒有主機'));
  }
  await f.close();
}


// 其他狀態與外觀
for (const scheme of ['light', 'dark']) {
  const q = await open(scheme); await go(q); await (await q.$$('.row'))[1].click(); await q.mouse.move(5, 5); await q.screenshot({ path: `${out}/list-${scheme}2.png` });
  await q.hover('[data-id="ts:d"]'); await q.click('[data-id="ts:d"] .info'); await wait(200); await q.screenshot({ path: `${out}/settings-${scheme}2.png` }); await q.keyboard.press('Escape');
  await q.evaluate(() => fire('state', { ...snap, platform: 'macos', captureReady: false, tailnet: { state: 'notRunning', detail: 'NeedsLogin' } })); await wait(30); await q.screenshot({ path: `${out}/notices-${scheme}.png` });
  for (const [k, s] of Object.entries({ none: { state: 'ok' }, missing: { state: 'missing' }, failed: { state: 'failed', detail: 'Tailscale 5 秒內沒有回應' } })) { await q.evaluate((s) => fire('state', { ...snap, hosts: [], tailnet: s }), s); await wait(30); await q.screenshot({ path: `${out}/empty-${k}-${scheme}.png` }); }
  await q.close();
  const l = await open(scheme); await l.evaluateOnNewDocument(() => window.hang = true); await l.goto('http://127.0.0.1:4801/'); await wait(100); await l.screenshot({ path: `${out}/loading-${scheme}.png` }); await l.close();
}
const hc = await open('light', []); await hc.emulateMediaFeatures([{ name: 'prefers-reduced-motion', value: 'reduce' }]); const cdp = await hc.createCDPSession(); await cdp.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-contrast', value: 'more' }, { name: 'prefers-reduced-motion', value: 'reduce' }] }); await go(hc); await hc.screenshot({ path: `${out}/contrast.png` });
ok('減少動態時狀態不轉', await hc.$eval('[data-health=checking] .status', e => getComputedStyle(e).animationName) === 'none'); await hc.close();
const small = await open('light', [], { width: 220, height: 310 }); await go(small); ok('放大 200% 不會左右捲動', await small.evaluate(() => document.documentElement.scrollWidth <= innerWidth && document.querySelector('#hosts').scrollWidth <= document.querySelector('#hosts').clientWidth)); await small.click('#add'); await wait(200); await small.screenshot({ path: `${out}/zoom200.png` }); ok('放大後對話框放得下', await small.evaluate(() => { const r = document.querySelector('#sheet').getBoundingClientRect(); return r.left >= 0 && r.right <= innerWidth && r.bottom <= innerHeight; })); await small.close();
// 遠端視窗連線畫面
const s = await open('dark', [], { width: 900, height: 560 }); await s.goto('http://127.0.0.1:4801/session.html#name=' + new URLSearchParams({ n: '客廳 <b>電腦</b>' }).toString().slice(2)); await wait(50);
ok('連線畫面顯示名稱', (await text(s, '#title')) === '正在連線到「客廳 <b>電腦</b>」', await text(s, '#title')); await s.screenshot({ path: `${out}/connecting.png` });
await s.evaluate(() => connectFailed('offline', true)); await s.screenshot({ path: `${out}/connect-offline.png` }); ok('連不上的說明和重試', (await text(s, '#title')).startsWith('連不上') && await active(s) === 'retry');
await s.evaluate(() => connectFailed('cert', true)); await s.screenshot({ path: `${out}/connect-cert.png` });
await Promise.all([s.waitForNavigation(), s.click('#retry')]); ok('再試一次會重新載入', (await text(s, '#title')).startsWith('正在連線')); await s.close();
// 軟體更新
for (const scheme of ['light', 'dark']) {
  const u = await open(scheme); await go(u);
  const reload = async () => { await u.reload(); await u.waitForSelector('[data-id]'); await wait(80); await u.click('#settings'); await wait(80); };
  const shown = (s) => u.$eval('#machine-content', (e, s) => e.innerText.includes(s), s);
  const marked = () => u.$eval('#update-mark', (e) => !e.hidden && e.offsetWidth > 0);
  const press = async (label) => { for (const b of await u.$$('#machine-content button')) if (await b.evaluate((e, l) => e.textContent === l, label)) return void (await b.click()); throw new Error('找不到按鈕 ' + label); };
  await u.evaluate(() => localStorage.clear()); await reload();
  ok('預設啟動時自動檢查一次', await u.evaluate(() => window.checks) === 1);
  ok('顯示目前版本與無新版', await shown('目前版本 0.9.0') && await shown('沒有更新的版本') && !(await shown('打開下載頁')));
  ok('沒有新版時設定按鈕沒有標記', !(await marked()));
  await u.screenshot({ path: `${out}/update-none-${scheme}.png` });
  await u.evaluate(() => localStorage.setItem('test.update', '0.10.0'));
  await press('檢查更新'); await wait(60); ok('顯示有新版', await shown('有新版 0.10.0'));
  ok('手動查到後設定按鈕有標記，也唸得出來', await marked() && !!(await u.$('::-p-aria([name="設定 有新版"][role="button"])')));
  await u.screenshot({ path: `${out}/update-new-${scheme}.png` });
  await calls(u); await press('打開下載頁'); await wait(40); ok('開下載頁不帶網址', JSON.stringify(await calls(u)) === '[["open_releases",{}]]');
  ok('不能直接安裝時沒有安裝按鈕', await u.$$eval('#machine-content button', (b) => b.every((e) => !e.textContent.startsWith('下載並安裝') || e.hidden)));
  await u.evaluate(() => localStorage.setItem('test.installable', '1')); await press('檢查更新'); await wait(60);
  await u.screenshot({ path: `${out}/update-install-${scheme}.png` });
  await calls(u); await press('下載並安裝…'); await wait(200);
  ok('安裝前先確認並提示會中斷連線', (await text(u, '#ask')).includes('都會中斷') && JSON.stringify(await calls(u)) === '[]');
  await u.screenshot({ path: `${out}/update-confirm-${scheme}.png` });
  await u.keyboard.press('Escape'); await wait(60); ok('取消就不安裝', JSON.stringify(await calls(u)) === '[]');
  await press('下載並安裝…'); await wait(200); await u.click('#ask button.main'); await wait(60);
  ok('確認後才安裝', JSON.stringify(await calls(u)) === '[["install_update",{}]]');
  ok('安裝失敗顯示原因', await shown('沒有安裝：簽章不符'));
  // 啟動時的自動檢查也要標，不必打開設定頁
  await u.reload(); await u.waitForSelector('[data-id]'); await wait(80); ok('自動查到後設定按鈕有標記', await marked());
  await u.screenshot({ path: `${out}/update-mark-${scheme}.png` });
  await u.click('#settings'); await wait(80);
  await u.click('#machine-content [role=switch]'); ok('關掉自動檢查，自動查到的標記收起', !(await marked()));
  await press('檢查更新'); await wait(60); ok('關掉後手動查到仍會標', await marked());
  await u.click('#machine-content [role=switch]');
  await u.evaluate(() => localStorage.setItem('test.update', 'offline'));
  await press('檢查更新'); await wait(60); ok('手動檢查失敗顯示原因', await shown('無法檢查更新：連不上 GitHub'));
  await u.screenshot({ path: `${out}/update-offline-${scheme}.png` });
  await reload(); ok('啟動時檢查失敗不顯示錯誤', !(await shown('無法檢查更新')) && await shown('目前版本'));
  await u.click('#machine-content [role=switch]'); await u.evaluate(() => localStorage.removeItem('test.update')); await reload();
  ok('關掉開關後啟動不檢查', await u.evaluate(() => window.checks) === undefined && !(await u.$eval('#machine-content [role=switch]', e => e.checked)) && !(await marked()));
  await u.evaluate(() => localStorage.clear()); await u.close();
}
ok('沒有錯誤 ' + errs.join('|'), !errs.length);
await b.close(); srv.close(); console.log(failed ? `${failed} 項失敗` : '全部通過'); process.exit(failed ? 1 : 0);
