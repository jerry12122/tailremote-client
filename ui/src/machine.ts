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
  interfaces?: { name: string; label: string; selected: boolean }[];
  error?: string;
};
type Status = { installed: boolean; enabled: boolean; error?: string; host?: { url: string; connections: number; direct: Direct } };

const say = (text: string) => ($('machine-status').textContent = text);
let busy = false;
/// 同一個容器畫兩頁：「本機」看狀態，「設定」改東西
let settings = false;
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

/** 分組清單：標題、一框若干列、下方註腳 */
function section(title: string, rows: (Node | null)[], ...notes: (string | Node)[]) {
  return el('section', {},
    ...(title ? [el('h2', {}, title)] : []),
    el('div', { className: 'group' }, ...rows.filter((r): r is Node => !!r)),
    ...notes.map((n) => (typeof n === 'string' ? el('p', { className: 'hint' }, n) : n)),
  );
}

const title = (text: string, sub = '') => el('span', {}, text, ...(sub ? [el('span', { className: 'hint' }, sub)] : []));
const row = (text: string, sub = '', ...trailing: Node[]) => el('div', { className: 'item' }, title(text, sub), ...trailing);

function check(checked: boolean, disabled: boolean, change: (on: boolean) => void, role = '') {
  const box = el('input', { type: 'checkbox', checked, disabled, attrs: role ? { role } : {} });
  box.onchange = () => change(box.checked);
  return box;
}

/** 單一開關：靠右的 switch */
const toggle = (text: string, sub: string, checked: boolean, change: (on: boolean) => void, disabled = false) =>
  el('label', {}, title(text, sub), check(checked, disabled, change, 'switch'));

/** 多選：靠左的核取方塊 */
const choice = (text: string, sub: string, checked: boolean, change: (on: boolean) => void) =>
  el('label', {}, check(checked, false, change), title(text, sub));

const confirmed = async (heading: string, text: string, ok: string, work: () => void) => {
  if (await ask(heading, text, ok, { danger: true })) work();
};

/** 位址、指紋、權杖：看得到也要拿得走 */
const copyable = (text: string, sub = '') =>
  el('div', { className: 'item' }, el('span', {}, el('code', {}, text), ...(sub ? [el('span', { className: 'hint' }, sub)] : [])),
    button('複製', () => void navigator.clipboard.writeText(text).then(() => say('已複製'))));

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
  const form = el('form', { className: 'password' },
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

function changePassword(heading: string) {
  const sheet = $<HTMLDialogElement>('ask');
  const form = passwordForm('儲存', (value) => {
    sheet.close();
    void apply({ password: value }, '密碼已儲存');
  });
  const submit = form.querySelector<HTMLElement>('button[type=submit], button.main')!;
  form.append(el('div', { className: 'actions' }, button('取消', () => sheet.close()), submit));
  sheet.oncancel = null;
  sheet.replaceChildren(el('h3', {}, heading), form);
  sheet.showModal();
}

const password = (direct: Direct) => {
  const label = direct.hasPassword ? '更改密碼…' : '設定密碼…';
  return section('密碼', [row('連線密碼', direct.hasPassword ? '已設定' : `還沒設定，目前用存取碼 ${direct.token ?? ''}`, button(label, () => changePassword(label.slice(0, -1))))], '連進這台電腦的人要輸入這組密碼。');
};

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
  const buttons = direct.hasAgentToken
    ? [button('換新…', rotate), button('撤銷…', revoke, 'danger')]
    : [button('建立權杖', () => void create())];
  return section(
    'Agent 存取',
    [row('權杖', direct.hasAgentToken ? '已建立' : '尚未建立', ...buttons), agentToken ? copyable(agentToken, '只顯示這一次') : null],
    '給自動化程式用的另一組密碼，可以單獨撤銷。在那台電腦把它當成這台主機的密碼存起來，再用 trc。',
  );
}

const off = () =>
  void confirmed('要關閉被控嗎？', '目前的連線會中斷，其他電腦也連不進來，直到你再次開啟。', '關閉', () => void run(() => invoke('machine_enable', { on: false })));

