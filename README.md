<p align="center">
  <img src="src-tauri/icons/icon.png" alt="TailRemote Client 標誌" width="112">
</p>

<h1 align="center">TailRemote Client</h1>

<p align="center"><b>集中管理多台 TailRemote 主機的桌面控制端。多分頁與獨立視窗自由切換、原生系統快捷鍵攔截、內建檔案傳輸與指令列。</b></p>

<p align="center">
  <img alt="版本" src="https://img.shields.io/badge/%E7%89%88%E6%9C%AC-v0.5.0-1E6EF4">
  <img alt="平台" src="https://img.shields.io/badge/%E5%B9%B3%E5%8F%B0-Windows%20%7C%20macOS-6E7781">
  <a href="https://github.com/jerry12122/tailremote-client/actions/workflows/build.yml"><img alt="Build" src="https://github.com/jerry12122/tailremote-client/actions/workflows/build.yml/badge.svg"></a>
  <img alt="Tauri v2" src="https://img.shields.io/badge/Tauri-v2-24C8DB?logo=tauri&logoColor=white">
  <img alt="Rust" src="https://img.shields.io/badge/Rust-stable-DEA584?logo=rust&logoColor=white">
  <img alt="TypeScript" src="https://img.shields.io/badge/TypeScript-5-3178C6?logo=typescript&logoColor=white">
</p>

<p align="center">
  <a href="#-特性">特性</a> ·
  <a href="#-直接執行與系統需求">執行與需求</a> ·
  <a href="#-使用指南">使用指南</a> ·
  <a href="#-快捷鍵">快捷鍵</a> ·
  <a href="#-檔案傳輸與剪貼簿">檔案傳輸</a> ·
  <a href="#-指令列trc">指令列</a> ·
  <a href="#-從原始碼編譯">從原始碼編譯</a> ·
  <a href="#-速度體積與設計">效能與設計</a>
</p>

<p align="center">
  <img src="assets/demos/hero.svg" alt="TailRemote Client 主視窗示意：左側為 Tailscale 主機列表與即時狀態，右側為多分頁遠端桌面畫面與檔案傳輸入口。" width="820">
</p>

TailRemote Client 是一個以 **Tauri v2（Rust）＋ 系統原生 WebView** 打造的桌面控制端，介面採用 TypeScript 與 Tailwind CSS。左邊自動列出所有 Tailscale 主機與即時狀態，右邊以分頁集中管理多個遠端桌面，也能隨時將任一分頁拉成獨立視窗；並內建獨立的檔案傳輸視窗與 `trc` 指令列工具。

會自動記住登入狀態、存取碼（系統鑰匙圈）與每台主機的視窗位置，並將 `Win`、`Alt+Tab`、`Cmd+Tab` 等系統級快捷鍵精準送到遠端主機，不再誤觸本機。

