// 傳輸視窗：選主機和位置，加入檔案，看進度。
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { $, attempt, el, icon } from './dom';
import { mac, onFiles } from './drop';
import type { Health, Host, Job, Snapshot } from './types';

const hostPicker = $<HTMLSelectElement>('host');
const toPicker = $<HTMLSelectElement>('to');
const PLACE: Record<string, string> = { home: '家目錄', downloads: '下載項目', desktop: '桌面', clipboard: '剪貼簿' };
const collator = new Intl.Collator('zh-Hant', { numeric: true });

let hosts: Host[] = [];
let wanted = decodeURIComponent(location.hash.slice(1)) || localStorage.getItem('sendTo') || '';
toPicker.value = localStorage.getItem('sendPlace') || 'home';
if (!toPicker.value) toPicker.value = 'home';

function fail(text: string | null) {
  $('error').hidden = !text;
  $('error').replaceChildren(...(text ? [icon('i-warn'), el('span', {}, text)] : []));
}

let listed = '';
function drawHosts() {
  const reachable = (h: Host) => h.health !== 'offline';
  const sorted = [...hosts].sort((a, b) => Number(reachable(b)) - Number(reachable(a)) || collator.compare(a.name, b.name));
  const key = JSON.stringify(sorted.map((h) => [h.id, h.name, reachable(h)]));
  if (key !== listed) {
    listed = key;
    hostPicker.replaceChildren(...sorted.map((h) => el('option', { value: h.id }, reachable(h) ? h.name : `${h.name}（離線）`)));
  }
  const pick = sorted.find((h) => h.id === wanted) ?? sorted[0];
  hostPicker.value = pick?.id ?? '';
  for (const node of [hostPicker, toPicker, $<HTMLButtonElement>('files'), $<HTMLButtonElement>('folder')]) node.disabled = !pick;
  drawEmpty();
}

let emptied = '';
function drawEmpty() {
  const key = hosts.length ? '放檔案' : '沒主機';
  if (key === emptied) return;
  emptied = key;
  $('empty').replaceChildren(
    ...(hosts.length
      ? [icon('i-up'), el('h3', {}, '把檔案或資料夾拖到這裡'), el('p', {}, '在遠端畫面複製檔案再下載時，也會列在這裡。')]
      : [icon('i-warn'), el('h3', {}, '還沒有主機'), el('p', {}, '先在主視窗的列表新增主機。')]),
  );
}

function size(bytes: number): string {
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let at = 0;
  // 999.95 以上四捨五入會變成 1000.0，直接換下一個單位
  while (bytes >= 999.95 && at < units.length - 1) {
    bytes /= 1000;
    at++;
  }
  return `${at ? bytes.toFixed(1) : bytes} ${units[at]}`;
}

function remaining(seconds: number): string {
  if (seconds < 60) return `剩 ${Math.max(1, Math.ceil(seconds / 5) * 5)} 秒`;
  if (seconds < 3600) return `剩 ${Math.ceil(seconds / 60)} 分鐘`;
  return `剩 ${Math.floor(seconds / 3600)} 小時 ${Math.ceil((seconds % 3600) / 60)} 分鐘`;
}

function describe(job: Job): string {
  const [done, all] = job.files;
  // 要送家目錄時，主機回話前不知道它認不認得，位置先不寫
  const place = PLACE[job.to];
  const parts = [job.receive ? `來自 ${job.host}` : place ? `到 ${job.host} 的${place}` : `到 ${job.host}`];
  const live = job.state === 'active';
  if (job.state === 'waiting') parts.push('等待中');
  if (job.state === 'preparing') parts.push('正在整理檔案');
  if (job.state === 'canceled') parts.push('已取消');
  if (live) parts.push(job.total ? `${size(job.sent)}，共 ${size(job.total)}` : size(job.sent));
  if (job.state === 'done' && job.total) parts.push(size(job.total));
  if (all > 1) parts.push(job.state === 'done' ? `${all} 個檔案` : `${done}／${all} 個檔案`);
  if (live && job.left !== null) parts.push(remaining(job.left));
  return parts.join(' · ');
}

interface Row {
  node: HTMLElement;
  glyph: SVGSVGElement;
  name: HTMLElement;
  sub: HTMLElement;
  error: HTMLElement;
  bar: HTMLProgressElement;
  buttons: HTMLElement;
  state: string;
}
const rows = new Map<number, Row>();

function tool(name: string, label: string, title: string, run: () => Promise<unknown>) {
  const b = el('button', { type: 'button', className: 'tool', title, onclick: async () => fail(await attempt(run)) }, icon(name));
  b.setAttribute('aria-label', label);
  return b;
}

function create(job: Job): Row {
  const row: Row = {
    glyph: icon('i-up'),
    name: el('div', { className: 'name', title: job.title }, job.title),
    sub: el('div', { className: 'sub' }),
    error: el('div', { className: 'sub', hidden: true }),
    bar: el('progress', { max: 1, attrs: { 'aria-label': job.title } }),
    buttons: el('div'),
    node: el('div', { className: 'job', attrs: { role: 'listitem' } }),
    state: '',
  };
  row.node.append(row.glyph, el('div', { className: 'min-w-0' }, row.name, row.bar, row.sub, row.error), row.buttons);
  return row;
}

