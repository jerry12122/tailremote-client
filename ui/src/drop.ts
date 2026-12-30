// 從檔案總管或 Finder 拖進來的檔案。用系統的拖放事件，才拿得到路徑，不必先把整個檔案讀進畫面。
import { listen } from '@tauri-apps/api/event';

interface Drag {
  paths?: string[];
  position: { x: number; y: number };
}

export const mac = navigator.userAgent.includes('Mac');
/** 一個 CSS 像素等於幾個視窗像素：Windows 用實體像素，macOS 用邏輯像素，兩邊都含畫面縮放。 */
const macZoom = () => (outerWidth && innerWidth ? outerWidth / innerWidth : 1);
export const cssPixel = () => (mac ? macZoom() : devicePixelRatio);

/** `over` 收到滑鼠下面的東西，拖出去時是 null。 */
export function onFiles(label: string, over: (at: Element | null) => void, drop: (at: Element | null, paths: string[]) => void) {
  const target = { kind: 'Webview', label } as const;
  const under = ({ position: { x, y } }: Drag) => {
    return document.elementFromPoint(x / cssPixel(), y / cssPixel());
  };
  const move = (e: { payload: Drag }) => over(under(e.payload));
  return Promise.all([
    listen<Drag>('tauri://drag-enter', move, { target }),
    listen<Drag>('tauri://drag-over', move, { target }),
    listen('tauri://drag-leave', () => over(null), { target }),
    listen<Drag>(
      'tauri://drag-drop',
      (e) => {
        over(null);
        if (e.payload.paths?.length) drop(under(e.payload), e.payload.paths);
      },
      { target },
    ),
  ]);
}