> [!NOTE]
> **目前狀態（v0.5.0）**：Windows 版已編譯為單一執行檔，macOS 版已通過型別檢查。兩者皆尚未在實體電腦上完整跑過人工驗收，建議使用前先對照底部的 [驗收狀態](#-驗收狀態與規格備註) 確認。

## ✨ 特性

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="assets/demos/tabs-detach.svg" alt="動畫：在分頁與獨立視窗之間自由搬移遠端畫面，不斷線且各自記住視窗位置。">
      <br><b>多分頁與獨立視窗</b>：預設開成分頁集中管理；右鍵「移到新視窗」即可把整個遠端畫面搬出去，<b>完全不斷線</b>。每台主機各自記住獨立視窗位置、大小與多螢幕配置，也可隨時放回分頁。
    </td>
    <td width="50%" valign="top">
      <img src="assets/demos/hotkey-capture.svg" alt="動畫：焦點在遠端時自動攔截 Win、Alt+Tab 送到遠端，連按兩下右 Ctrl 立即釋放回本機。">
      <br><b>原生系統快捷鍵攔截</b>：焦點在遠端畫面時，將 <code>Win</code>、<code>Alt+Tab</code>、<code>Cmd+Tab</code> 直接送往遠端，單鍵判斷僅 <b>0.12 μs</b>。連按兩下右 <kbd>Ctrl</kbd>（macOS 為右 <kbd>⌘</kbd>）即可釋放；切換分頁或視窗時自動解除並放開所有按鍵，不卡鍵。
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="assets/demos/file-transfer.svg" alt="動畫：獨立傳輸檔案視窗支援拖放、選擇目標位置、即時進度與歷史下載管理。">
      <br><b>背景檔案傳輸視窗</b>：可傳送至遠端的「下載」「桌面」或「剪貼簿」，也支援直接將檔案拖到主機列表的任一主機上。即時顯示進度與剩餘時間，關掉視窗仍於背景續傳，並保留從遠端下載的紀錄。
    </td>
    <td width="50%" valign="top">
      <img src="assets/demos/cli.svg" alt="動畫：trc 指令列工具支援查詢主機清單、開啟遠端連線與傳送檔案。">
      <br><b>指令列工具 <code>trc</code></b>：支援 <code>list</code>（含 <code>--json</code>）、<code>open</code> 與 <code>send</code>。直接整合系統鑰匙圈與執行中的桌面程式，不經過 shell 直譯、不留密碼在指令紀錄裡。
    </td>
  </tr>
</table>

<sub>上方示意圖與動圖為簡化重繪之介面視覺，主機名稱與數據皆為示範資料。</sub>

還有這些細節：

- **Tailscale 自動探索＋手動主機**：自動列出 Tailscale 節點，也可手動新增區網 HTTP 位址；每 10 秒背景健檢，狀態同時以形狀與文字呈現（實心圓在線、空心圓離線、三角形憑證未驗證）。
- **自訂主機別名**：右鍵、按 <kbd>F2</kbd> 或於主機設定裡重新命名，Tailscale 與手動主機皆適用；重開與重新掃描後仍保留，清空即可還原原名。
- **多連線完美並存**：同時開啟多台主機互不影響；v0.5.0 起同一台主機用不同位址（如 Tailscale 名稱＋區網 IP）也能並存，同網址則自動切換至已開啟的分頁或視窗。
- **系統鑰匙圈儲存存取碼**：區網直連的 6 位存取碼存入 Windows 認證管理員或 macOS 鑰匙圈，不寫入明文檔案。
- **Apple HIG 介面與無障礙支援**：支援淺色、深色、提高對比、減少動態、Windows 高對比主題，畫面放大至 200% 依然完整可用；小字對比度皆達 4.5:1 以上。

## 📦 直接執行與系統需求

| 平台 | 執行方式 | 系統需求 | 權限與備註 |
|---|---|---|---|
| **Windows** | 解壓後執行 `TailRemoteClient.exe`（同目錄的 `trc.exe` 為指令列，用不到可刪） | Windows 11 內建 WebView2；多數 Windows 10 亦已內建（缺少時程式會跳出安裝引導） | 舊版主機清單、設定與視窗位置會自動沿用 |
| **macOS** | 透過 `build-macos.sh` 產出 `.app` / `.dmg`（`target/release/bundle/`）；`trc` 可放任意位置 | macOS 11.0 以上 | 首次使用請於「系統設定 > 隱私權與安全性 > 輔助使用」允許本程式，以啟用系統鍵攔截 |

> [!IMPORTANT]
> 目前產出的 Windows 執行檔尚未經過程式碼簽章，Windows SmartScreen 可能會跳出警告；若有疑慮，建議直接由下方 [從原始碼編譯](#-從原始碼編譯) 自行建置。

## 🚀 使用指南

- **連線與切換**：連按兩下主機，或選取後按 <kbd>Enter</kbd> 開啟分頁。同一台再次開啟會自動切換到既有的分頁或獨立視窗。
- **收起與調整列表**：點擊分頁列左側按鈕或按 <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>B</kbd> 收合；可拖曳中間分隔線調整寬度，視窗過窄時會自動收起。
- **分頁與獨立視窗互轉**：在分頁或主機上按右鍵選「移到新視窗」；要放回分頁時，在左側列表該主機按右鍵選「放回分頁」。下次開啟該主機時會記住上次的開啟方式。
- **主機設定與重新命名**：點擊該列右側的 `ⓘ` 或按右鍵開啟設定；選取主機按 <kbd>F2</kbd> 可直接重新命名。
- **多裝置同時連線限制**：TailRemote 主機（v2.3.0 起）同一時間只服務一台裝置，若從手機或其他電腦連入同一台主機，舊連線會被切斷並顯示連線中斷。

## 🔑 快捷鍵

### 遠端畫面內

| 按鍵 | 動作 |
|---|---|
| 連按兩下右 <kbd>Ctrl</kbd> | 釋放或重新鎖定系統快捷鍵（macOS 為連按兩下右 <kbd>⌘</kbd>，外接鍵盤的右 <kbd>Ctrl</kbd> 亦可） |
| <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>End</kbd> | 向遠端送出 `Ctrl+Alt+Del`（Windows 限制無法攔截本機 `Ctrl+Alt+Del`） |
| <kbd>Ctrl</kbd>+<kbd>V</kbd> / <kbd>⌘</kbd>+<kbd>V</kbd> | 維持系統原生貼上，讓遠端網頁完整接收剪貼簿的文字、圖片與檔案 |

### 主機列表與分頁列（macOS 將 <kbd>Ctrl</kbd> 換成 <kbd>⌘</kbd>）

> [!TIP]
> 焦點在遠端畫面時，下方快捷鍵會送往遠端；先連按兩下右 <kbd>Ctrl</kbd> 釋放鎖定，即可使用 <kbd>Ctrl</kbd>+<kbd>Tab</kbd> 切換分頁。

| 按鍵 | 動作 |
|---|---|
| <kbd>Ctrl</kbd>+<kbd>F</kbd> | 搜尋主機（<kbd>Esc</kbd> 清除，<kbd>↓</kbd> 移回清單） |
| <kbd>↑</kbd> / <kbd>↓</kbd> / <kbd>Home</kbd> / <kbd>End</kbd> | 選取主機 |
| <kbd>Enter</kbd> | 開啟選取的主機 |
| <kbd>F2</kbd> | 重新命名選取的主機 |
| <kbd>→</kbd> 再按 <kbd>Enter</kbd>（或 <kbd>Ctrl</kbd>+<kbd>I</kbd>） | 開啟選取主機的設定 |
| <kbd>Ctrl</kbd>+<kbd>N</kbd> | 手動新增主機 |
| <kbd>F5</kbd> 或 <kbd>Ctrl</kbd>+<kbd>R</kbd> | 立即重新檢查主機狀態 |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>B</kbd> | 顯示或隱藏主機列表（macOS 為 <kbd>Ctrl</kbd>+<kbd>⌘</kbd>+<kbd>S</kbd>） |
| <kbd>Ctrl</kbd>+<kbd>Tab</kbd> / <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Tab</kbd> | 切換上／下一個分頁 |
| <kbd>Ctrl</kbd>+<kbd>W</kbd> | 關閉目前分頁 |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>T</kbd> | 開啟傳輸檔案視窗 |
| <kbd>Ctrl</kbd>+<kbd>+</kbd> / <kbd>Ctrl</kbd>+<kbd>-</kbd> | 放大／縮小遠端畫面 |

## 📂 檔案傳輸與剪貼簿

### 傳輸檔案視窗

點擊右上角「傳輸檔案」或按 <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>T</kbd> 開啟：

- 選擇目標主機與遠端位置（**下載**、**桌面**或**剪貼簿**），按「加入檔案／資料夾」或直接拖曳檔案進視窗。
- 也可直接將檔案拖曳到左側列表的任一主機上，自動傳送到該主機的「下載」資料夾。
- 每一筆傳輸皆顯示即時進度與預估剩餘時間，支援取消與失敗重試；關閉傳輸視窗仍於背景繼續，結束主程式前若有未完成傳輸會先詢問。
- 從遠端下載回本機的檔案亦集中列於此處，點擊資料夾圖示即可在檔案總管中開啟位置。
- 若將檔案直接拖曳至**遠端畫面內**，則由 TailRemote 網頁端處理並存至滑鼠所在資料夾（不列於此視窗）。

> [!NOTE]
> **不支援瀏覽遠端資料夾**：TailRemote 主機 v2.5.1 未提供列舉資料夾與依路徑下載 API，因此無法提供雙欄式遠端檔案總管。若要取回遠端檔案，請在遠端複製該檔案後點擊出現的下載按鈕。

### 剪貼簿同步（TailRemote 主機內建）

- **文字雙向複製**：上限 2 MB（區網直連為 HTTP，瀏覽器安全限制下從遠端複製文字時需多點一次頁面上的「複製」）。
- **本機 → 遠端**：本機複製圖片或檔案後，於遠端畫面按 <kbd>Ctrl</kbd>+<kbd>V</kbd> 即可傳送。
- **遠端 → 本機**：在遠端複製檔案會跳出下載按鈕（不含資料夾）；遠端複製的圖片因主機端未送出內容，請先於遠端存檔再複製。

## ⌨️ 指令列（`trc`）

Windows 下將 `trc.exe` 與 `TailRemoteClient.exe` 放在同一資料夾即可使用（macOS 的 `trc` 會自動於「應用程式」資料夾尋找桌面程式）：

```powershell
.\trc list
.\trc list --json
.\trc open 家裡的電腦
.\trc send 家裡的電腦 報告.pdf 照片.jpg
.\trc send 家裡的電腦 報告.pdf --to clipboard
```

| 子指令 | 說明 |
|---|---|
| `trc list [--json]` | 列出主機清單與在線狀態；加 `--json` 方便腳本串接 |
| `trc open <主機>` | 依上次的方式（分頁或獨立視窗）開啟該主機；桌面程式已執行時會直接開在同一個實例裡 |
| `trc exec <主機> [--timeout 秒] -- <指令>` | 在遠端 PowerShell 執行指令，結束代碼跟著遠端（逾時為 124） |
| `trc ls <主機> [資料夾]` | 列出遠端資料夾 |
| `trc get <主機> <遠端檔> [本機] [--force]` | 取回檔案 |
| `trc put <主機> <本機檔> <遠端路徑> [--force]` | 上傳檔案到指定路徑 |
| `trc send <主機> <檔案...> [--to download\|desktop\|clipboard]` | 傳送檔案至遠端下載、桌面或直接放入遠端剪貼簿（不支援資料夾與 `*`，PowerShell 可用 `(Get-ChildItem *.pdf)`） |

- **主機比對**：可輸入自訂名稱（新舊名稱皆可）、Tailscale 名稱、IP 或完整網址；若有多台符合會列出清單請你挑選，不會自行猜測。名稱含空白請加雙引號，以 `-` 開頭時請先加 `--`。
- **結束代碼**：`0` 成功、`1` 執行失敗、`2` 指令語法錯誤。
- **安全性**：需存取碼的主機僅從系統鑰匙圈讀取，不提供密碼參數（避免留存於 shell history），錯誤亦不自動重試（防觸發主機端 1 分鐘錯 5 次鎖定）。所有主機名與檔名一律以純文字處理，不經 shell 直譯並濾除控制字元。

## 🖥️ 主機端（修改版）

`host/` 是 [TailRemote](https://github.com/LewisOrton/tailremote) 的修改版（起點版本見 `host/UPSTREAM`，改了什麼見 `host/MODIFICATIONS.md`），目前只驗證過 Windows 編譯。遠端檔案與終端機只有這個版本的主機支援。

安裝主機端後，在被控的電腦上設定（需在系統管理員終端機）：

```bat
tailremote direct password                 # 設定密碼（8 到 128 字元）
tailremote direct allow files on           # 開放遠端檔案
tailremote direct allow terminal on        # 開放終端機與 trc exec（必須先設密碼）
tailremote direct on                       # 需要區網直連時才開（HTTPS、自簽憑證）
```

區網直連時，控制端要勾選接受自簽憑證；第一次連線記下憑證指紋，之後指紋不同就拒絕。

## 📄 授權

AGPL-3.0-only，全文見 `LICENSE`。把修改版給別人使用（包含讓他們透過網路連上你的主機）時，要一併提供原始碼。

## 🔧 從原始碼編譯

### Windows

需安裝 [Rust](https://rustup.rs)（MSVC 工具鏈）與 Visual Studio Build Tools 的「使用 C++ 的桌面開發」：

```bat
build-windows.bat            # 產出 dist\TailRemoteClient.exe 與 dist\trc.exe
build-windows.bat installer  # 加建控制端 NSIS 安裝檔（不含 trc.exe）與主機端安裝檔（需 CMake、Python 3）
```

### macOS

需安裝 Rust 與 Xcode Command Line Tools：

```sh
sh build-macos.sh            # 產出 target/release/bundle/ 下的 .app 與 .dmg，及 target/release/trc
```

### 修改前端介面（UI）

`ui/dist/` 已內附預先編譯好的前端靜態檔；若有修改 `ui/src/`，請於 `ui/` 目錄重新建置：

```sh
cd ui
npm install
npm run build
```

> [.github/workflows/build.yml](.github/workflows/build.yml) 已設定 Windows（NSIS）與 macOS（`.app` / `.dmg`）雙平台自動建置流程。

### 專案架構（Workspace）

| 模組 | 職責 |
|---|---|
| `crates/core`（`trc-core`） | 平台無關核心邏輯：主機狀態、按鍵攔截判斷、分頁與視窗路由、多螢幕幾何計算、設定儲存 |
| `crates/net`（`trc-net`） | 主控台與 CLI 共用網路層：Tailscale 探索、主機健康檢查、檔案上傳、系統鑰匙圈存取碼 |
| `crates/cli`（`trc-cli`） | `trc` 指令列執行檔與安全整合測試 |
| `src-tauri`（`tailremote-client`） | Tauri v2 桌面主程式、多 WebView 工作區管理、Windows / macOS 原生鍵盤鉤子與系統選單 |
| `ui` | TypeScript + Tailwind CSS v4 前端介面（主機列表、分頁列、設定對話框、檔案傳輸視窗） |

## ⚡ 速度、體積與設計

在 4 核心 Linux 建置環境以同一套測試量測之 v0.1 與 v0.5 對照：

| 指標 | v0.1 | v0.5 |
|---|---|---|
| Windows 執行檔體積 | 5.91 MB + 0.16 MB DLL | **5.33 MB 單一檔案**（`trc.exe` 另為 1.96 MB） |
| 檢查 100 台主機（60 台無回應） | 8.0 秒 | **2.0 秒** |
| 檢查 200 台主機（全在線） | 0.20 秒 | **0.15 秒** |
| 100 台主機狀態更新至畫面 | 673 ms | **6 ms** |
| 300 台主機狀態更新至畫面 | 6,000 ms | **12 ms** |
| 單次按鍵攔截判斷耗時 | 0.12 μs | **0.12 μs**（規格上限 10 ms） |

- **資源最佳化**：主視窗、分頁與獨立視窗共用同一組瀏覽器程序；無遠端視窗時鍵盤執行緒完全休眠；列表不可見時暫停背景探測並釋放 WebView2 記憶體；健檢重用連線且僅增量更新異動列。
- **設計規範**：依 Apple Human Interface Guidelines 實作色彩、字型（macOS SF / Windows Segoe UI）、原生選單與無障礙對比；版面參考 MobaXterm 的側欄＋多分頁體驗，所有圖示與外觀皆獨立繪製。

## 🗂️ 資料存放位置

| 內容 | 路徑 |
|---|---|
| 主機清單與設定 | `~/.tailremote-client/hosts.json` |
| 視窗位置與大小 | `~/.tailremote-client/windows.json`（每台獨立視窗各自紀錄） |
| 本機裝置代號 | `~/.tailremote-client/device.json`（隨機識別碼，非密碼） |
| WebView 登入狀態 | `~/.tailremote-client/webview-data`（macOS 由系統管理） |
| WebView2 載入器 | `~/.tailremote-client/runtime`（僅預編譯 exe 使用，MSVC 自編版不需） |
| 存取碼 | Windows 認證管理員 / macOS 鑰匙圈（不寫入檔案） |

## 📋 驗收狀態與規格備註

<details>
<summary><b>點此展開：與 TailRemote v2.5.1 規格差異說明</b></summary>

- **Tailscale 模式無密碼**：7443 埠直接採 Tailscale 身分驗證；「記住密碼」對應區網直連的 6 位存取碼。
- **區網直連為 HTTP**：手動新增區網主機時請照 TailRemote 顯示的 HTTP 網址輸入。
- **原生貼上行為**：`Ctrl+V` / `Cmd+V` 不轉為合成按鍵，確保遠端網頁能接收剪貼簿內容。
- **系統保留鍵限制**：Windows 無法攔截 `Ctrl+Alt+Del`（以 `Ctrl+Alt+End` 替代）；`Win+L` 依系統限制多半仍會鎖定本機，本程式不會修改登錄檔。
- **節能探測**：最小化或收起主機列表時暫停輪詢，列表重新顯示即刻更新；Tailscale 標示為離線的裝置改為每 60 秒隨清單檢查一次。

</details>

<details>
<summary><b>點此展開：v0.5.0 驗收項目清單（已自動測試 vs 待實機確認）</b></summary>

| 規格項目 | 已測（製作環境） | 待實機確認（Windows / macOS） |
|---|---|---|
| 列表列出主機與 7443 狀態 | 解析、探測邏輯、畫面 | 讀取真實 Tailscale 清單 |
| 點擊開啟遠端、重開免重新登入 | 僅通過編譯 | 整項 |
| 分頁切換、關閉、側欄排版 | 畫面操作 | 遠端疊層對齊、切換不閃爍不跑位 |
| 分頁移到新視窗 / 放回分頁 | 分配規則 | 搬移不斷線、焦點正確 |
| 重新命名主機 | 存檔、重掃、搜尋、CLI、畫面 | 右鍵選單與視窗標題同步更新 |
| 同時開啟多組連線 | 真實 TailRemote 網頁與 WebRTC（模擬主機） | 整項 |
| 傳輸檔案視窗 | 畫面操作、假主機傳送測試 | 真實選檔、拖放、送到真實主機與下載進度 |
| 焦點隔離與切分頁不卡鍵 | 雙 TailRemote 網頁壓力切換 1,500 次 | 整項 |
| `Win` / `Alt+Tab` 攔截送遠端 | 真實網頁接收正確按鍵事件 | 本機無動作、遠端有反應 |
| 連按兩下右 `Ctrl` 釋放 | 判斷邏輯 | 整項 |
| macOS `Cmd+Tab` 等攔截 | 僅通過型別檢查 | 整項 |
| 記憶視窗位置與多螢幕還原 | 位置計算邏輯 | 整項 |
| 系統鑰匙圈存取碼 | 僅編譯；網頁自動填入已測 | 整項 |
| Windows 單一執行檔 / 安裝檔 | 單一 exe 已編譯完成 | 實機啟動與運行 |
| macOS `.app` / `.dmg` | 尚未產出 | 執行 `build-macos.sh` 驗證 |
| 剪貼簿與拖放檔案 | 瀏覽器實測 TailRemote 網頁 | 桌面端內實傳一次 |
| `trc list` / `open` / `send` | 假主機測試（含自簽憑證、登入與 2 GB 檔案） | 真實 Tailscale 清單、喚起視窗、鑰匙圈讀取 |

</details>

<details>
<summary><b>點此展開：自動化測試指令</b></summary>

```sh
cargo test --locked -p trc-core -p trc-net -p trc-cli
```

- `crates/cli/tests/cli.rs`：以包含引號、`&`、`$( )`、換行與終端機控制碼的惡意檔名實測 `trc`，確保零指令注入。
- `tests/`：Chrome 端對端測試腳本（用法見各檔開頭）：
  - `hub.mjs`：列表、分頁、傳輸視窗與連線畫面
  - `bridge.mjs`：搭配真實 TailRemote 網頁測試按鍵轉送
  - `tabs.mjs`：雙真實 TailRemote 網頁測試分頁切換
  - `coexist.mjs`：多連線並存測試

</details>

---

<p align="center"><sub>TailRemote Client · 多主機桌面控制端 · Tauri v2 + Rust</sub></p>
