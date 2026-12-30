import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { addHost, afterDialog, alertMessage, confirmRemove, dialogOpen, editHost, renameHost, watchDialogs } from './dialogs';
import { $, attempt, button, el, icon } from './dom';
import { mac, onFiles } from './drop';
import * as list from './list';
import { showMachine } from './machine';
import * as shell from './shell';
import { Tools } from './tools';
import type { Health, Host, Layout, Snapshot, Summary } from './types';

const filter = $<HTMLInputElement>('filter');
const refreshButton = $<HTMLButtonElement>('refresh');
let snap: Snapshot | null = null;
let revealNew = false;

const newHost = () => addHost((on) => (revealNew = on));

let openIds = new Set<string>();
/** `ownWindow`：指定開在分頁或獨立視窗，沒指定就照上次的方式。 */
async function open(host: Host, ownWindow?: boolean) {
  list.setOpening(host.id, true);
  const failed = await attempt(() =>
    ownWindow === undefined ? invoke('open_host', { id: host.id }) : invoke('place_host', { id: host.id, ownWindow }),
  );
  list.setOpening(host.id, false);
  if (failed) alertMessage(`無法開啟「${host.name}」`, failed);
}

let refreshing = false;
async function refresh() {
  if (refreshing) return;
  refreshing = true;
  refreshButton.classList.add('spin');
  refreshButton.setAttribute('aria-busy', 'true');
  // 太快結束會像沒按到，至少轉一下
  await Promise.all([attempt(() => invoke('refresh')), new Promise((r) => setTimeout(r, 450))]);
  refreshButton.classList.remove('spin');
  refreshButton.removeAttribute('aria-busy');
  refreshing = false;
}

/** Tailscale 有問題時的說明：[標題, 怎麼處理] */
function problem(s: Snapshot): [string, string] | null {
  switch (s.tailnet.state) {
    case 'missing':
      return ['找不到 Tailscale', '安裝 Tailscale 後重新檢查，或手動新增主機。'];
    case 'notRunning':
      return s.tailnet.detail === 'NeedsLogin'
        ? ['Tailscale 還沒登入', '登入 Tailscale 後重新檢查，或手動新增主機。']
        : ['Tailscale 沒有連線', '連上 Tailscale 後重新檢查，或手動新增主機。'];
    case 'failed':
      return ['讀不到 Tailscale 主機', s.tailnet.detail ?? ''];
    default:
      return null;
  }
}

const notice = (text: string, action: HTMLElement) =>
  el('div', { className: 'notice', attrs: { role: 'status' } }, icon('i-warn'), el('span', {}, text), action);

let shownNotices = '';
function renderNotices(s: Snapshot) {
  const trouble = s.hosts.length ? problem(s) : null;
  const key = JSON.stringify([trouble, s.captureReady]);
  if (key === shownNotices) return;
  shownNotices = key;
  $('notices').replaceChildren(
    ...(s.captureReady
      ? []
      : [notice('要把 Cmd+Tab 等快捷鍵送到遠端，請在「輔助使用」允許 TailRemote Client。', button('打開設定', () => attempt(() => invoke('open_accessibility_settings'))))]),
    ...(trouble ? [notice(`${trouble[0]}。${trouble[1]}`, button('重新檢查', refresh))] : []),
  );
}

function renderEmpty(s: Snapshot) {
  const query = filter.value.trim();
  const loading = !s.hosts.length && s.tailnet.state === 'loading';
  const none = !loading && !(s.hosts.length && list.visible().length);
  $('skeleton').hidden = !loading;
  $('list').hidden = loading || none;
  const box = $('empty');
  box.hidden = !none;
  if (!none) return box.replaceChildren();
  if (s.hosts.length) {
    box.replaceChildren(icon('i-search'), el('h3', {}, `沒有符合「${query}」的主機`), el('div', {}, button('清除搜尋', clearFilter)));
    return;
  }
  const trouble = problem(s);
  const [title, text] = trouble ?? ['還沒有主機', '在遠端電腦啟動 TailRemote 後重新檢查，或手動新增主機。'];
  box.replaceChildren(
    icon(trouble ? 'i-warn' : 'i-host'),
    el('h3', {}, title),
    el('p', {}, text),
    el('div', {}, button('重新檢查', refresh), button('新增主機…', newHost, 'main')),
  );
}

let footer = '';
function renderFooter() {
  const text = list.total() ? `${list.online()} 台在線，共 ${list.total()} 台` : '';
  if (text !== footer) $('footer').textContent = footer = text;
}

function apply(s: Snapshot) {
  snap = s;
  const added = list.setHosts(s.hosts);
  list.setOpen(openIds);
  if (revealNew && added.length) {
    revealNew = false;
    clearFilter();
    // 對話框關掉時焦點會回到原處，等它回去之後再選新主機
    afterDialog(() => list.select(added[0], true));
  }
  renderNotices(s);
  renderEmpty(s);
  renderFooter();
}

