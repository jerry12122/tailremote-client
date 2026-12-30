import { FitAddon } from '@xterm/addon-fit';
import { Terminal } from '@xterm/xterm';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { $, button, el } from './dom';

type Entry = { name: string; dir: boolean; hidden: boolean; size: number; modified: number };
type Listing = { path: string; drives: string[]; entries: Entry[]; truncated?: boolean };

const say = (text: string) => ($('status').textContent = text);
const bytes = (n: number) => {
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  const i = n ? Math.min(units.length - 1, Math.floor(Math.log2(n) / 10)) : 0;
  return `${(n / 1024 ** i).toFixed(i ? 1 : 0)} ${units[i]}`;
};

function ask(title: string, text: string, ok: string, input?: HTMLInputElement): Promise<boolean> {
  const sheet = $<HTMLDialogElement>('sheet');
  return new Promise((done) => {
    const close = (answer: boolean) => {
      sheet.close();
      done(answer);
    };
    sheet.replaceChildren(
      el('h2', {}, title),
      el('p', {}, text),
      ...(input ? [input] : []),
      el('div', {}, button('取消', () => close(false)), button(ok, () => close(true), 'main')),
    );
    sheet.oncancel = () => done(false);
    sheet.showModal();
  });
}

class Pane {
  listing: Listing = { path: '', drives: [], entries: [] };
  selected = new Set<string>();
  other!: Pane;
  private anchor = 0;
  private root: HTMLElement;
  private list: HTMLElement;
  private path: HTMLInputElement;
  private drive: HTMLSelectElement;
  private copy: HTMLButtonElement;

  constructor(readonly remote: boolean) {
    const node = $<HTMLTemplateElement>('pane').content.cloneNode(true) as DocumentFragment;
    this.root = node.firstElementChild as HTMLElement;
    const q = <T extends HTMLElement>(s: string) => this.root.querySelector<T>(s)!;
    this.list = q('.entries');
    this.path = q('.path');
    this.drive = q('.drive');
    this.copy = q('.copy');
    q('.side').textContent = remote ? '遠端' : '本機';
    this.list.setAttribute('aria-label', remote ? '遠端檔案' : '本機檔案');
    this.copy.textContent = remote ? '← 下載' : '上傳 →';
    this.copy.onclick = () => void transfer(this);
    this.drive.onchange = () => void this.open(this.drive.value);
    q('.up').onclick = () => void this.open(this.parent());
    q('.reload').onclick = () => void this.open(this.listing.path);
    q('.mkdir').hidden = !remote;
    q('.mkdir').onclick = () => void this.newFolder();
    this.path.onkeydown = (e) => {
      if (e.key === 'Enter' && !e.isComposing) void this.open(this.path.value);
    };
    this.list.onkeydown = (e) => this.key(e);
    this.list.ondragover = (e) => {
      if (dragging !== this.other) return;
      e.preventDefault();
      this.list.classList.add('drop');
    };
    this.list.ondragleave = () => this.list.classList.remove('drop');
    this.list.ondrop = (e) => {
      e.preventDefault();
      this.list.classList.remove('drop');
      if (dragging === this.other) void transfer(this.other);
    };
    $('panes').append(node);
  }

  join(name: string) {
    const sep = this.remote || this.listing.path.includes('\\') ? '\\' : '/';
    return this.listing.path.replace(/[\\/]+$/, '') + sep + name;
  }

  private parent() {
    const trimmed = this.listing.path.replace(/[\\/]+$/, '');
    const at = Math.max(trimmed.lastIndexOf('\\'), trimmed.lastIndexOf('/'));
    return at < 0 ? this.listing.path : trimmed.slice(0, at + 1);
  }

  async open(path: string) {
    try {
      this.listing = await invoke<Listing>(this.remote ? 'tool_list' : 'local_list', { path });
    } catch (e) {
      say(String(e));
      return;
    }
    this.listing.entries.sort((a, b) => Number(b.dir) - Number(a.dir) || a.name.localeCompare(b.name, 'zh-Hant', { numeric: true }));
    this.path.value = this.listing.path;
    this.drive.replaceChildren(...this.listing.drives.map((d) => el('option', { value: d }, d)));
    this.drive.value = this.listing.drives.find((d) => this.listing.path.toUpperCase().startsWith(d.toUpperCase())) ?? '';
    this.selected.clear();
    this.render();
    say(this.listing.truncated ? '項目太多，只列出前面一部分' : '');
  }

