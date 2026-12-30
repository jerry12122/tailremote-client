import { FitAddon } from '@xterm/addon-fit';
import { Terminal } from '@xterm/xterm';
import { invoke } from '@tauri-apps/api/core';
import { $, button, el } from './dom';

type Entry = { name: string; dir: boolean; hidden: boolean; size: number; modified: number };
type Listing = { path: string; drives: string[]; entries: Entry[]; truncated?: boolean };

const bytes = (n: number) => {
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  const i = n ? Math.min(units.length - 1, Math.floor(Math.log2(n) / 10)) : 0;
  return `${(n / 1024 ** i).toFixed(i ? 1 : 0)} ${units[i]}`;
};

/** 破壞性的動作用 `danger`，焦點放在取消，按 Enter 不會誤觸。 */
export function ask(title: string, text: string, ok: string, { input, danger = false }: { input?: HTMLInputElement; danger?: boolean } = {}): Promise<boolean> {
  const sheet = $<HTMLDialogElement>('ask');
  return new Promise((done) => {
    const close = (answer: boolean) => {
      sheet.close();
      done(answer);
    };
    const cancel = button('取消', () => close(false));
    const confirm = el('button', { className: danger ? 'btn danger' : 'btn main' }, ok);
    const form = el('form', {},
      el('h3', {}, title),
      el('p', { className: 'lead' }, text),
      ...(input ? [el('div', { className: 'fieldset' }, input)] : []),
      el('div', { className: 'actions' }, cancel, confirm),
    );
    form.onsubmit = (e) => {
      e.preventDefault();
      close(true);
    };
    sheet.replaceChildren(form);
    sheet.oncancel = () => done(false);
    sheet.showModal();
    (input ?? (danger ? cancel : confirm)).focus();
  });
}

let paneCount = 0;

class Pane {
  listing: Listing = { path: '', drives: [], entries: [] };
  selected = new Set<string>();
  other!: Pane;
  private anchor = 0;
  private cursor = -1;
  private readonly prefix = `entry${++paneCount}-`;
  private root: HTMLElement;
  readonly list: HTMLElement;
  private path: HTMLInputElement;
  private drive: HTMLSelectElement;
  private copy: HTMLButtonElement;

  constructor(
    private view: Tools,
    readonly remote: boolean,
  ) {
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
    this.copy.onclick = () => void this.view.transfer(this);
    this.drive.onchange = () => void this.open(this.drive.value);
    q('.up').onclick = () => void this.open(this.parent());
    q('.reload').onclick = () => void this.open(this.listing.path);
    q('.mkdir').hidden = !remote;
    q('.mkdir').onclick = () => void this.newFolder();
    this.path.onkeydown = (e) => {
      if (e.key === 'Enter' && !e.isComposing) void this.open(this.path.value);
    };
    this.list.onkeydown = (e) => this.key(e);
    view.panes.append(node);
  }

  join(name: string) {
    // `/` 開頭是 Linux 或 macOS 的路徑，不管在哪一欄
    const sep = !this.listing.path.startsWith('/') && (this.remote || this.listing.path.includes('\\')) ? '\\' : '/';
    return this.listing.path.replace(/[\\/]+$/, '') + sep + name;
  }

  private parent() {
    const trimmed = this.listing.path.replace(/[\\/]+$/, '');
    const at = Math.max(trimmed.lastIndexOf('\\'), trimmed.lastIndexOf('/'));
    return at < 0 ? this.listing.path : trimmed.slice(0, at + 1);
  }

  private note(text: string) {
    this.list.replaceChildren(el('li', { className: 'empty', attrs: { role: 'presentation' } }, text));
  }

  async open(path: string) {
    if (!this.listing.entries.length) this.note('讀取中…');
    try {
      this.listing = await invoke<Listing>(this.remote ? 'tool_list' : 'local_list', { id: this.view.id, path });
    } catch (e) {
      this.view.say(String(e));
      if (!this.listing.entries.length) this.note(`讀不到這個資料夾：${e}`);
      return;
    }
    this.listing.entries.sort((a, b) => Number(b.dir) - Number(a.dir) || a.name.localeCompare(b.name, 'zh-Hant', { numeric: true }));
    this.path.value = this.listing.path;
    this.drive.replaceChildren(...this.listing.drives.map((d) => el('option', { value: d }, d)));
    this.drive.value = this.listing.drives.find((d) => this.listing.path.toUpperCase().startsWith(d.toUpperCase())) ?? '';
    this.selected.clear();
    this.cursor = -1;
    this.list.removeAttribute('aria-activedescendant');
    this.render();
    this.view.say(this.listing.truncated ? '項目太多，只列出前面一部分' : '');
  }

