// 用真的 TailRemote 網頁和真的 WebRTC 連線，檢查同時開好幾個遠端畫面會不會互相擠掉。
// 主機是仿的：只照 TailRemote v2.5.1 HostSessionRoutes.cpp 的規則決定誰留下，畫面由另一個分頁送。
// 用法：node coexist.mjs <TailRemote 的 web 資料夾> ../src-tauri/src/bridge.js
import puppeteer from 'puppeteer-core';
import http from 'node:http'; import fs from 'node:fs'; import path from 'node:path'; import crypto from 'node:crypto';
const [web, bridge] = process.argv.slice(2);
const types = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.svg': 'image/svg+xml', '.json': 'application/json' };
const b = await puppeteer.launch({ executablePath: process.env.CHROME, headless: 'shell', args: ['--no-sandbox', '--no-proxy-server', '--disable-features=WebRtcHideLocalIpsWithMdns', '--allow-loopback-in-peer-connection', '--autoplay-policy=no-user-gesture-required'] });
let failed = 0;
const ok = (name, cond, extra = '') => { console.log(cond ? 'PASS' : 'FAIL', name, cond ? '' : extra); if (!cond) failed++; };
const sleep = (ms) => new Promise(r => setTimeout(r, ms));

// 送畫面的那一端
const peer = await b.newPage();
await peer.goto('about:blank');
await peer.evaluate(() => {
  const c = document.createElement('canvas'); c.width = 640; c.height = 360; const g = c.getContext('2d'); let n = 0;
  setInterval(() => { g.fillStyle = `hsl(${n++ % 360} 80% 50%)`; g.fillRect(0, 0, 640, 360); }, 33);
  window.pcs = {};
  window.answer = async (key, sdp) => {
    const pc = new RTCPeerConnection(); const chans = []; pcs[key] = { pc, chans };
    pc.ondatachannel = (e) => chans.push(e.channel);
    await pc.setRemoteDescription({ type: 'offer', sdp });
    pc.addTrack(c.captureStream(30).getVideoTracks()[0]);
    await pc.setLocalDescription(await pc.createAnswer());
    for (let i = 0; i < 40 && !pc.localDescription.sdp.includes('a=candidate'); i++) await new Promise(r => setTimeout(r, 25));
    return pc.localDescription.sdp;
  };
  window.replace = (key) => { const s = pcs[key]; s.chans.find(c => c.label === 'input')?.send('session-replaced'); setTimeout(() => s.pc.close(), 100); };
});

function host(name, displays) {
  const sessions = new Map();
  const status = () => ({ name, platform: 'windows', version: '2.5.1', codecs: ['H264'], screenRecording: true, virtualDisplays: false, displays: displays.map((id, i) => ({ id, name: id, primary: !i, width: 1280, height: 720, pixelWidth: 1280, pixelHeight: 720, isVirtual: false })) });
  const handler = async (q, r) => {
    const u = new URL(q.url, 'http://x'); const json = (o, s = 200) => { r.statusCode = s; r.setHeader('content-type', 'application/json'); r.end(JSON.stringify(o)); };
    if (u.pathname === '/api/status') return json(status());
    if (u.pathname === '/api/offer') {
      let body = ''; for await (const d of q) body += d; const o = JSON.parse(body); const key = crypto.randomUUID();
      const sdp = await peer.evaluate((k, s) => answer(k, s), key, o.sdp);
      // HostSessionRoutes.cpp：clientId 不同的舊連線一律切掉
      if (o.clientId) for (const [k, s] of sessions) if (s.clientId !== o.clientId) { sessions.delete(k); await peer.evaluate((k) => replace(k), k); }
      sessions.set(key, { clientId: o.clientId, display: o.displayID });
      return json({ sessionID: key, sdp });
    }
    if (q.method === 'DELETE') { sessions.delete(u.pathname.split('/')[3]); r.statusCode = 204; return r.end(); }
    if (u.pathname.startsWith('/api/')) return json({});
    const f = path.join(web, path.normalize(u.pathname));
    if (path.extname(f) && fs.existsSync(f)) { r.setHeader('content-type', types[path.extname(f)] || 'application/octet-stream'); return r.end(fs.readFileSync(f)); }
    r.setHeader('content-type', 'text/html'); r.end(fs.readFileSync(path.join(web, 'index.html')));
  };
  return { sessions, listen: (port) => new Promise(r => { const s = http.createServer((q, w) => handler(q, w).catch(e => { w.statusCode = 500; w.end(String(e)); })).listen(port, () => r(s)); }) };
}
const A = host('A', ['d1', 'd2']), B = host('B', ['d1']);
const servers = [await A.listen(4811), await B.listen(4812), await A.listen(4813)];