/** 都不勾＝全部介面 */
function network(direct: Direct) {
  const adapters = direct.interfaces ?? [];
  const pick = (name: string, on: boolean) => {
    const listen = adapters.filter((a) => (a.name === name ? on : a.selected)).map((a) => a.name);
    void apply({ listen }, listen.length ? '只監聽勾選的介面' : '監聽所有介面');
  };
  return section(
    '監聽的網路介面',
    adapters.map((a) => choice(a.name, a.label || '目前沒有位址', a.selected, (on) => pick(a.name, on))),
    adapters.some((a) => a.selected) ? '只有勾選的介面連得進來。全部取消勾選即監聽所有介面。' : '目前監聽所有介面。勾選後只監聽勾選的介面。',
    ...(direct.error ? [el('p', { className: 'error' }, direct.error)] : []),
  );
}

const heading = (text: string) => el('h1', {}, text);

// 軟體更新。節點只建一次、就地改內容，重畫頁面時焦點和查到的結果都不會掉
const AUTO = 'update.auto';
const current = el('span', {});
const result = el('span', { className: 'hint' });
const found = el('span', {});
const failed = el('p', { className: 'error', hidden: true, attrs: { role: 'alert' } });
const checkButton = button('檢查更新', () => void checkUpdate(true));
const page = button('打開下載頁', () => invoke('open_releases').catch((e) => showFailure(String(e))));
const installButton = button('下載並安裝…', () => void install(), 'main');
const foundRow = el('div', { className: 'item', hidden: true }, found, page, installButton);
let checking = false;
let latest = '';
let askedByUser = false;

/** 側邊欄「設定」上的標記。關掉自動檢查後，只留自己按出來的結果 */
function mark() {
  $('update-mark').hidden = !latest || (!askedByUser && localStorage.getItem(AUTO) === 'off');
}

async function install() {
  const text = '下載完成並通過簽章驗證後，TailRemote 會關閉並安裝新版，Windows 會要求系統管理員權限。開著的遠端畫面、檔案傳輸和終端機，以及別人連進這台電腦的連線，都會中斷。';
  if (!(await ask(`要更新到 ${latest} 嗎？`, text, '更新'))) return;
  checkButton.disabled = installButton.disabled = true;
  showFailure('');
  result.textContent = '下載中，完成後自動安裝…';
  try {
    await invoke('install_update');
  } catch (e) {
    showFailure(String(e));
  } finally {
    checkButton.disabled = installButton.disabled = false;
    result.textContent = '';
  }
}

function showFailure(text: string) {
  failed.textContent = text;
  failed.hidden = !text;
}

/** 啟動時的檢查失敗就安靜略過，自己按的才顯示原因 */
async function checkUpdate(manual: boolean) {
  if (checking || installButton.disabled) return;
  checking = true;
  checkButton.disabled = true;
  if (manual) {
    showFailure('');
    result.textContent = '檢查中…';
  }
  try {
    const newer = await invoke<{ version: string; installable: boolean } | null>('check_update');
    latest = newer?.version ?? '';
    askedByUser = manual;
    mark();
    found.textContent = latest ? `有新版 ${latest}` : '';
    foundRow.hidden = !latest;
    installButton.hidden = !newer?.installable;
    page.className = newer?.installable ? 'btn' : 'btn main';
    result.textContent = latest ? '' : '沒有更新的版本';
  } catch (e) {
    if (manual) {
      result.textContent = '';
      showFailure(`無法檢查更新：${e}`);
    }
  } finally {
    checking = false;
    checkButton.disabled = false;
  }
}

export const setVersion = (version: string) => (current.textContent = `目前版本 ${version}`);
export function checkUpdateOnStart() {
  if (localStorage.getItem(AUTO) !== 'off') void checkUpdate(false);
}

const updates = section(
  '軟體更新',
  [
    el('div', { className: 'item' }, el('span', {}, current, result), checkButton),
    foundRow,
    toggle('啟動時自動檢查', '', localStorage.getItem(AUTO) !== 'off', (on) => {
      localStorage.setItem(AUTO, on ? 'on' : 'off');
      mark();
    }),
  ],
  '向 GitHub 查詢最新版本，不會自動下載或安裝。',
  failed,
);