  private render() {
    this.list.replaceChildren(
      ...this.listing.entries.map((entry, i) => {
        const row = el('li', { id: this.prefix + i, className: entry.hidden ? 'dim' : '', attrs: { role: 'option', 'aria-selected': String(this.selected.has(entry.name)) } },
          el('span', {}, entry.dir ? `${entry.name}\\` : entry.name),
          el('span', {}, entry.dir ? '' : bytes(entry.size)),
        );
        row.onclick = (e) => this.pick(i, e.ctrlKey || e.metaKey, e.shiftKey);
        row.ondblclick = () => {
          if (entry.dir) void this.open(this.join(entry.name));
        };
        row.onpointerdown = (e) => {
          if (e.button) return;
          this.drag(e, i);
        };
        return row;
      }),
    );
    if (!this.listing.entries.length) this.note('資料夾是空的');
    this.copy.disabled = !this.selected.size;
  }

  private drag(start: PointerEvent, i: number) {
    let ghost: HTMLElement | undefined;
    const over = (e: PointerEvent) => document.elementFromPoint(e.clientX, e.clientY)?.closest('.entries') === this.other.list;
    const move = (e: PointerEvent) => {
      if (!ghost) {
        if (Math.hypot(e.clientX - start.clientX, e.clientY - start.clientY) < 8) return;
        const name = this.listing.entries[i].name;
        if (!this.selected.has(name)) this.pick(i, false, false);
        ghost = el('div', { className: 'ghost' }, this.selected.size > 1 ? `${this.selected.size} 個項目` : name);
        document.body.append(ghost);
      }
      ghost.style.translate = `${e.clientX + 12}px ${e.clientY + 8}px`;
      this.other.list.classList.toggle('drop', over(e));
    };
    const end = (e: PointerEvent) => {
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', end);
      window.removeEventListener('pointercancel', end);
      this.other.list.classList.remove('drop');
      if (!ghost) return;
      ghost.remove();
      if (e.type === 'pointerup' && over(e)) void this.view.transfer(this);
    };
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', end);
    window.addEventListener('pointercancel', end);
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
    this.cursor = i;
    this.list.setAttribute('aria-activedescendant', this.prefix + i);
    // 只改狀態不重畫，雙擊和拖曳才不會斷掉
    [...this.list.children].forEach((row, at) => row.setAttribute('aria-selected', String(this.selected.has(names[at]))));
    this.copy.disabled = !this.selected.size;
  }