const init = fs.readFileSync(bridge, 'utf8').replaceAll('__DEVICE_ID__', 'test-device-0001');
const open = async (url, { ctx = b, ours = true } = {}) => {
  const p = await ctx.newPage(); if (ours) await p.evaluateOnNewDocument(init);
  p.on('pageerror', e => console.log('  頁面錯誤', e.message)); await p.goto(url); return p;
};
const state = (p) => p.evaluate(() => { const v = document.querySelector('video'), c = document.querySelector('#connection'); return { live: !!v?.srcObject && v.videoWidth > 0 && c.hidden, text: c.hidden ? '' : c.innerText.replace(/\s+/g, ' ').slice(0, 80) }; });
const live = async (p) => { for (let i = 0; i < 40; i++) { const s = await state(p); if (s.live) return s; await sleep(150); } return state(p); };
const show = (p, on) => p.evaluate((on) => { Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => on ? 'visible' : 'hidden' }); Object.defineProperty(document, 'hidden', { configurable: true, get: () => !on }); document.dispatchEvent(new Event('visibilitychange')); }, on);
const fresh = async (...pages) => { for (const p of pages) await p.close(); A.sessions.clear(); B.sessions.clear(); };

// 1. 兩台不同的主機
let p1 = await open('http://127.0.0.1:4811/'), s1 = await live(p1); await show(p1, false);
let p2 = await open('http://127.0.0.1:4812/'), s2 = await live(p2); await sleep(1500);
ok('兩台不同的主機可以同時連著', s1.live && s2.live && (await state(p1)).live, JSON.stringify([s1, s2, await state(p1)]));
const ids = [...A.sessions.keys(), ...B.sessions.keys()].join();
await sleep(4000); await show(p2, false); await show(p1, true); await sleep(2500);
ok('藏起來再切回來，用的還是原本的連線', (await state(p1)).live && ids === [...A.sessions.keys(), ...B.sessions.keys()].join(), JSON.stringify(await state(p1)));
await fresh(p1, p2);
// 2. 同一台，兩個不同的位址（例如 Tailscale 名稱和區網 IP）
p1 = await open('http://127.0.0.1:4811/display/d1'); s1 = await live(p1); p2 = await open('http://localhost:4813/display/d1'); s2 = await live(p2); await sleep(1500);
ok('同一台用兩個位址連，不會互相擠掉', s1.live && s2.live && (await state(p1)).live, JSON.stringify([s1, s2, await state(p1)]));
await fresh(p1, p2);
// 3. 同一台、同一個位址、同一個螢幕開兩次
p1 = await open('http://127.0.0.1:4811/display/d1'); s1 = await live(p1); p2 = await open('http://127.0.0.1:4811/display/d1'); s2 = await live(p2); await sleep(1000);
console.log('INFO 同一個螢幕開兩次，第一個變成：', JSON.stringify(await state(p1)));
await fresh(p1, p2);
// 4. 同一台的兩個螢幕
p1 = await open('http://127.0.0.1:4811/display/d1'); s1 = await live(p1); p2 = await open('http://127.0.0.1:4811/display/d2'); s2 = await live(p2); await sleep(1000);
ok('同一台的兩個螢幕可以同時看', s1.live && s2.live && (await state(p1)).live, JSON.stringify([s1, s2, await state(p1)]));
await fresh(p1, p2);
// 5. 換一台裝置連進來（主機的規則）
p1 = await open('http://127.0.0.1:4811/display/d1'); s1 = await live(p1); const other = await b.createBrowserContext();
p2 = await open('http://127.0.0.1:4811/display/d1', { ctx: other, ours: false }); s2 = await live(p2); await sleep(1500);
console.log('INFO 從別的裝置連同一台，第一個變成：', JSON.stringify(await state(p1)));
await b.close(); servers.forEach(s => s.close()); console.log(failed ? `${failed} 項失敗` : '全部通過'); process.exit(failed ? 1 : 0);
