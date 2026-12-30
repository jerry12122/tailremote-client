import { invoke } from '@tauri-apps/api/core';
import { $, button, el } from './dom';
import { ask } from './tools';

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

const say = (text: string) => ($('machine-status').textContent = text);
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

const confirmed = async (title: string, text: string, ok: string, work: () => void) => {
  if (await ask(title, text, ok, { danger: true })) work();
};

/** 位址、指紋、權杖：看得到也要拿得走 */
const copyable = (text: string) =>
  el('div', {}, el('code', {}, text), button('複製', () => void navigator.clipboard.writeText(text).then(() => say('已複製'))));

function passwordForm(label: string, save: (password: string) => void) {
  const field = () => {
    const input = el('input', {});
    input.type = 'password';
    input.autocomplete = 'new-password';
    return input;
  };
  const first = field();
  const again = field();
  const submit = el('button', { className: 'btn main', disabled: true }, label);
  const error = el('p', { className: 'error', hidden: true, attrs: { role: 'alert' } });
  const fail = (text: string) => {
    error.textContent = text;
    error.hidden = false;
  };
  const form = el('form', {},
    el('label', { className: 'stack' }, '密碼（8 到 128 個字元）', first),
    el('label', { className: 'stack' }, '再輸入一次', again),
    error,
    submit,
  );
  form.oninput = () => {
    error.hidden = true;
    submit.disabled = !first.value || !again.value;
  };
  form.onsubmit = (e) => {
    e.preventDefault();
    const size = new TextEncoder().encode(first.value).length;
    if (size < 8 || size > 128) return fail('密碼要 8 到 128 個字元');
    if (first.value !== again.value) return fail('兩次輸入的密碼不一樣');
    save(first.value);
  };
  return form;
}

/** 開啟被控、等服務起來、設密碼並打開 IP 直連，一次做完。 */
const start = (password: string) =>
  run(async () => {
    await invoke('machine_enable', { on: true });
    for (let i = 0; !(await invoke<Status>('machine_status')).host; i++) {
      if (i > 30) throw '服務沒有起來';
      await new Promise((r) => setTimeout(r, 500));
    }
    await invoke('machine_apply', { settings: { password, enabled: true } });
  }, '已開啟');

const password = (direct: Direct) =>
  section(
    '密碼',
    el('p', {}, direct.hasPassword ? '已設定。連進來的人要輸入這組密碼。' : `還沒設定。目前用存取碼 ${direct.token ?? ''}。`),
    passwordForm(direct.hasPassword ? '更改密碼' : '設定密碼', (value) => void apply({ password: value }, '密碼已儲存')),
  );

function agent(direct: Direct) {
  const create = () =>
    run(async () => {
      agentToken = (await invoke<{ agentToken: string }>('machine_apply', { settings: { agentToken: 'create' } })).agentToken;
    }, '權杖已建立，只顯示這一次');
  const revoke = () =>
    void confirmed('要撤銷權杖嗎？', '使用這組權杖的自動化程式會立刻連不進來。', '撤銷', () => {
      agentToken = '';
      void apply({ agentToken: 'revoke' }, '權杖已撤銷');
    });
  const rotate = () => void confirmed('要換一組新權杖嗎？', '舊的權杖會立刻失效。', '換新', () => void create());
  return section(
    'Agent 存取',
    el('p', {}, '給自動化程式用的另一組密碼，可以單獨撤銷。在那台電腦把它當成這台主機的密碼存起來，再用 trc。'),
    ...(agentToken ? [copyable(agentToken)] : []),
    el(
      'div',
      {},
      button(direct.hasAgentToken ? '換一組新權杖' : '建立權杖', direct.hasAgentToken ? rotate : () => void create()),
      ...(direct.hasAgentToken ? [button('撤銷', revoke)] : []),
    ),
  );
}

function render(s: Status) {
  if (!s.installed) return [section('允許被控', el('p', {}, '這個版本沒有附被控元件。請用 Windows 安裝版。'))];
  if (!s.enabled)
    return [
      section('讓別人連進這台電腦', el('p', {}, '設一組密碼就能開啟。開啟後用 IP 直接連線，開機自動啟動。'), passwordForm('設定密碼並開啟', (value) => void start(value))),
    ];
  const power = section(
    '允許被控',
    el('p', {}, '已開啟，開機後會自動啟動。'),
    button('關閉被控', () =>
      void confirmed('要關閉被控嗎？', '目前的連線會中斷，其他電腦也連不進來，直到你再次開啟。', '關閉', () => void run(() => invoke('machine_enable', { on: false }))),
    ),
  );
  if (!s.host) return [power];
  const { url, connections, direct } = s.host;
  const addresses = [url, ...(direct.enabled ? (direct.addresses ?? []).map((a) => a.url) : [])].filter(Boolean);
  return [
    section(
      '連線',
      el('p', {}, addresses.length ? '其他電腦新增主機時輸入這些位址：' : '目前沒有可用的位址。打開下面的「IP 直連」。'),
      ...addresses.map(copyable),
      el('p', {}, `目前 ${connections} 個遠端畫面連線`),
      button('中斷所有連線', () => void run(() => invoke('machine_disconnect'), '已中斷')),
    ),
    password(direct),
    power,
    section(
      '權限',
      toggle('允許傳輸檔案', direct.allowFiles, false, (on) => void apply({ allowFiles: on }, '已更新')),
      toggle('允許終端機與指令（要先設密碼）', direct.allowTerminal, !direct.hasPassword, (on) => void apply({ allowTerminal: on }, '已更新')),
      toggle('IP 直連（HTTPS）', direct.enabled, false, (on) => void apply({ enabled: on }, '已更新')),
      el('p', { className: 'hint' }, '打開後，其他電腦可以用 IP 位址連進這台。'),
      ...(direct.error ? [el('p', {}, direct.error)] : []),
      ...(direct.enabled && direct.fingerprint ? [el('p', {}, '憑證指紋（第一次從區網連進來時核對）：'), copyable(direct.fingerprint)] : []),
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
  // 內容沒變、或密碼打到一半就不重畫，打的字才不會被清掉
  const typing = [...$('machine-content').querySelectorAll<HTMLInputElement>('input[type="password"]')].some((i) => i.value || i === document.activeElement);
  if (!force && (next === shown || typing)) return;
  shown = next;
  $('machine-content').replaceChildren(...render(status));
  if (status.error) say(status.error);
}

export const showMachine = () => void refresh(true);
// 頁面沒顯示時不問服務
setInterval(() => {
  if ($('machine-content').offsetParent) void refresh();
}, 3000);