  private key(e: KeyboardEvent) {
    const last = this.listing.entries.length - 1;
    const step = { ArrowUp: -1, ArrowDown: 1 }[e.key];
    if (step !== undefined && last >= 0) {
      e.preventDefault();
      const next = Math.max(0, Math.min(last, this.cursor + step));
      this.pick(next, false, e.shiftKey && this.cursor >= 0);
      this.list.children[next].scrollIntoView({ block: 'nearest' });
    } else if (e.key === 'Enter') {
      const only = this.listing.entries.find((x) => this.selected.has(x.name));
      if (this.selected.size === 1 && only?.dir) void this.open(this.join(only.name));
      else void this.view.transfer(this);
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
    if (!(await ask('新資料夾', this.listing.path, '建立', { input }))) return;
    const name = input.value.trim();
    if (!name || /[\\/:*?"<>|]/.test(name)) return void this.view.say('資料夾名稱不能用這些字元：\\ / : * ? " < > |');
    try {
      await invoke('tool_mkdir', { id: this.view.id, path: this.join(name) });
      await this.open(this.listing.path);
    } catch (e) {
      this.view.say(String(e));
    }
  }
}

export class Tools {
  readonly root: HTMLElement;
  readonly panes: HTMLElement;
  private local: Pane;
  private remote: Pane;
  private busy = false;
  private progress: HTMLProgressElement;
  private screen = new Terminal({ cursorBlink: true, fontFamily: 'Cascadia Mono, Consolas, Menlo, monospace', fontSize: 13, scrollback: 5000 });
  private fit = new FitAddon();
  private term = '';
  private started = false;
  private pending = '';
  private sending = false;

  constructor(readonly id: string) {
    this.root = ($<HTMLTemplateElement>('toolview').content.cloneNode(true) as DocumentFragment).firstElementChild as HTMLElement;
    this.panes = this.q('.panes');
    this.progress = this.q<HTMLProgressElement>('progress');
    this.local = new Pane(this, false);
    this.remote = new Pane(this, true);
    this.local.other = this.remote;
    this.remote.other = this.local;
    this.screen.loadAddon(this.fit);
    // 有選取時 Ctrl+C 是複製，沒選取才送中斷給遠端
    this.screen.attachCustomKeyEventHandler((e) => {
      if (e.type !== 'keydown' || !(e.ctrlKey || e.metaKey) || e.code !== 'KeyC' || !this.screen.hasSelection()) return true;
      e.preventDefault();
      void navigator.clipboard.writeText(this.screen.getSelection()).then(() => this.screen.clearSelection());
      return false;
    });
    this.screen.onData((data) => void this.send(data));
    this.screen.onResize(({ cols, rows }) => {
      if (this.term) void invoke('term_resize', { id, term: this.term, cols, rows }).catch(() => {});
    });
    new ResizeObserver(() => {
      if (this.q('.screen').offsetParent) this.fit.fit();
    }).observe(this.q('.screen'));
    this.q('.restart').onclick = () => void this.start();
    void this.local.open('');
    // 第一次清單回來才登入、記指紋
    void this.remote.open('').then(async () => {
      const print = await invoke<string | null>('tool_fingerprint', { id }).catch(() => null);
      if (!print) return;
      this.q('.status').title = `主機憑證指紋：${print}`;
      this.say(`憑證指紋 ${print.slice(0, 16)}…（滑鼠停在這裡看完整的）`);
    });
  }

  private q<T extends HTMLElement = HTMLElement>(selector: string) {
    return this.root.querySelector<T>(selector)!;
  }

  say(text: string) {
    this.q('.status').textContent = text;
  }

  copied(name: string, done: number, total: number) {
    this.progress.value = total ? done / total : 1;
    this.say(`${name}　${bytes(done)} / ${bytes(total)}`);
  }

  /** 把 `from` 選取的項目複製到另一欄目前的資料夾。 */
  async transfer(from: Pane) {
    const to = from.other;
    const items = from.listing.entries.filter((e) => from.selected.has(e.name));
    if (this.busy || !items.length || !to.listing.path) return;
    const taken = new Set(to.listing.entries.map((e) => e.name.toLowerCase()));
    const clash = items.filter((e) => taken.has(e.name.toLowerCase()));
    if (clash.length && !(await ask('要覆蓋嗎？', `目的地已經有 ${clash.map((e) => e.name).join('、')}。`, '覆蓋', { danger: true }))) return;
    this.busy = true;
    this.progress.hidden = false;
    let done = 0;
    try {
      for (const item of items) {
        this.say(`正在傳送 ${item.name}（${done + 1}/${items.length}）`);
        const args = { id: this.id, overwrite: clash.length > 0 };
        if (from.remote) {
          await invoke('tool_download', { ...args, from: from.join(item.name), dir: item.dir, size: item.size, to: to.listing.path });
        } else {
          await invoke('tool_upload', { ...args, from: from.join(item.name), to: to.listing.path });
        }
        done++;
      }
      await to.open(to.listing.path);
      this.say(`已傳送 ${done} 個項目`);
    } catch (e) {
      await to.open(to.listing.path);
      this.say(`傳了 ${done} 個，停在：${e}`);
    } finally {
      this.busy = false;
      this.progress.hidden = true;
    }
  }

  private status(text: string, retry = false) {
    this.q('.term-status').textContent = text;
    this.q('.restart').hidden = !retry;
  }

  private async start() {
    const { id } = this;
    this.screen.reset();
    this.fit.fit();
    this.status('正在開啟…');
    let term: string;
    try {
      term = this.term = await invoke<string>('term_open', { id, cols: this.screen.cols, rows: this.screen.rows });
    } catch (e) {
      return this.status(String(e), true);
    }
    this.status('已連線');
    this.screen.focus();
    let after = 0;
    while (this.term === term) {
      try {
        const chunk = await invoke<{ data: number[]; next: number; closed: boolean }>('term_read', { id, term, after });
        after = chunk.next;
        if (chunk.data.length) this.screen.write(new Uint8Array(chunk.data));
        if (chunk.closed) break;
      } catch (e) {
        return this.status(String(e), true);
      }
    }
    if (this.term === term) {
      void invoke('term_close', { id, term }).catch(() => {});
      this.term = '';
      this.status('已結束', true);
    }
  }

  /** 按鍵依序送出，送的期間打的字併成下一批 */
  private async send(data: string) {
    this.pending += data;
    if (this.sending) return;
    this.sending = true;
    while (this.pending && this.term) {
      const batch = this.pending;
      this.pending = '';
      try {
        await invoke('term_write', { id: this.id, term: this.term, data: batch });
      } catch (e) {
        this.status(String(e), true);
      }
    }
    this.pending = '';
    this.sending = false;
  }

  show(name: 'files' | 'terminal') {
    this.q('.files').hidden = name !== 'files';
    this.q('.terminal').hidden = name !== 'terminal';
    if (name !== 'terminal') return;
    // 終端機第一次切過來才開
    if (!this.started) {
      this.started = true;
      this.screen.open(this.q('.screen'));
      void this.start();
    } else {
      this.fit.fit();
      this.screen.focus();
    }
  }
}
