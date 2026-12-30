import { invoke } from '@tauri-apps/api/core';
import { $, attempt, button, el, icon } from './dom';
import type { Host } from './types';

const sheet = $<HTMLDialogElement>('sheet');
const alertBox = $<HTMLDialogElement>('alert');
export const dialogOpen = () => sheet.open || alertBox.open;
export function afterDialog(run: () => void) {
  if (sheet.open) sheet.addEventListener('close', run, { once: true });
  else run();
}

/** 遠端畫面會蓋住對話框，所以開著時請它先讓開。 */
let onToggle = (_open: boolean) => {};
export function watchDialogs(run: (open: boolean) => void) {
  onToggle = run;
  for (const box of [sheet, alertBox]) box.addEventListener('close', () => onToggle(dialogOpen()));
}

function show(dialog: HTMLDialogElement, title: string, lead: string, body: Node[], actions: Node[]) {
  const id = `${dialog.id}-title`;
  dialog.setAttribute('aria-labelledby', id);
  dialog.replaceChildren(
    el('h3', { id }, title),
    ...(lead ? [el('p', { className: 'lead', id: `${id}-lead` }, lead)] : []),
    ...body,
    el('div', { className: 'actions' }, ...actions),
  );
  if (lead) dialog.setAttribute('aria-describedby', `${id}-lead`);
  else dialog.removeAttribute('aria-describedby');
  if (!dialog.open) dialog.showModal();
  onToggle(true);
}

export function alertMessage(title: string, message: string) {
  const ok = button('好', () => alertBox.close(), 'main');
  show(alertBox, title, message, [], [ok]);
  ok.focus();
}

/** 刪除不能復原，所以先問，而且按 Return 不會刪。 */
export function confirmRemove(host: Host) {
  const remove = button(
    '移除',
    async () => {
      remove.disabled = true;
      const failed = await attempt(() => invoke('remove_host', { id: host.id }));
      alertBox.close();
      if (failed) alertMessage(`無法移除「${host.name}」`, failed);
      else sheet.close();
    },
    'danger',
  );
  const cancel = button('取消', () => alertBox.close());
  show(alertBox, `要移除「${host.name}」嗎？`, '這台主機的設定和保存的密碼會一起刪除。遠端電腦不受影響。', [], [cancel, remove]);
  cancel.focus();
}

function field(label: string, input: HTMLInputElement, hint: string, side?: HTMLElement) {
  input.id = `f-${input.name}`;
  const note = el('p', { className: 'hint', id: `${input.id}-hint` }, hint);
  const error = el('p', { className: 'error', hidden: true, id: `${input.id}-error`, attrs: { role: 'alert' } });
  input.setAttribute('aria-describedby', `${note.id} ${error.id}`);
  const row = side ? el('div', { className: 'with-button' }, input, side) : input;
  const node = el('div', { className: 'fieldset' }, el('label', { className: 'label', htmlFor: input.id }, label), row, error, note);
  const fail = (text: string | null) => {
    error.hidden = !text;
    error.replaceChildren(...(text ? [icon('i-warn'), el('span', {}, text)] : []));
    input.setAttribute('aria-invalid', String(!!text));
    if (text) input.focus();
  };
  input.addEventListener('input', () => fail(null));
  return { node, fail, note };
}

function form(body: Node[], save: () => Promise<void>) {
  const f = el('form', { id: 'form', noValidate: true }, ...body);
  f.onsubmit = async (e) => {
    e.preventDefault();
    const submit = sheet.querySelector<HTMLButtonElement>('button[type=submit]')!;
    if (submit.disabled) return;
    submit.disabled = true;
    await save();
    submit.disabled = false;
  };
  return f;
}

const submitButton = (text: string) => {
  const b = el('button', { type: 'submit', className: 'btn main' }, text);
  b.setAttribute('form', 'form');
  return b;
};