function paint(row: Row, job: Job) {
  if (row.state !== job.state) {
    const hadFocus = row.buttons.contains(document.activeElement);
    row.state = row.node.dataset.state = job.state;
    const glyph = { done: 'i-done', failed: 'i-warn', canceled: 'i-stop' }[job.state as string] ?? (job.receive ? 'i-down' : 'i-up');
    row.glyph.firstElementChild!.setAttribute('href', `#${glyph}`);
    const { id, title } = job;
    const live = ['waiting', 'preparing', 'active'].includes(job.state);
    row.buttons.replaceChildren(
      // 收檔案由遠端畫面自己下載，在它右上角的下載清單取消
      ...(live && !job.receive ? [tool('i-close', `取消 ${title}`, '取消', () => invoke('cancel_transfer', { id }))] : []),
      ...(['failed', 'canceled'].includes(job.state) && !job.receive ? [tool('i-retry', `重試 ${title}`, '重試', () => invoke('retry_transfer', { id }))] : []),
      ...(job.state === 'done' && job.receive
        ? [tool('i-folder', `顯示 ${title}`, mac ? '在 Finder 中顯示' : '在檔案總管中顯示', () => invoke('reveal_transfer', { id }))]
        : []),
    );
    if (hadFocus) row.buttons.querySelector('button')?.focus();
    row.bar.hidden = !live;
  }
  if (!row.bar.hidden) {
    if (job.total) row.bar.value = job.sent / job.total;
    else row.bar.removeAttribute('value');
  }
  const text = describe(job);
  if (row.sub.textContent !== text) row.sub.textContent = text;
  if (row.error.textContent !== job.message) row.error.textContent = job.message;
  row.error.hidden = !job.message;
}

function drawJobs(jobs: Job[]) {
  const box = $('jobs');
  const ids = new Set(jobs.map((j) => j.id));
  for (const [id, row] of rows) {
    if (ids.has(id)) continue;
    row.node.remove();
    rows.delete(id);
  }
  // 新的放最上面
  for (const job of jobs) {
    let row = rows.get(job.id);
    if (!row) {
      row = create(job);
      rows.set(job.id, row);
      box.prepend(row.node);
    }
    paint(row, job);
  }
  box.hidden = !jobs.length;
  $('empty').hidden = !!jobs.length;
  const live = jobs.filter((j) => ['waiting', 'preparing', 'active'].includes(j.state)).length;
  const bad = jobs.filter((j) => j.state === 'failed').length;
  const text = [live && `${live} 個進行中`, bad && `${bad} 個沒有傳完`].filter(Boolean).join('，') || (jobs.some((j) => j.state === 'done') ? '都傳完了' : '');
  if ($('footer').textContent !== text) $('footer').textContent = text;
  $('clear').hidden = live === jobs.length;
}

const goal = () => ({ id: hostPicker.value, to: toPicker.value });
const add = (run: () => Promise<unknown>) => attempt(run).then(fail);
$('files').onclick = () => void add(() => invoke('pick_files', { ...goal(), folder: false }));
$('folder').onclick = () => void add(() => invoke('pick_files', { ...goal(), folder: true }));
$('clear').onclick = () => void add(() => invoke('clear_transfers'));
hostPicker.onchange = () => {
  wanted = hostPicker.value;
  localStorage.setItem('sendTo', wanted);
  fail(null);
};
toPicker.onchange = () => localStorage.setItem('sendPlace', toPicker.value);
$('form').onsubmit = (e) => e.preventDefault();

window.addEventListener('contextmenu', (e) => e.preventDefault());
window.addEventListener('keydown', (e) => {
  if (!(mac ? e.metaKey : e.ctrlKey) || e.altKey || e.shiftKey) return;
  const key = e.key.toLowerCase();
  if (key === 'o') $('files').click();
  if (key === 'w' && !mac) void attempt(() => invoke('plugin:window|close', { label: 'transfers' }));
  // WebView 自己的重新整理、列印、下載清單在這裡沒有用處
  if ('orpjfg'.includes(key)) e.preventDefault();
});
window.addEventListener('blur', () => document.body.classList.add('inactive'));
window.addEventListener('focus', () => document.body.classList.remove('inactive'));

const setHosts = (next: Host[]) => {
  hosts = next;
  drawHosts();
};
void Promise.all([
  listen<Job[]>('transfers', (e) => drawJobs(e.payload)),
  listen<Snapshot>('state', (e) => setHosts(e.payload.hosts)),
  listen<[string, Health][]>('health', (e) => {
    const next = new Map(e.payload);
    setHosts(hosts.map((h) => ({ ...h, health: next.get(h.id) ?? h.health })));
  }),
  listen<string>('target', (e) => {
    wanted = e.payload;
    drawHosts();
  }),
  onFiles(
    'transfers',
    (at) => document.body.classList.toggle('dropping', !!at && hosts.length > 0),
    (_, paths) => {
      if (hosts.length) void add(() => invoke('send_files', { ...goal(), paths }));
    },
  ),
]).then(async () => {
  setHosts((await invoke<Snapshot>('snapshot')).hosts);
  drawJobs(await invoke<Job[]>('transfers'));
});
