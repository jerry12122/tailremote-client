// 主機清單。每台主機的列只建立一次，之後只改有變的文字和狀態，不重畫整份清單。
import { $ } from './dom';
import type { Health, Host } from './types';

const HEALTH: Record<Health, { text: string; rank: number }> = {
  online: { text: '在線', rank: 0 },
  badCert: { text: '憑證無法驗證', rank: 1 },
  checking: { text: '檢查中', rank: 2 },
  offline: { text: '離線', rank: 3 },
};

interface Row {
  host: Host;
  node: HTMLElement;
  glyph: Element;
  name: HTMLElement;
  sub: HTMLElement;
  info: HTMLButtonElement;
  search: string;
  rank: number;
  opening: boolean;
  open: boolean;
}

const list = $('list');
const groups = { manual: $('manual'), tailnet: $('tailnet') };
const template = $<HTMLTemplateElement>('row').content.firstElementChild as HTMLElement;
const collator = new Intl.Collator('zh-Hant', { numeric: true });
const rows = new Map<string, Row>();
let query = '';
let selected: string | null = null;
let sortTimer: number | undefined;

export const actions = { open: (_: Host) => {}, reveal: (_: Host) => {}, edit: (_: Host) => {}, rename: (_: Host) => {}, menu: (_: Host, _x: number, _y: number) => {} };

function create(host: Host): Row {
  const node = template.cloneNode(true) as HTMLElement;
  node.dataset.id = host.id;
  const row: Row = {
    host,
    node,
    glyph: node.querySelector('use')!,
    name: node.querySelector('.name')!,
    sub: node.querySelector('.sub')!,
    info: node.querySelector('button')!,
    search: '',
    rank: 0,
    opening: false,
    open: false,
  };
  return row;
}

function paint(row: Row) {
  const { host, node } = row;
  const health = HEALTH[host.health];
  const state = row.opening ? '開啟中' : row.open ? '已開啟' : health.text;
  node.dataset.health = host.health;
  node.classList.toggle('opening', row.opening);
  node.classList.toggle('open', row.open);
  row.glyph.setAttribute('href', `#s-${row.opening ? 'checking' : host.health}`);
  row.name.textContent = host.name;
  row.sub.textContent = `${state} · ${host.detail}`;
}

function describe(row: Row) {
  const { host, node, info } = row;
  row.search = `${host.name} ${host.originalName} ${host.detail}`.toLowerCase();
  node.title = row.open ? `切換到 ${host.name}` : `連按兩下開啟 ${host.url}`;
  info.title = '設定這台主機';
  info.setAttribute('aria-label', `${host.name} 的設定`);
}

/** 換上新的主機資料。回傳這次新出現的主機。 */
export function setHosts(hosts: Host[]): string[] {
  const added: string[] = [];
  const seen = new Set<string>();
  for (const host of hosts) {
    seen.add(host.id);
    let row = rows.get(host.id);
    const old = row?.host;
    if (!row) {
      row = create(host);
      row.rank = HEALTH[host.health].rank;
      rows.set(host.id, row);
      added.push(host.id);
    }
    row.host = host;
    if (!old || old.name !== host.name || old.originalName !== host.originalName || old.detail !== host.detail || old.url !== host.url) describe(row);
    if (!old || old.name !== host.name || old.detail !== host.detail || old.health !== host.health) paint(row);
  }
  for (const [id, row] of rows) {
    if (seen.has(id)) continue;
    const hadFocus = row.node.contains(document.activeElement);
    const near = hadFocus ? neighbour(row.node, 1) ?? neighbour(row.node, -1) : null;
    row.node.remove();
    rows.delete(id);
    if (selected === id) selected = null;
    if (near) select(near.dataset.id!, true);
  }
  layout();
  return added;
}

export function setHealth(changes: [string, Health][]) {
  for (const [id, health] of changes) {
    const row = rows.get(id);
    if (!row || row.host.health === health) continue;
    row.host.health = health;
    paint(row);
  }
  // 等這一輪結果到齊再排一次，清單才不會一直跳
  clearTimeout(sortTimer);
  sortTimer = window.setTimeout(layout, 300);
}

/** 滑鼠或鍵盤正在清單上時不換順序，免得點到別台。 */
const busy = () => list.matches(':hover') || list.contains(document.activeElement);

function layout() {
  const frozen = busy();
  const sorted = [...rows.values()];
  if (!frozen) for (const row of sorted) row.rank = HEALTH[row.host.health].rank;
  sorted.sort((a, b) => a.rank - b.rank || collator.compare(a.host.name, b.host.name));
  const next = { manual: groups.manual.firstElementChild, tailnet: groups.tailnet.firstElementChild };
  for (const { host, node } of sorted) {
    const key = host.manual ? 'manual' : 'tailnet';
    if (next[key] === node) next[key] = node.nextElementSibling;
    else groups[key].insertBefore(node, next[key]);
  }
  applyFilter();
}

function applyFilter() {
  const count = { manual: 0, tailnet: 0 };
  for (const row of rows.values()) {
    const show = !query || row.search.includes(query);
    if (row.node.hidden === show) row.node.hidden = !show;
    if (show) count[row.host.manual ? 'manual' : 'tailnet']++;
  }
  $('h-manual').hidden = !count.manual;
  $('h-tailnet').hidden = !count.tailnet;
  tabStop();
}