export function addHost(expectNew: (on: boolean) => void) {
  const address = el('input', { name: 'address', type: 'text', placeholder: '例如 192.168.1.20:8080', spellcheck: false, autocomplete: 'off' });
  const name = el('input', { name: 'name', type: 'text', placeholder: '沿用位址', maxLength: 80, autocomplete: 'off' });
  const a = field('位址', address, '填 IP 或電腦名稱就好。官方版請寫完整網址（http://…:7444）。');
  const n = field('顯示名稱（選填）', name, '');
  n.note.remove();
  const submit = submitButton('新增');
  const update = () => (submit.disabled = !address.value.trim());
  address.addEventListener('input', update);
  const f = form([a.node, n.node], async () => {
    expectNew(true);
    const failed = await attempt(() => invoke('add_host', { name: name.value, address: address.value }));
    if (failed) {
      expectNew(false);
      a.fail(failed);
    } else sheet.close();
  });
  show(sheet, '新增主機', '', [f], [button('取消', () => sheet.close()), submit]);
  update();
  address.focus();
}

const rename = (host: Host, name: string) => invoke('rename_host', { id: host.id, name });
const nameInput = (host: Host) =>
  el('input', { name: 'name', type: 'text', value: host.name, placeholder: host.originalName, maxLength: 80, spellcheck: false, autocomplete: 'off' });
const originalHint = (host: Host) => (host.name === host.originalName ? '' : `清空就恢復成原本的「${host.originalName}」。`);

export function renameHost(host: Host) {
  const name = nameInput(host);
  const n = field('名稱', name, `只改這個程式裡的名稱，不影響遠端電腦。${originalHint(host)}`);
  const f = form([n.node], async () => {
    const failed = await attempt(() => rename(host, name.value));
    if (failed) n.fail(failed);
    else sheet.close();
  });
  show(sheet, `重新命名「${host.name}」`, '', [f], [button('取消', () => sheet.close()), submitButton('重新命名')]);
  name.select();
}

function toggle(text: string, hint: string, checked: boolean): [HTMLElement, HTMLInputElement] {
  const box = el('input', { type: 'checkbox', checked, attrs: { role: 'switch' } });
  return [el('label', {}, el('span', {}, text, el('span', { className: 'hint block' }, hint)), box), box];
}

export function editHost(host: Host, platform: string) {
  const mac = platform === 'macos';
  const [captureRow, capture] = toggle(
    '把系統快捷鍵送到遠端',
    mac ? 'Cmd+Tab、Cmd+Q 等。連按兩下右 Command 暫停。' : 'Win、Alt+Tab 等。連按兩下右 Ctrl 暫停。',
    host.capture,
  );
  const [certRow, cert] = toggle('接受自簽憑證', '只在這台主機是你的時候打開。下次開啟時生效，第一次會請你核對憑證指紋。', host.allowInvalidCert);
  const code = el('input', { name: 'code', type: 'password', autocomplete: 'off', maxLength: 256 });
  const store = mac ? 'macOS 鑰匙圈' : 'Windows 認證管理員';
  const forget = button('忘記密碼', async () => {
    const failed = await attempt(() => invoke('clear_credential', { id: host.id }));
    if (failed) return c.fail(failed);
    forget.remove();
    code.placeholder = '密碼';
    code.focus();
  });
  const c = field('密碼', code, `保存在 ${store}。用來登入主機，也給遠端工具和 trc 使用。`, host.hasCredential ? forget : undefined);
  code.placeholder = host.hasCredential ? '已保存' : '密碼';

  const name = nameInput(host);
  const n = field('名稱', name, originalHint(host));
  if (!originalHint(host)) n.note.remove();

  const group = el('div', { className: 'group' }, captureRow, ...(host.url.startsWith('https:') && !mac ? [certRow] : []));
  const f = form([n.node, group, c.node], async () => {
    const failed = await attempt(async () => {
      if (name.value.trim() !== host.name) await rename(host, name.value);
      await invoke('set_prefs', { id: host.id, capture: capture.checked, allowInvalidCert: cert.checked });
      if (code.value.trim()) await invoke('set_credential', { id: host.id, code: code.value });
    });
    if (failed) c.fail(failed);
    else sheet.close();
  });
  const actions = [button('取消', () => sheet.close()), submitButton('儲存')];
  actions.unshift(button('移除主機…', () => confirmRemove(host), 'danger lead-end'));
  show(sheet, host.name, host.url, [f], actions);
  name.focus({ preventScroll: true });
}
