import { invoke } from '@tauri-apps/api/core';
import { $, button, el } from './dom';

type Direct = {
  enabled: boolean;
  hasPassword: boolean;
  allowFiles: boolean;
  allowTerminal: boolean;
  hasAgentToken?: boolean;
  fingerprint?: string;
  token?: string;
  addresses?: { url: string; label: string }[];
  error?: string;
};
type Status = { installed: boolean; enabled: boolean; error?: string; host?: { url: string; connections: number; direct: Direct } };

const say = (text: string) => ($('status').textContent = text);
let busy = false;
/// 只在建立的當下顯示一次
let agentToken = '';

async function run(work: () => Promise<unknown>, done = '') {
  if (busy) return;
  busy = true;
  say('處理中…');
  try {
    await work();
    say(done);
  } catch (e) {
    say(String(e));
  } finally {
    busy = false;
    await refresh(true);
  }
}

const apply = (settings: Record<string, unknown>, done: string) => run(() => invoke('machine_apply', { settings }), done);

function toggle(label: string, checked: boolean, disabled: boolean, change: (on: boolean) => void) {
  const box = el('input', {});
  box.type = 'checkbox';
  box.checked = checked;
  box.disabled = disabled;
  box.onchange = () => change(box.checked);
  return el('label', {}, box, label);
}

const section = (title: string, ...body: (Node | string)[]) => el('section', {}, el('h2', {}, title), ...body);

function password(direct: Direct) {
  const field = (placeholder: string) => {
    const input = el('input', {});
    input.type = 'password';
    input.placeholder = placeholder;
    input.ariaLabel = placeholder;
    input.autocomplete = 'new-password';
    return input;
  };
  const first = field('新密碼（8 到 128 個字元）');
  const again = field('再輸入一次');
  const form = el('form', {}, first, again, el('button', { className: 'btn main' }, direct.hasPassword ? '更改密碼' : '設定密碼'));
  form.onsubmit = (e) => {
    e.preventDefault();
    const size = new TextEncoder().encode(first.value).length;
    if (size < 8 || size > 128) return say('密碼要 8 到 128 個字元');
    if (first.value !== again.value) return say('兩次輸入的密碼不一樣');
    void apply({ password: first.value }, '密碼已儲存');
  };
  return section(
    '密碼',
    el('p', {}, direct.hasPassword ? '已設定。連進來的人要輸入這組密碼。' : `還沒設定。目前用存取碼 ${direct.token ?? ''}。`),
    form,
    ...(direct.hasPassword ? [button('清除密碼', () => void apply({ password: '' }, '已改回存取碼'))] : []),
  );
}

function agent(direct: Direct) {
  const create = () =>
    run(async () => {
      agentToken = (await invoke<{ agentToken: string }>('machine_apply', { settings: { agentToken: 'create' } })).agentToken;
    }, '權杖已建立，只顯示這一次');
  const revoke = () => {
    agentToken = '';
    void apply({ agentToken: 'revoke' }, '權杖已撤銷');
  };
  return section(
    'Agent 存取',
    el('p', {}, '給自動化程式用的另一組密碼，可以單獨撤銷。在那台電腦把它當成這台主機的密碼存起來，再用 trc。'),
    ...(agentToken ? [el('code', {}, agentToken), button('複製', () => void navigator.clipboard.writeText(agentToken).then(() => say('已複製')))] : []),
    el(
      'div',
      {},
      button(direct.hasAgentToken ? '換一組新權杖' : '建立權杖', () => void create()),
      ...(direct.hasAgentToken ? [button('撤銷', revoke)] : []),
    ),
  );
}

function render(s: Status) {
  if (!s.installed) return [section('允許被控', el('p', {}, '這個版本沒有附被控元件。請用 Windows 安裝版。'))];
  const power = section(
    '允許被控',
    el('p', {}, s.enabled ? '已開啟，開機後會自動啟動。' : '關閉中。開啟後其他電腦可以連進這台電腦，開機自動啟動。'),
    button(s.enabled ? '關閉被控' : '開啟被控', () => void run(() => invoke('machine_enable', { on: !s.enabled })), s.enabled ? '' : 'main'),
  );
  if (!s.host) return [power];
  const { url, connections, direct } = s.host;
  const addresses = [url, ...(direct.enabled ? (direct.addresses ?? []).map((a) => a.url) : [])].filter(Boolean);
  return [
    power,
    section(
      '連線',
      el('p', {}, addresses.length ? '其他電腦用這些網址連進來：' : '目前沒有可用的網址。開啟 Tailscale，或打開下面的區網直連。'),
      ...addresses.map((a) => el('code', {}, a)),
      el('p', {}, `目前 ${connections} 個遠端畫面連線`),
      button('中斷所有連線', () => void run(() => invoke('machine_disconnect'), '已中斷')),
    ),
    password(direct),
    section(
      '權限',
      toggle('允許傳輸檔案', direct.allowFiles, false, (on) => void apply({ allowFiles: on }, '已更新')),
      toggle('允許終端機與指令（要先設密碼）', direct.allowTerminal, !direct.hasPassword, (on) => void apply({ allowTerminal: on }, '已更新')),
      toggle('區網直連（不經 Tailscale，HTTPS）', direct.enabled, false, (on) => void apply({ enabled: on }, '已更新')),
      ...(direct.error ? [el('p', {}, direct.error)] : []),
      ...(direct.enabled && direct.fingerprint ? [el('p', {}, '憑證指紋（第一次從區網連進來時核對）：'), el('code', {}, direct.fingerprint)] : []),
    ),
    ...(direct.hasPassword ? [agent(direct)] : []),
  ];
}

let shown = '';
async function refresh(force = false) {
  if (busy) return;
  const status = await invoke<Status>('machine_status').catch((e) => (say(String(e)), null));
  if (!status) return;
  const next = JSON.stringify(status);
  // 內容沒變就不重畫，正在打的密碼才不會被清掉
  if (!force && next === shown) return;
  shown = next;
  $('content').replaceChildren(...render(status));
  if (status.error) say(status.error);
}

void refresh();
setInterval(() => void refresh(), 3000);
