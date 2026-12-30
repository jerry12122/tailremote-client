// 主視窗的骨架：側邊欄、分頁列，還有告訴程式遠端畫面該放在哪裡。
import { invoke } from '@tauri-apps/api/core';
import { $, attempt, button, el, icon } from './dom';
import { cssPixel, mac } from './drop';
import type { Layout, Summary, Tab } from './types';

const MIN = 200;
const MAX = 400;
/** 視窗比這個窄時，有分頁就收起側邊欄，把位置留給遠端畫面 */
const NARROW = 620;

const sidebar = $('sidebar');
const divider = $('divider');
const strip = $('tabs');
const stage = $('stage');
/** 遠端畫面要對齊的區域；本機、檔案、終端機頁面也放在這裡 */
const content = $('content');
const template = $<HTMLTemplateElement>('tab').content.firstElementChild as HTMLElement;

export const actions = {
  menu: (_id: string, _x: number, _y: number) => {},
  active: (_id: string) => {},
  /** 使用者要看遠端畫面 */
  screen: () => {},
  changed: () => {},
};

let width = Math.min(MAX, Math.max(MIN, Number(localStorage.getItem('sidebar')) || 240));
let narrow = innerWidth < NARROW;
let shown = true;
let layout: Layout = { tabs: [], active: null, windows: [] };

export const activeId = () => layout.tabs.find((t) => t.label === layout.active)?.id;

let reported = '';
let reporting = 0;
/** 一個畫格最多回報一次，拖分隔線時才不會塞車。 */
function report() {
  reporting ||= requestAnimationFrame(() => {
    reporting = 0;
    const k = cssPixel();
    const box = content.getBoundingClientRect();
    const inset = { left: box.left * k, top: box.top * k };
    const key = `${inset.left}|${inset.top}`;
    if (key === reported) return;
    reported = key;
    void attempt(() => invoke('set_inset', inset));
  });
}

export const relayout = report;
export const nameOf = (id: string) => layout.tabs.find((t) => t.id === id)?.name;

function draw() {
  sidebar.hidden = divider.hidden = !shown;
  // 再窄也要留得下工具列的第一個按鈕
  sidebar.style.width = `min(${width}px, calc(100vw - 44px))`;
  divider.setAttribute('aria-valuemin', String(MIN));
  divider.setAttribute('aria-valuemax', String(MAX));
  divider.setAttribute('aria-valuenow', String(width));
  const toggle = $('toggle');
  const text = shown ? '隱藏側邊欄' : '顯示側邊欄';
  toggle.title = `${text}（${mac ? 'Ctrl+Cmd+S' : 'Ctrl+Shift+B'}）`;
  toggle.setAttribute('aria-label', text);
  toggle.setAttribute('aria-expanded', String(shown));
  drawStage();
  report();
}

export function showSidebar(on = !shown) {
  if (on === shown) return;
  const hadFocus = sidebar.contains(document.activeElement);
  shown = on;
  draw();
  if (hadFocus) $('toggle').focus();
}

function resize(to: number) {
  width = Math.round(Math.min(MAX, Math.max(MIN, to)));
  localStorage.setItem('sidebar', String(width));
  draw();
}

$('toggle').onclick = () => showSidebar();
divider.onpointerdown = (e) => {
  if (e.button) return;
  e.preventDefault();
  divider.setPointerCapture(e.pointerId);
  const from = e.clientX - width;
  divider.onpointermove = (e) => resize(e.clientX - from);
};
divider.onlostpointercapture = () => (divider.onpointermove = null);
divider.ondblclick = () => resize(240);
divider.onkeydown = (e) => {
  const step: Record<string, number> = { ArrowLeft: width - 10, ArrowRight: width + 10, Home: MIN, End: MAX };
  if (!(e.key in step)) return;
  e.preventDefault();
  resize(step[e.key]);
};
window.addEventListener('resize', () => {
  if (narrow !== innerWidth < NARROW) {
    narrow = !narrow;
    showSidebar(!narrow || !layout.tabs.length);
  }
  report();
});

const ICON = { connecting: 'i-refresh', ready: 'i-host', failed: 'i-warn' } as const;
const NOTE = { connecting: '，連線中', ready: '', failed: '，連不上' } as const;
const nodes = new Map<string, HTMLElement>();

function paint(node: HTMLElement, tab: Tab) {
  const on = tab.label === layout.active;
  const selected = String(on);
  if (node.getAttribute('aria-selected') !== selected) node.setAttribute('aria-selected', selected);
  node.tabIndex = on ? 0 : -1;
  if (node.dataset.shown === `${tab.name}|${tab.status}`) return;
  node.dataset.shown = `${tab.name}|${tab.status}`;
  node.dataset.status = tab.status;
  node.title = tab.name;
  node.setAttribute('aria-label', tab.name + NOTE[tab.status]);
  node.querySelector('use')!.setAttribute('href', `#${ICON[tab.status]}`);
  node.querySelector('.label')!.textContent = tab.name;
  node.querySelector('button')!.setAttribute('aria-label', `關閉 ${tab.name}`);
}

