export type Health = 'checking' | 'online' | 'offline' | 'badCert';

export interface Host {
  id: string;
  name: string;
  /** 沒改名時的名字 */
  originalName: string;
  url: string;
  detail: string;
  manual: boolean;
  capture: boolean;
  allowInvalidCert: boolean;
  hasCredential: boolean;
  ownWindow: boolean;
  health: Health;
}

export interface Tab {
  label: string;
  id: string;
  name: string;
  status: 'connecting' | 'ready' | 'failed';
}

/** 開著的主機：分頁照順序排，windows 是開在獨立視窗裡的 */
export interface Layout {
  tabs: Tab[];
  active: string | null;
  windows: string[];
}

export interface Summary {
  running: number;
  failed: number;
  sent: number;
  total: number;
}

export interface Job {
  id: number;
  receive: boolean;
  host: string;
  title: string;
  to: string;
  state: 'waiting' | 'preparing' | 'active' | 'done' | 'failed' | 'canceled';
  sent: number;
  total: number;
  files: [number, number];
  left: number | null;
  current: string;
  message: string;
}

export interface Snapshot {
  hosts: Host[];
  tailnet: { state: 'loading' | 'ok' | 'missing' | 'notRunning' | 'failed'; detail?: string };
  platform: string;
  captureReady: boolean;
}