function applyFilter() {
  $('clear').hidden = !filter.value;
  list.filter(filter.value);
  if (snap) renderEmpty(snap);
}
function clearFilter() {
  if (!filter.value) return;
  filter.value = '';
  applyFilter();
}

const edit = (host: Host) => editHost(host, snap?.platform ?? '');
const hostMenu = (id: string, tab: boolean, x: number, y: number) =>
  void attempt(() => invoke('host_menu', { id, tab, x: x * devicePixelRatio, y: y * devicePixelRatio }));
Object.assign(list.actions, {
  open: (host: Host) => void open(host),
  reveal: (host: Host) => shell.select(host.id),
  edit,
  rename: renameHost,
  menu: (host: Host, x: number, y: number) => hostMenu(host.id, false, x, y),
});
// 內容區現在放什麼：遠端畫面（null）、本機頁，或某台主機的檔案、終端機
type Page = { view: 'machine' } | { view: 'files' | 'terminal'; id: string } | null;
let page: Page = null;
const tools = new Map<string, Tools>();
let dialogUp = false;
let covered = false;

/** 遠端畫面是蓋在網頁上面的另一層：要看頁面或對話框時先把它收起來。 */
function cover() {
  const on = dialogUp || page !== null;
  if (on === covered) return;
  covered = on;
  void attempt(() => invoke('cover', { on }));
}

function draw() {
  // 沒有任何遠端畫面時，就看本機頁（密碼打開就看得到）
  const view = page ?? (shell.activeId() ? null : ({ view: 'machine' } as const));
  const id = view && 'id' in view ? view.id : shell.activeId();
  const current = view?.view ?? 'screen';
  $('stage').hidden = view !== null;
  const wasHidden = $('machine-page').hidden;
  $('machine-page').hidden = current !== 'machine';
  if (current === 'machine' && wasHidden) showMachine();
  $('machine').setAttribute('aria-current', String(current === 'machine'));
  $('tools-page').hidden = current !== 'files' && current !== 'terminal';
  const views = $('views');
  views.hidden = !id || current === 'machine';
  if (id) {
    $('view-host').textContent = list.find(id)?.name ?? shell.nameOf(id) ?? '';
    for (const b of views.querySelectorAll('button')) b.setAttribute('aria-pressed', String(b.dataset.view === current));
  }
  for (const [host, t] of tools) t.root.hidden = !(view && 'id' in view && view.id === host);
  if (view && 'id' in view) {
    let t = tools.get(view.id);
    if (!t) {
      t = new Tools(view.id);
      tools.set(view.id, t);
      $('tools-page').append(t.root);
    }
    t.root.hidden = false;
    t.show(view.view);
  }
  cover();
  shell.relayout();
}

function go(next: Page) {
  page = next;
  draw();
}

Object.assign(shell.actions, {
  screen: () => go(null),
  changed: () => draw(),
  menu: (id: string, x: number, y: number) => hostMenu(id, true, x, y),
  // 列表跟著目前的分頁走
  active: (id: string) => list.select(id, false),
});

function applyLayout(layout: Layout) {
  openIds = new Set([...layout.tabs.map((t) => t.id), ...layout.windows]);
  list.setOpen(openIds);
  shell.setLayout(layout);
}

const showTransfers = (id: string | null) =>
  attempt(() => invoke('show_transfers', { id })).then((failed) => {
    if (failed) alertMessage('無法開啟傳輸檔案', failed);
  });

/** 拖到列表裡的主機上：直接送到它的下載項目，並打開傳輸視窗讓人看得到進度。 */
async function send(host: Host, paths: string[]) {
  const failed = await attempt(() => invoke('send_files', { id: host.id, to: 'downloads', paths }));
  if (failed) alertMessage(`無法傳送到「${host.name}」`, failed);
  else void showTransfers(host.id);
}

/** 右鍵選單和 macOS 選單列送來的動作 */
function menu(payload: string) {
  if (dialogOpen()) return;
  const at = payload.indexOf('|');
  const action = at < 0 ? payload : payload.slice(0, at);
  const host = at < 0 ? undefined : list.find(payload.slice(at + 1));
  if (action === 'new') newHost();
  if (action === 'find') find();
  if (action === 'refresh') void refresh();
  if (action === 'sidebar') shell.showSidebar();
  if (action === 'machine') go({ view: 'machine' });
  if (!host) return;
  if (action === 'tab') void open(host, false);
  if (action === 'window') void open(host, true);
  if (action === 'send') void showTransfers(host.id);
  if (action === 'tools') go({ view: 'files', id: host.id });
  if (action === 'close') void shell.close(host.id);
  if (action === 'others') void shell.closeOthers(host.id);
  if (action === 'edit') edit(host);
  if (action === 'rename') renameHost(host);
  if (action === 'remove') confirmRemove(host);
}