export function filter(text: string) {
  query = text.trim().toLowerCase();
  applyFilter();
}

export const total = () => rows.size;
export const online = () => [...rows.values()].filter((r) => r.host.health === 'online').length;
export const visible = () => [...list.querySelectorAll<HTMLElement>('.row:not([hidden])')];
export const find = (id: string) => rows.get(id)?.host;
export const current = () => (selected ? find(selected) : undefined);

/** Tab 只停在清單一次：有選取就停在那一列，否則停在第一列。 */
function tabStop() {
  const target = (selected && rows.get(selected)?.node.hidden === false && rows.get(selected)!.node) || list.querySelector('.row:not([hidden])');
  for (const row of rows.values()) {
    const on = row.node === target;
    row.node.tabIndex = on ? 0 : -1;
    row.info.tabIndex = on ? 0 : -1;
  }
}

export function select(id: string, focus: boolean) {
  const row = rows.get(id);
  if (!row) return;
  if (selected !== id) {
    if (selected) rows.get(selected)?.node.setAttribute('aria-selected', 'false');
    row.node.setAttribute('aria-selected', 'true');
    selected = id;
    tabStop();
  }
  row.node.scrollIntoView({ block: 'nearest' });
  if (focus) row.node.focus({ preventScroll: true });
}

export function setOpening(id: string, opening: boolean) {
  const row = rows.get(id);
  if (!row) return;
  row.opening = opening;
  paint(row);
}

/** 標出已經開著的主機；點一下就切過去。 */
export function setOpen(ids: Set<string>) {
  for (const row of rows.values()) {
    const open = ids.has(row.host.id);
    if (row.open === open) continue;
    row.open = open;
    describe(row);
    paint(row);
  }
}

/** 檔案拖到這一台上面 */
export function setDropTarget(node: Element | null) {
  const next = node?.closest<HTMLElement>('.row') ?? null;
  const old = list.querySelector('.drop');
  if (old === next) return;
  old?.classList.remove('drop');
  next?.classList.add('drop');
}

function neighbour(node: HTMLElement, step: 1 | -1): HTMLElement | null {
  const all = visible();
  return all[all.indexOf(node) + step] ?? null;
}

const rowOf = (e: Event) => {
  const node = (e.target as HTMLElement).closest<HTMLElement>('.row');
  return node ? rows.get(node.dataset.id!) : undefined;
};
const onInfo = (e: Event) => !!(e.target as HTMLElement).closest('.info');

list.addEventListener('mousedown', (e) => {
  const row = rowOf(e);
  if (row && !onInfo(e)) {
    e.preventDefault(); // 焦點由 select 決定，避免先閃一次外框
    select(row.host.id, true);
  }
});
list.addEventListener('click', (e) => {
  const row = rowOf(e);
  if (row && onInfo(e)) {
    select(row.host.id, false);
    actions.edit(row.host);
  } else if (row?.open && e.detail === 1) actions.reveal(row.host);
});
list.addEventListener('dblclick', (e) => {
  const row = rowOf(e);
  if (row && !onInfo(e)) actions.open(row.host);
});
list.addEventListener('contextmenu', (e) => {
  const row = rowOf(e);
  if (!row) return;
  e.preventDefault();
  select(row.host.id, true);
  // 用鍵盤的選單鍵叫出來時沒有滑鼠位置，改放在這一列下面
  const box = row.node.getBoundingClientRect();
  const byMouse = e.button === 2;
  actions.menu(row.host, byMouse ? e.clientX : box.left + 24, byMouse ? e.clientY : box.bottom);
});
list.addEventListener('focusin', (e) => {
  const row = rowOf(e);
  if (row) select(row.host.id, false);
});
list.addEventListener('keydown', (e) => {
  const row = rowOf(e);
  if (!row || e.ctrlKey || e.metaKey || e.altKey) return;
  const all = visible();
  const at = all.indexOf(row.node);
  const page = Math.max(1, Math.floor(list.parentElement!.clientHeight / 44) - 1);
  const target: Record<string, HTMLElement | undefined> = {
    ArrowDown: all[at + 1],
    ArrowUp: all[at - 1],
    Home: all[0],
    End: all.at(-1),
    PageDown: all[Math.min(all.length - 1, at + page)],
    PageUp: all[Math.max(0, at - page)],
  };
  if (e.key in target) {
    e.preventDefault();
    const to = target[e.key];
    if (to) select(to.dataset.id!, true);
  } else if (e.key === 'ArrowRight') row.info.focus();
  else if (e.key === 'F2') actions.rename(row.host);
  else if (e.key === 'ArrowLeft') row.node.focus();
  else if (e.key === 'Enter' && !onInfo(e)) {
    e.preventDefault(); // 不然這次按鍵會接著按到剛跳出來的提示
    actions.open(row.host);
  }
});
list.addEventListener('mouseleave', () => {
  clearTimeout(sortTimer);
  sortTimer = window.setTimeout(layout, 300);
});