export function setLayout(next: Layout) {
  const before = layout.active;
  const had = layout.tabs.length > 0;
  layout = next;
  if (narrow && had !== next.tabs.length > 0) showSidebar(had);
  const keep = new Set(next.tabs.map((t) => t.label));
  for (const [label, node] of nodes) {
    if (keep.has(label)) continue;
    node.remove();
    nodes.delete(label);
  }
  next.tabs.forEach((tab, i) => {
    let node = nodes.get(tab.label);
    if (!node) {
      node = template.cloneNode(true) as HTMLElement;
      node.dataset.host = tab.id;
      nodes.set(tab.label, node);
    }
    paint(node, tab);
    if (strip.children[i] !== node) strip.insertBefore(node, strip.children[i] ?? null);
  });
  if (next.active !== before) {
    const node = next.active ? nodes.get(next.active) : undefined;
    node?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    const id = activeId();
    if (id) actions.active(id);
    if (next.active) actions.screen();
  }
  drawStage();
  actions.changed();
}

/** 遠端畫面蓋在這裡上面，所以平常只有沒開分頁時才看得到。 */
let staged = '';
function drawStage() {
  const tab = layout.tabs.find((t) => t.label === layout.active);
  const key = tab ? `t|${tab.name}` : `n|${shown}`;
  if (key === staged) return;
  staged = key;
  stage.replaceChildren(
    ...(tab
      ? [icon('i-host'), el('h3', {}, tab.name)]
      : [
          icon('i-host'),
          el('h3', {}, '還沒有開啟的主機'),
          el('p', {}, '在主機列表連按兩下，遠端畫面就會開在這裡。'),
          ...(shown ? [] : [el('div', {}, button('顯示主機列表', () => showSidebar(true)))]),
        ]),
  );
}

export const select = (id: string) => {
  actions.screen();
  void attempt(() => invoke('select_tab', { id }));
};
export const close = (id: string) => attempt(() => invoke('close_host', { id }));
export async function closeOthers(id: string) {
  // 先切過去，才不會每關一個就換一次畫面
  await attempt(() => invoke('select_tab', { id }));
  for (const tab of layout.tabs.filter((t) => t.id !== id)) await close(tab.id);
}
export function step(forward: boolean) {
  const { tabs, active } = layout;
  if (tabs.length < 2) return;
  const at = tabs.findIndex((t) => t.label === active);
  select(tabs[(at + (forward ? 1 : tabs.length - 1)) % tabs.length].id);
}

const tabOf = (e: Event) => (e.target as HTMLElement).closest<HTMLElement>('.tab');
const onClose = (e: Event) => !!(e.target as HTMLElement).closest('.tab button');
strip.addEventListener('mousedown', (e) => {
  const tab = tabOf(e);
  if (!tab) return;
  if (e.button === 1) e.preventDefault(); // 中鍵會變成自動捲動
  if (e.button === 0 && !onClose(e)) select(tab.dataset.host!);
});
strip.addEventListener('click', (e) => {
  if (onClose(e)) void close(tabOf(e)!.dataset.host!);
});
strip.addEventListener('auxclick', (e) => {
  const tab = tabOf(e);
  if (tab && e.button === 1) void close(tab.dataset.host!);
});
strip.addEventListener('contextmenu', (e) => {
  const tab = tabOf(e);
  if (!tab) return;
  e.preventDefault();
  const box = tab.getBoundingClientRect();
  const byMouse = e.button === 2;
  actions.menu(tab.dataset.host!, byMouse ? e.clientX : box.left + 8, byMouse ? e.clientY : box.bottom);
});
strip.addEventListener('wheel', (e) => (strip.scrollLeft += e.deltaY || e.deltaX), { passive: true });
strip.addEventListener('keydown', (e) => {
  const tab = tabOf(e);
  if (!tab || e.ctrlKey || e.metaKey || e.altKey) return;
  const all = [...strip.children] as HTMLElement[];
  const at = all.indexOf(tab);
  const to = { ArrowLeft: all[at - 1], ArrowRight: all[at + 1], Home: all[0], End: all.at(-1) }[e.key];
  if (to) to.focus();
  else if (e.key === 'Enter' || e.key === ' ') select(tab.dataset.host!);
  else if (e.key === 'Delete') void close(tab.dataset.host!);
  else return;
  e.preventDefault();
});

/** 工具列按鈕上的傳輸進度。 */
export function setSummary({ running, failed, sent, total }: Summary) {
  const count = $('count');
  const bar = $<HTMLProgressElement>('total');
  const share = total ? sent / total : 0;
  count.hidden = !running && !failed;
  count.textContent = String(running || failed);
  count.classList.toggle('failed', !running && failed > 0);
  bar.hidden = !running;
  bar.value = share;
  const note = running ? `，${running} 個進行中，完成 ${Math.floor(share * 100)}%` : failed ? `，${failed} 個沒有傳完` : '';
  $('transfers').title = `傳輸檔案${note}`;
  $('transfers').setAttribute('aria-label', `傳輸檔案${note}`);
}
setSummary({ running: 0, failed: 0, sent: 0, total: 0 });
draw();
