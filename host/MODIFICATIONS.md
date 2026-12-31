# 與上游 TailRemote 的差異

上游版本見 `UPSTREAM`。本目錄在 2026 年 12 月修改，授權沿用 AGPL-3.0。

- 自訂密碼（PBKDF2-SHA256），登入後發隨機工作階段 Cookie；Tailscale 模式在設了密碼後也要登入。
- 密碼／直連碼嘗試除了每個來源 5 次，另有所有來源合計每分鐘 60 次的上限（同 `crates/agent`）。
- 區網直連改用 HTTPS（自簽憑證，TLS 1.2）。
- 新增遠端 API：列目錄、讀寫檔案、執行指令、終端機（ConPTY），一律用登入使用者的身分。
- 官方自動更新來源停用。
- 檔案上傳多了 `X-Destination: home`（登入使用者的家目錄），網頁拖放沒指到資料夾時的預設落點改成它；同名的檔案或資料夾一律另取新名稱。
- Linux 主機：上傳回應的 `path` 補上子資料夾並解碼（原版貼資料夾會放不進剪貼簿）。
- 網頁：貼上資料夾會保留目錄結構上傳（原版只貼得了單一檔案），失敗時指出是哪個檔案。
- Linux 主機：設了 `TAILREMOTE_BIND`（前面有代理）時，`up --direct` 沿用設定檔的 `directNetwork.token`，不另外產生，也不印到畫面上。
- Linux 主機：新增 `linux/tailremote-session.sh`，跟著作用中的桌面工作階段切換上游主機與 kms 主機。
- Linux 主機：`-DTAILREMOTE_MPP=ON` 讓上游主機也用 Rockchip MPP 編碼（共用 `linux/kms/encoder_mpp.c`）；RGA 讀不了的 DMA-BUF（非 linear、有偏移、上下顛倒）改走共享記憶體擷取。
- 併進 TailRemote Client：新增 `--background`（不顯示自己的系統匣圖示）、`--enable`、`--disable`；agent 專用權杖；`/api/disconnect`。產品安裝檔由 `src-tauri/installer/` 打包，這裡原本的安裝程式不再使用。
- Windows、Linux 主機：多台裝置可同時看和操作（原版只留最後連上的那台），最多 8 條連線，滿了回 429 `session-limit`；有別台在時畫出主機游標、拒絕自動改解析度；網頁顯示其他裝置數。KMS 主機的按鍵改成每個連線各記各的。

## 跟上游同步

在另一個資料夾取得上游，只把新的變更套進來：

```sh
git -C <上游> diff <UPSTREAM 裡的版本>..<新版本> > upstream.patch
git apply --3way --directory=host upstream.patch   # 在本專案根目錄執行
```

套用後更新 `UPSTREAM`，重新編譯並跑 `ctest`。新功能多半在新檔案（`HostCredentials.*`、`RemoteRoutes.cpp`、`tls_server.c`），衝突主要會出現在 `Host.cpp`、`HostAuth.cpp`、`TailHTTP.cpp` 和 `web/`。
