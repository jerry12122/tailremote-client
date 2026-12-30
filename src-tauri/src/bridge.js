// 在遠端網頁載入前執行。只做四件事：把攔截到的按鍵變成 DOM 事件、顯示切換提示、代填存取碼（含回報登入表單狀態）、不讓游標消失。
// 這裡沒有任何可以呼叫桌面程式的介面。
(() => {
  'use strict';
  if (window.top !== window || window.__trc) return;

  // 每個網址本來各有一個隨機代號，同一台主機用兩個位址連時，主機會以為是兩台裝置而切掉先連的。
  // 統一用這台電腦的代號，主機就會讓它們並存。別的裝置連進來時，照樣由主機決定。
  try {
    localStorage.setItem('tailremote.clientId', '__DEVICE_ID__');
  } catch {}

  // 主機說遠端游標藏起來了（機台的全螢幕程式常這樣），或畫在影像裡（實際上不一定有），
  // 網頁就會藏掉本機游標，變成兩邊都看不到。寧可多一個箭頭。
  try {
    const css = new CSSStyleSheet();
    css.replaceSync('#stage.cursor-embedded, #stage[style*="cursor: none"] { cursor: default !important }');
    document.adoptedStyleSheets = [...document.adoptedStyleSheets, css];
  } catch {}

  const SHIFT = 1, CTRL = 2, ALT = 4, META = 8;
  const BITS = { Shift: SHIFT, Control: CTRL, Alt: ALT, Meta: META };
  const held = new Map(); // code → 修飾鍵位元；只記攔截來的修飾鍵
  let caps = false;
  let toastBox, toastTimer;

  const PLAIN = {
    Minus: '-_', Equal: '=+', BracketLeft: '[{', BracketRight: ']}', Backslash: '\\|', Semicolon: ';:',
    Quote: '\'"', Backquote: '`~', Comma: ',<', Period: '.>', Slash: '/?', IntlBackslash: '\\|', Space: '  ',
    NumpadAdd: '++', NumpadSubtract: '--', NumpadMultiply: '**', NumpadDivide: '//', NumpadDecimal: '..', NumpadEqual: '==',
  };
  const NAMED = { NumpadEnter: 'Enter', Lang1: 'KanaMode', Lang2: 'Eisu' };
  const KEYCODE = {
    Backspace: 8, Tab: 9, Enter: 13, NumpadEnter: 13, Pause: 19, Escape: 27, Space: 32, PageUp: 33, PageDown: 34, End: 35,
    Home: 36, ArrowLeft: 37, ArrowUp: 38, ArrowRight: 39, ArrowDown: 40, PrintScreen: 44, Insert: 45, Delete: 46,
    MetaLeft: 91, MetaRight: 92, ContextMenu: 93, NumpadMultiply: 106, NumpadAdd: 107, NumpadSubtract: 109,
    NumpadDecimal: 110, NumpadDivide: 111, Semicolon: 186, Equal: 187, Comma: 188, Minus: 189, Period: 190, Slash: 191,
    Backquote: 192, BracketLeft: 219, Backslash: 220, BracketRight: 221, Quote: 222, IntlBackslash: 226,
  };
  const modifier = (code) => /^(Shift|Control|Alt|Meta)(Left|Right)$/.exec(code);

  function describe(code, shift) {
    let m;
    if ((m = modifier(code))) return { key: m[1], keyCode: KEYCODE[code] || { Shift: 16, Control: 17, Alt: 18 }[m[1]] };
    if ((m = /^Key([A-Z])$/.exec(code))) {
      return { key: shift !== caps ? m[1] : m[1].toLowerCase(), keyCode: m[1].charCodeAt(0) };
    }
    if ((m = /^Digit(\d)$/.exec(code))) return { key: shift ? ')!@#$%^&*('[m[1]] : m[1], keyCode: 48 + +m[1] };
    if ((m = /^Numpad(\d)$/.exec(code))) return { key: m[1], keyCode: 96 + +m[1] };
    if ((m = /^F(\d+)$/.exec(code))) return { key: code, keyCode: 111 + +m[1] };
    return { key: PLAIN[code] ? PLAIN[code][shift ? 1 : 0] : NAMED[code] || code, keyCode: KEYCODE[code] || 0 };
  }

  function press([code, down, repeat, mods]) {
    const m = modifier(code);
    if (m) down ? held.set(code, BITS[m[1]]) : held.delete(code);
    const { key, keyCode } = describe(code, !!(mods & SHIFT));
    const event = new KeyboardEvent(down ? 'keydown' : 'keyup', {
      key, code, keyCode, which: keyCode, repeat: !!repeat,
      location: /Left$/.test(code) && m ? 1 : /Right$/.test(code) && m ? 2 : /^Numpad/.test(code) ? 3 : 0,
      shiftKey: !!(mods & SHIFT), ctrlKey: !!(mods & CTRL), altKey: !!(mods & ALT), metaKey: !!(mods & META),
      modifierCapsLock: caps, bubbles: true, cancelable: true, composed: true, view: window,
    });
    (document.activeElement || document.body || document).dispatchEvent(event);
  }

  // 攔截來的 Alt、Win 不在瀏覽器自己的狀態裡，所以 Alt+滑鼠拖曳這類事件要補上旗標
  function patch(event) {
    if (!event.isTrusted) return;
    if (event.getModifierState) caps = event.getModifierState('CapsLock');
    if (!held.size) return;
    let bits = 0;
    for (const b of held.values()) bits |= b;
    for (const [bit, name] of [[SHIFT, 'shiftKey'], [CTRL, 'ctrlKey'], [ALT, 'altKey'], [META, 'metaKey']]) {
      if (bits & bit) Object.defineProperty(event, name, { value: true, configurable: true });
    }
  }
  for (const type of ['pointerdown', 'pointerup', 'pointermove', 'mousedown', 'mouseup', 'mousemove', 'click', 'wheel', 'keydown', 'keyup']) {
    window.addEventListener(type, patch, { capture: true, passive: true });
  }

  // 提示放在上方中間，不擋滑鼠，兩秒後自己消失
  function toast(text) {
    const still = matchMedia('(prefers-reduced-motion: reduce)').matches;
    if (!toastBox) {
      toastBox = document.createElement('div');
      Object.assign(toastBox.style, {
        position: 'fixed', top: '20px', left: '50%', transform: 'translateX(-50%)', zIndex: '2147483647',
        boxSizing: 'border-box', maxWidth: 'calc(100vw - 40px)', padding: '9px 16px', borderRadius: '18px',
        background: 'rgba(44,44,46,.96)', color: 'rgba(255,255,255,.94)', textAlign: 'center',
        boxShadow: '0 0 0 1px rgba(255,255,255,.14), 0 8px 28px rgba(0,0,0,.45)', pointerEvents: 'none',
        font: '500 13px/18px -apple-system,"Segoe UI Variable Text","Segoe UI","PingFang TC","Microsoft JhengHei UI",system-ui,sans-serif',
      });
      toastBox.setAttribute('role', 'status');
    }
    toastBox.style.transition = still ? 'none' : 'opacity .2s';
    // 全螢幕時只有全螢幕元素裡面的東西看得到
    (document.fullscreenElement || document.documentElement).append(toastBox);
    toastBox.textContent = text;
    toastBox.style.opacity = '1';
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => {
      toastBox.style.opacity = '0';
      toastTimer = setTimeout(() => toastBox.remove(), 250);
    }, 2000);
  }

  // 登入表單現在的樣子：none 沒有要登入、form 等人輸入、pending 送出中、wrong 主機不接受
  function authState() {
    const form = document.getElementById('authForm');
    const cell = form && !form.hidden && form.querySelector('#authToken');
    if (!cell || !cell.getClientRects().length) return 'none';
    if (form.classList.contains('pending')) return 'pending';
    return form.classList.contains('invalid') ? 'wrong' : 'form';
  }

  // 使用者每按一次「連線」才會呼叫一次，這裡不重試
  function submit(code) {
    const state = authState();
    if (state === 'none' || state === 'pending') return;
    const form = document.getElementById('authForm');
    const cell = form.querySelector('#authToken');
    cell.value = code;
    cell.dispatchEvent(new InputEvent('input', { bubbles: true, data: code }));
    // 修改版主機是單一密碼欄位，要自己送出；原版的六格表單輸入完會自己送
    if (cell.type === 'password') form.requestSubmit();
  }

  let filled = false;
  // 每次載入只填一次。碼不對就留給使用者自己處理，免得重複嘗試被主機鎖住。
  function fill(code) {
    const deadline = Date.now() + 20000;
    const timer = setInterval(() => {
      const state = authState();
      if (filled || Date.now() > deadline || state === 'wrong') return clearInterval(timer);
      if (state !== 'form' || document.querySelector('#authForm #authToken').value) return;
      filled = true;
      clearInterval(timer);
      submit(code);
    }, 150);
  }

  Object.defineProperty(window, '__trc', {
    value: Object.freeze({
      keys: (list) => list.forEach(press),
      locked: (on) => toast(on ? '已鎖定系統熱鍵' : '系統熱鍵已釋放，再連按兩下重新鎖定'),
      saved: (ok) => toast(ok ? '已儲存到「下載項目」' : '沒有下載成功'),
      fill,
      submit,
      authState,
    }),
  });
})();
