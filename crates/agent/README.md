# tailremoted：沒有控制端介面的 Linux 受控端

用 TailRemote Client 或 `trc` 連進來傳檔案、開終端機；另外可以裝遠端畫面（看畫面、操作鍵鼠）。
走 HTTPS（自簽憑證），預設埠 7444。

## 建置

需要 Docker。在 repo 根目錄：

    sh crates/agent/build.sh      # 產出 dist/tailremoted-linux/

## 安裝

把 `dist/tailremoted-linux/` 整個資料夾複製到目標機器：

    sudo ./install.sh <帳號>                      # 監聽所有介面
    sudo ./install.sh <帳號> -- --listen eth0     # 只監聽指定介面，可重複
    sudo ./install.sh --uninstall

其他參數：`--port`、`--no-files`、`--no-terminal`。
後兩個只是關掉功能，不是隔離：能寫檔就能改 `~/.bashrc`，開了畫面也能在桌面打字。
密碼就等於 `<帳號>` 的 shell 權限，不要用 root。

在客戶端新增主機時填 IP，再到主機設定打開「接受自簽憑證」、存密碼。
第一次連線時核對安裝最後印出的憑證指紋。

    sudo -u <帳號> tailremoted set-password      # 改密碼
    sudo -u <帳號> tailremoted token             # agent 專用權杖，--revoke 撤銷

## 遠端畫面

    sudo ./install-screen.sh <帳號>                     # 取代 install.sh
    sudo ./install-screen.sh <帳號> --listen eth0       # serve 的參數直接接在後面
    sudo ./install.sh --uninstall                       # 畫面一起移除

會在機器上編譯 `host/` 裡的兩個畫面主機：kms（DRM 擷取 + uinput 輸入）和上游主機（portal / PipeWire）。apt 系統自動裝依賴套件。
有 librockchip-mpp 和 librga 的開發套件（RK3588）就用硬體編碼，沒有則用 VA-API 或 x264。

裝好後 `tailremote-screen.service` 開機啟動，跟著作用中的桌面切換主機：

| 桌面 | 主機 |
|------|------|
| GNOME / KDE / Sway / Hyprland | `/opt/tailremote-kms/tailremote-portal`，以桌面使用者執行 |
| Weston / X11 / 登入畫面 | `/opt/tailremote-kms/tailremote`，以 root 執行（`HOME=/root`，收到的檔案放在那裡） |

GNOME / KDE 第一次連線時，螢幕分享的詢問視窗要在那台機器上按允許。
RK 的 `/dev/mpp_service`、`/dev/rga`、`/dev/dma_heap/*` 由 `70-tailremote-screen.rules` 開給目前登入桌面的使用者。
`.deb` / Arch 套件附的 `tailremote-host.service`（使用者服務）會跟它搶 7442，安裝時會全域 mask，解除安裝時 unmask。
主機只聽 127.0.0.1，對外一律經過 `tailremoted`（7444）的密碼認證；`--listen` 不管 WebRTC 媒體的 UDP。
遠端能操作鍵鼠，所以桌面（Weston 等）不要用 root 跑。

不經 logind 啟動的 Weston / Xorg，只認 root 和 `<帳號>` 的行程；用別的服務帳號跑就在下面的設定檔指定
`TAILREMOTE_COMPOSITOR_USER=<帳號>`。連到非 root 的桌面時，剪貼簿指令以該使用者執行。

`set-password`、`token`、`token --revoke` 之後，畫面服務幾秒內重開主機，已連上的畫面會中斷。
`tailremoted` 改過 `TAILREMOTED_DIR` 的話，下面的設定檔要寫同一個值。

直立面板之類的調整寫在 `/etc/default/tailremote-screen`，改完 `sudo systemctl restart tailremote-screen`：

    TAILREMOTE_ROTATE=270            # 畫面轉向：90 / 180 / 270
    TAILREMOTE_INPUT_ROTATE=ccw90    # 面板相對於畫面的方向：cw90 / ccw90 / 180
    TAILREMOTE_INPUT=touch           # 左鍵當手指點觸控螢幕

裝過舊版 MediaMTX 畫面服務（`tailremoted-video`）的機器，安裝時會自動移除。
更早的 `rk-remote`（6080 / 6081，沒有認證）要自己停掉。
