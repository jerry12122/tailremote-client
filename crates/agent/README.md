# tailremoted：沒有控制端介面的 Linux 受控端

用 TailRemote Client 或 `trc` 連進來傳檔案、開終端機；RK3588 另外可以看畫面、操作鍵鼠。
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

## RK3588 畫面

    sudo ./rk/install-rk.sh <帳號>

會在機器上編譯 `rk_vsync_enc`，需要 MediaMTX、ffmpeg、g++ 和 libdrm / librga / librockchip-mpp 的開發套件。
影像服務以 root 執行（讀 DRM 畫面需要），受控端本身仍是 `<帳號>`。
遠端能操作鍵鼠，所以桌面（Weston 等）不要用 root 跑。

舊版 `rk-remote`（6080 / 6081，沒有認證）要先停掉，埠號和 MediaMTX 會衝突。

影像走 UDP/TCP 8189，由 MediaMTX 監聽所有介面，`--listen` 管不到它。