  private render() {
    this.list.replaceChildren(
      ...this.listing.entries.map((entry, i) => {
        const row = el('li', { draggable: true, attrs: { role: 'option', 'aria-selected': String(this.selected.has(entry.name)) } },
          el('span', {}, entry.dir ? `${entry.name}\\` : entry.name),
          el('span', {}, entry.dir ? '' : bytes(entry.size)),
        );
        if (entry.hidden) row.style.opacity = '0.55';
        row.onclick = (e) => this.pick(i, e.ctrlKey || e.metaKey, e.shiftKey);
        row.ondblclick = () => {
          if (entry.dir) void this.open(this.join(entry.name));
        };
        row.ondragstart = (e) => {
          if (!this.selected.has(entry.name)) this.pick(i, false, false);
          dragging = this;
          e.dataTransfer?.setData('text/plain', entry.name);
        };
        row.ondragend = () => (dragging = null);
        return row;
      }),
    );
    this.copy.disabled = !this.selected.size;
  }

  private pick(i: number, toggle: boolean, range: boolean) {
    const names = this.listing.entries.map((e) => e.name);
    if (range) {
      const [a, b] = [this.anchor, i].sort((x, y) => x - y);
      this.selected = new Set(names.slice(a, b + 1));
    } else {
      if (!toggle) this.selected.clear();
      if (toggle && this.selected.has(names[i])) this.selected.delete(names[i]);
      else this.selected.add(names[i]);
      this.anchor = i;
    }
    // 只改狀態不重畫，雙擊和拖曳才不會斷掉
    [...this.list.children].forEach((row, at) => row.setAttribute('aria-selected', String(this.selected.has(names[at]))));
    this.copy.disabled = !this.selected.size;
  }

  private key(e: KeyboardEvent) {
    const last = this.listing.entries.length - 1;
    const step = { ArrowUp: -1, ArrowDown: 1 }[e.key];
    if (step !== undefined && last >= 0) {
      e.preventDefault();
      const from = this.selected.size ? this.listing.entries.findIndex((x) => this.selected.has(x.name)) : -1;
      const next = Math.max(0, Math.min(last, from + step));
      this.pick(next, false, false);
      this.list.children[next].scrollIntoView({ block: 'nearest' });
    } else if (e.key === 'Enter') {
      const only = this.listing.entries.find((x) => this.selected.has(x.name));
      if (this.selected.size === 1 && only?.dir) void this.open(this.join(only.name));
      else void transfer(this);
    } else if (e.key === 'Backspace') {
      void this.open(this.parent());
    } else if (e.key === 'a' && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      this.selected = new Set(this.listing.entries.map((x) => x.name));
      this.render();
    }
  }

