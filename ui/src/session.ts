// 遠端視窗連上主機之前的畫面。連上之後整頁會換成主機自己的網頁，這一頁不會再出現。
const $ = (id: string) => document.getElementById(id)!;
const name = new URLSearchParams(location.hash.slice(1)).get('name') || '遠端主機';
$('title').textContent = `正在連線到「${name}」`;
$('retry').onclick = () => location.reload();

const TEXT = {
  offline: () => [`連不上「${name}」`, '確認遠端電腦已開機、TailRemote 正在執行，而且兩台都連得上網路。'],
  trust: () => [`要信任「${name}」的憑證嗎？`, '第一次連到這台主機。請和主機上顯示的憑證指紋核對，完全相同才信任。'],
  changed: () => [
    `「${name}」的憑證和上次不同`,
    '可能有人在中間攔截。確定是主機重新安裝過的話，在主機設定裡關掉再打開「接受自簽憑證」。',
  ],
  cert: (canAccept: boolean) => [
    `無法確認「${name}」的身分`,
    canAccept
      ? '這台主機的憑證無法驗證。如果它是你的，可以在主機列表的設定裡打開「接受自簽憑證」，再試一次。'
      : '這台主機的憑證無法驗證，所以沒有連線。請確認主機的憑證。',
  ],
};

Object.assign(window, {
  connectFailed(reason: keyof typeof TEXT, canAccept: boolean, print: string) {
    const [title, text] = (TEXT[reason] ?? TEXT.offline)(canAccept);
    $('title').textContent = title;
    $('text').textContent = text;
    $('busy').toggleAttribute('hidden', true);
    $('failed').removeAttribute('hidden');
    if (reason !== 'trust') {
      $('retry').hidden = false;
      $('retry').focus();
      return;
    }
    // 不設預設按鈕，要看過指紋才按得下去
    $('print').textContent = print.replace(/.{4}(?=.)/g, '$& ');
    for (const id of ['print', 'cancel', 'trust']) $(id).hidden = false;
    // 改查詢參數會重新導覽，由程式接手
    $('trust').onclick = () => (location.search = `?trust=${print}`);
    $('cancel').onclick = () => (location.search = '?cancel');
    window.addEventListener('keydown', (e) => e.key === 'Escape' && $('cancel').click());
  },
});
export {};
