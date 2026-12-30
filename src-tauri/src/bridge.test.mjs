// node --test src-tauri/src/bridge.test.mjs
// 用假的 DOM 跑 bridge.js，檢查登入表單的狀態判斷和代填。
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';

const source = readFileSync(new URL('./bridge.js', import.meta.url), 'utf8');

function page(type = 'password') {
  const classes = new Set();
  const cell = { type, value: '', shown: true, getClientRects: () => (cell.shown ? [1] : []), dispatchEvent: () => classes.delete('invalid') };
  const form = {
    hidden: false,
    submits: 0,
    classList: { contains: (c) => classes.has(c) },
    querySelector: () => cell,
    requestSubmit: () => (form.submits++, classes.add('pending')),
  };
  const timers = [];
  const window = { addEventListener() {} };
  window.top = window;
  vm.runInNewContext(source, {
    window,
    document: { getElementById: () => form, querySelector: () => cell },
    InputEvent: class {},
    setInterval: (run) => timers.push(run),
    clearInterval: () => {},
  });
  return { trc: window.__trc, form, cell, classes, tick: () => timers.forEach((run) => run()) };
}

test('登入表單的狀態', () => {
  const { trc, form, cell, classes } = page();
  assert.equal(trc.authState(), 'form');
  classes.add('invalid');
  assert.equal(trc.authState(), 'wrong');
  classes.add('pending');
  assert.equal(trc.authState(), 'pending');
  cell.shown = false;
  assert.equal(trc.authState(), 'none');
  cell.shown = true;
  form.hidden = true;
  assert.equal(trc.authState(), 'none');
});

test('打錯可以重打，送出中不重複送', () => {
  const { trc, form, cell, classes } = page();
  trc.submit('一');
  trc.submit('二');
  assert.equal(form.submits, 1);
  classes.delete('pending');
  classes.add('invalid');
  trc.submit('三');
  assert.equal(form.submits, 2);
  assert.equal(cell.value, '三');
});

test('不需要登入時什麼都不填', () => {
  const { trc, form, cell } = page();
  form.hidden = true;
  trc.submit('x');
  assert.equal(cell.value, '');
  assert.equal(form.submits, 0);
});

test('存好的碼只自動填一次', () => {
  const { trc, form, cell, classes, tick } = page();
  trc.fill('abc');
  tick();
  classes.delete('pending');
  cell.value = '';
  tick();
  assert.equal(form.submits, 1);
});

test('存好的密碼被拒絕後不再自動送', () => {
  const { trc, form, cell, classes, tick } = page();
  trc.fill('old');
  tick();
  classes.delete('pending');
  classes.add('invalid');
  cell.value = '';
  tick();
  tick();
  assert.equal(form.submits, 1);
  assert.equal(trc.authState(), 'wrong');
});

test('官方版的六格表單自己送出', () => {
  const { trc, form, cell } = page('text');
  trc.submit('123456');
  assert.equal(cell.value, '123456');
  assert.equal(form.submits, 0);
});
