// 遠端視窗連上主機之前的畫面。連上之後整頁會換成主機自己的網頁，這一頁不會再出現。
const $ = (id: string) => document.getElementById(id)!;
const name = new URLSearchParams(location.hash.slice(1)).get('name') || '遠端主機';
$('title').textContent = `正在連線到「${name}」`;
$('retry').onclick = () => location.reload();

const TEXT = {
  offline: () => [`連不上「${name}」`, '確認遠端電腦已開機、TailRemote 正在執行，而且兩台都連得上網路。'],
  cert: (canAccept: boolean) => [
    `無法確認「${name}」的身分`,
    canAccept
      ? '這台主機的憑證無法驗證。如果它是你的，可以在主機列表的設定裡打開「接受自簽憑證」，再試一次。'
      : '這台主機的憑證無法驗證，所以沒有連線。請在 TailRemote 改用 Tailscale 發的憑證。',
  ],
};

Object.assign(window, {
  connectFailed(reason: keyof typeof TEXT, canAccept: boolean) {
    const [title, text] = (TEXT[reason] ?? TEXT.offline)(canAccept);
    $('title').textContent = title;
    $('text').textContent = text;
    $('busy').toggleAttribute('hidden', true);
    $('failed').removeAttribute('hidden');
    $('retry').hidden = false;
    $('retry').focus();
  },
});
export {};