function find() {
  shell.showSidebar(true);
  filter.select();
}

filter.oninput = applyFilter;
filter.onkeydown = (e) => {
  if (e.isComposing) return;
  const first = list.visible()[0];
  if (e.key === 'Escape') clearFilter();
  if (e.key === 'ArrowDown' && first) {
    e.preventDefault();
    list.select(first.dataset.id!, true);
  }
  if (e.key === 'Enter' && filter.value && list.visible().length === 1) {
    e.preventDefault();
    void open(list.find(first.dataset.id!)!);
  }
};
$('clear').onclick = () => {
  clearFilter();
  filter.focus();
};
refreshButton.onclick = () => void refresh();
$('add').onclick = newHost;
$('machine').onclick = () => go({ view: 'machine' });
$('views').onclick = (e) => {
  const view = (e.target as HTMLElement).closest('button')?.dataset.view;
  const id = page && 'id' in page ? page.id : shell.activeId();
  if (!view || !id) return;
  if (view === 'files' || view === 'terminal') return go({ view, id });
  const host = list.find(id);
  if (shell.nameOf(id)) shell.select(id);
  else if (host) void open(host);
};
$('transfers').onclick = () => void showTransfers(shell.activeId() ?? null);
watchDialogs((on) => {
  dialogUp = on;
  cover();
});

window.addEventListener('keydown', (e) => {
  // 終端機裡的按鍵（Ctrl+W、Ctrl+R…）是給遠端的
  if ((e.target as HTMLElement).closest('.screen')) return;
  if (e.key === 'F5') {
    e.preventDefault();
    void refresh();
  }
  if (e.key === 'Tab' && e.ctrlKey && !e.altKey) {
    e.preventDefault();
    if (!dialogOpen()) shell.step(!e.shiftKey);
    return;
  }
  if (!(mac ? e.metaKey : e.ctrlKey) || e.altKey) return;
  if (e.shiftKey) {
    const run = { b: () => shell.showSidebar(), t: () => void showTransfers(shell.activeId() ?? null) }[e.key.toLowerCase()];
    if (!run || mac) return; // macOS 由選單列處理
    e.preventDefault();
    if (!dialogOpen()) run();
    return;
  }
  const shortcut: Record<string, () => void> = {
    f: find,
    w: () => {
      const id = shell.activeId();
      if (id) void shell.close(id);
    },
    n: newHost,
    r: () => void refresh(),
    i: () => {
      const host = list.current();
      if (host) edit(host);
    },
    // WebView 自己的列印、搜尋下一個、下載清單在這裡沒有用處
    p: () => {},
    g: () => {},
    j: () => {},
  };
  const run = shortcut[e.key.toLowerCase()];
  if (!run) return;
  e.preventDefault();
  if (!dialogOpen()) run();
});
window.addEventListener('contextmenu', (e) => {
  if (!(e.target instanceof HTMLInputElement)) e.preventDefault();
});
window.addEventListener('blur', () => document.body.classList.add('inactive'));
window.addEventListener('focus', async () => {
  document.body.classList.remove('inactive');
  if (mac) void attempt(() => invoke('shell_focus'));
  // 從系統設定切回來時，權限提示要跟著更新
  if (snap?.platform === 'macos') apply(await invoke<Snapshot>('snapshot'));
});

void Promise.all([
  listen<Snapshot>('state', (e) => apply(e.payload)),
  listen<[string, Health][]>('health', (e) => {
    list.setHealth(e.payload);
    renderFooter();
  }),
  listen<string>('menu', (e) => menu(e.payload)),
  listen<{ id: string; name: string; done: number; total: number }>('copy', ({ payload: p }) => tools.get(p.id)?.copied(p.name, p.done, p.total)),
  listen<Layout>('tabs', (e) => applyLayout(e.payload)),
  listen<Summary>('summary', (e) => shell.setSummary(e.payload)),
  onFiles(
    'hub',
    (at) => list.setDropTarget(dialogOpen() ? null : at),
    (at, paths) => {
      const id = at?.closest<HTMLElement>('.row')?.dataset.id;
      const host = id && !dialogOpen() ? list.find(id) : undefined;
      if (host) void send(host, paths);
    },
  ),
])
  .then(() => invoke<Snapshot>('snapshot'))
  .then(apply)
  .then(async () => {
    applyLayout(await invoke<Layout>('tabs'));
    shell.setSummary(await invoke<Summary>('transfer_summary'));
    draw();
  });
