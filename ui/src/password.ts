// 沒有存密碼時的詢問視窗。只能把回答交給程式。
import { invoke } from '@tauri-apps/api/core';
import { $, attempt } from './dom';

const password = $<HTMLInputElement>('password');
const connect = $<HTMLButtonElement>('connect');
const params = new URLSearchParams(location.hash.slice(1));
const name = params.get('name') || '遠端主機';
$('title').textContent = `輸入「${name}」的密碼`;
$('keep').textContent = `記住密碼（存在${navigator.userAgent.includes('Mac') ? ' macOS 鑰匙圈' : ' Windows 認證管理員'}）`;

let busy = false;
function update() {
  connect.disabled = busy || !password.value;
  connect.textContent = busy ? '連線中…' : '連線';
  password.readOnly = busy;
}
function fail(text: string) {
  busy = false;
  update();
  $('error').textContent = text;
  $('error').hidden = !text;
  password.setAttribute('aria-invalid', String(!!text));
  password.select();
}

const answer = (value: string | null) => invoke('password_answer', { password: value, remember: $<HTMLInputElement>('remember').checked });

password.oninput = () => {
  $('error').hidden = true;
  password.removeAttribute('aria-invalid');
  update();
};
$('form').onsubmit = async (e) => {
  e.preventDefault();
  if (connect.disabled) return;
  busy = true;
  update();
  const failed = await attempt(() => answer(password.value));
  if (failed) fail(failed);
};
$('cancel').onclick = () => void answer(null);
window.addEventListener('keydown', (e) => {
  if (e.key === 'Escape' && !e.isComposing) void answer(null);
});
window.addEventListener('contextmenu', (e) => {
  if (!(e.target instanceof HTMLInputElement)) e.preventDefault();
});

if (params.has('insecure')) $('lead').textContent = '這條連線沒有加密（http）。只能輸入官方版的 6 碼存取碼，密碼不會送出。';
if (params.has('rejected')) {
  $('error').textContent = '主機沒有接受存好的密碼。';
  $('error').hidden = false;
}
Object.assign(window, { passwordFailed: fail });
password.focus();