const renderSettings = (s: Status) => [...hostSettings(s), updates];

function hostSettings(s: Status) {
  if (!s.installed) return [heading('設定'), section('', [row('這個版本沒有附被控元件', '請用 Windows 安裝版。')])];
  if (!s.enabled) return [heading('設定'), section('', [row('尚未允許被控', '到「本機」頁設定密碼並開啟後，才能調整。')])];
  // 主開關放最上面；取消確認時重畫，開關才會回到開的狀態
  const power = section('', [toggle('允許被控', '開機後自動啟動', true, () => { off(); void refresh(true); })]);
  if (!s.host) return [heading('設定'), power];
  const { direct } = s.host;
  return [
    heading('設定'),
    power,
    password(direct),
    section(
      '網路',
      [
        toggle('IP 直連（HTTPS）', '讓其他電腦用 IP 位址連進這台', direct.enabled, (on) => void apply({ enabled: on }, '已更新')),
        direct.enabled && direct.fingerprint ? copyable(direct.fingerprint, '憑證指紋，第一次從區網連進來時核對') : null,
      ],
    ),
    network(direct),
    section('權限', [
      toggle('傳輸檔案', '', direct.allowFiles, (on) => void apply({ allowFiles: on }, '已更新')),
      toggle('終端機與指令', direct.hasPassword ? '' : '要先設定密碼', direct.allowTerminal, (on) => void apply({ allowTerminal: on }, '已更新'), !direct.hasPassword),
    ]),
    ...(direct.hasPassword ? [agent(direct)] : []),
  ];
}

function renderMachine(s: Status) {
  if (!s.installed) return [heading('本機'), section('', [row('這個版本沒有附被控元件', '請用 Windows 安裝版。')])];
  if (!s.enabled)
    return [
      heading('本機'),
      el('section', {}, el('h2', {}, '讓別人連進這台電腦'), el('p', { className: 'hint' }, '設一組密碼就能開啟。開啟後用 IP 直接連線，開機自動啟動。'), passwordForm('設定密碼並開啟', (value) => void start(value))),
    ];
  if (!s.host) return [heading('本機'), section('', [row('被控已開啟', '正在等服務回應')])];
  const { url, connections, direct } = s.host;
  const addresses = [url, ...(direct.enabled ? (direct.addresses ?? []).map((a) => a.url) : [])].filter(Boolean);
  return [
    heading('本機'),
    section(
      '位址',
      addresses.length ? addresses.map((a) => copyable(a)) : [row('沒有可用的位址', '到「設定」頁打開「IP 直連」')],
      '在其他電腦新增主機時輸入。',
      ...(direct.error ? [el('p', { className: 'error' }, direct.error)] : []),
    ),
    section('連線', [row('遠端畫面', `目前 ${connections} 個`, ...(connections ? [button('中斷所有連線', () => void run(() => invoke('machine_disconnect'), '已中斷'), 'danger')] : []))]),
  ];
}

let shown = '';
async function refresh(force = false) {
  if (busy) return;
  const status = await invoke<Status>('machine_status').catch((e) => (say(String(e)), null));
  if (!status) return;
  const next = JSON.stringify([settings, status]);
  // 內容沒變、或密碼打到一半就不重畫，打的字才不會被清掉
  const typing = [...$('machine-content').querySelectorAll<HTMLInputElement>('input[type="password"]')].some((i) => i.value || i === document.activeElement);
  if (!force && (next === shown || typing)) return;
  shown = next;
  $('machine-content').replaceChildren(...(settings ? renderSettings : renderMachine)(status));
  if (status.error) say(status.error);
}

export const showMachine = (page: 'machine' | 'settings') => {
  // 先清掉另一頁的內容，免得等服務回應時看到錯的
  if (settings !== (page === 'settings')) $('machine-content').replaceChildren();
  settings = page === 'settings';
  void refresh(true);
};
// 頁面沒顯示時不問服務
setInterval(() => {
  if ($('machine-content').offsetParent) void refresh();
}, 3000);