  private async newFolder() {
    const input = el('input', { type: 'text', maxLength: 200, attrs: { 'aria-label': '資料夾名稱' } });
    if (!(await ask('新資料夾', this.listing.path, '建立', input))) return;
    const name = input.value.trim();
    if (!name || /[\\/:*?"<>|]/.test(name)) return void say('資料夾名稱不能用這些字元：\\ / : * ? " < > |');
    try {
      await invoke('tool_mkdir', { path: this.join(name) });
      await this.open(this.listing.path);
    } catch (e) {
      say(String(e));
    }
  }
}

let dragging: Pane | null = null;
let busy = false;

/** 把 `from` 選取的項目複製到另一欄目前的資料夾。 */
async function transfer(from: Pane) {
  const to = from.other;
  const items = from.listing.entries.filter((e) => from.selected.has(e.name));
  if (busy || !items.length || !to.listing.path) return;
  const taken = new Set(to.listing.entries.map((e) => e.name.toLowerCase()));
  const clash = items.filter((e) => taken.has(e.name.toLowerCase()));
  if (clash.length && !(await ask('要覆蓋嗎？', `目的地已經有 ${clash.map((e) => e.name).join('、')}。`, '覆蓋'))) return;
  busy = true;
  const progress = $<HTMLProgressElement>('progress');
  progress.hidden = false;
  let done = 0;
  try {
    for (const item of items) {
      say(`正在傳送 ${item.name}（${done + 1}/${items.length}）`);
      const args = { overwrite: clash.length > 0 };
      if (from.remote) {
        await invoke('tool_download', { ...args, from: from.join(item.name), dir: item.dir, size: item.size, to: to.listing.path });
      } else {
        await invoke('tool_upload', { ...args, from: from.join(item.name), to: to.listing.path });
      }
      done++;
    }
    await to.open(to.listing.path);
    say(`已傳送 ${done} 個項目`);
  } catch (e) {
    await to.open(to.listing.path);
    say(`傳了 ${done} 個，停在：${e}`);
  } finally {
    busy = false;
    progress.hidden = true;
  }
}

// 第一次清單回來才登入、記指紋，所以過一下再問
setTimeout(async () => {
  const print = await invoke<string | null>('tool_fingerprint').catch(() => null);
  if (print) $('status').title = `主機憑證指紋：${print}`, say(`憑證指紋 ${print.slice(0, 16)}…（滑鼠停在這裡看完整的）`);
}, 1500);
const local = new Pane(false);
const remote = new Pane(true);
local.other = remote;
remote.other = local;
void listen<{ name: string; done: number; total: number }>('copy', ({ payload: p }) => {
  $<HTMLProgressElement>('progress').value = p.total ? p.done / p.total : 1;
  say(`${p.name}　${bytes(p.done)} / ${bytes(p.total)}`);
});
void local.open('');
void remote.open('');

// 終端機第一次切過去才開
const screen = new Terminal({ cursorBlink: true, fontFamily: 'Cascadia Mono, Consolas, Menlo, monospace', fontSize: 13, scrollback: 5000 });
const fit = new FitAddon();
screen.loadAddon(fit);
let term = '';
let started = false;
const termStatus = (text: string, retry = false) => {
  $('term-status').textContent = text;
  $('restart').hidden = !retry;
};

async function start() {
  screen.reset();
  fit.fit();
  termStatus('正在開啟…');
  let id: string;
  try {
    id = term = await invoke<string>('term_open', { cols: screen.cols, rows: screen.rows });
  } catch (e) {
    return termStatus(String(e), true);
  }
  termStatus('已連線');
  screen.focus();
  let after = 0;
  while (term === id) {
    try {
      const chunk = await invoke<{ data: number[]; next: number; closed: boolean }>('term_read', { term: id, after });
      after = chunk.next;
      if (chunk.data.length) screen.write(new Uint8Array(chunk.data));
      if (chunk.closed) break;
    } catch (e) {
      return termStatus(String(e), true);
    }
  }
  if (term === id) {
    void invoke('term_close', { term: id }).catch(() => {});
    term = '';
    termStatus('已結束', true);
  }
}

// 按鍵依序送出，送的期間打的字併成下一批
let pending = '';
let sending = false;
screen.onData(async (data) => {
  pending += data;
  if (sending) return;
  sending = true;
  while (pending && term) {
    const batch = pending;
    pending = '';
    try {
      await invoke('term_write', { term, data: batch });
    } catch (e) {
      termStatus(String(e), true);
    }
  }
  pending = '';
  sending = false;
});
screen.onResize(({ cols, rows }) => {
  if (term) void invoke('term_resize', { term, cols, rows }).catch(() => {});
});
new ResizeObserver(() => {
  if (!$('terminal').hidden) fit.fit();
}).observe($('screen'));
$('restart').onclick = () => void start();

function show(name: 'files' | 'terminal') {
  for (const id of ['files', 'terminal']) {
    $(id).hidden = id !== name;
    $(`tab-${id}`).setAttribute('aria-selected', String(id === name));
  }
  if (name !== 'terminal') return;
  if (!started) {
    started = true;
    screen.open($('screen'));
    void start();
  } else {
    fit.fit();
    screen.focus();
  }
}
$('tab-files').onclick = () => show('files');
$('tab-terminal').onclick = () => show('terminal');
