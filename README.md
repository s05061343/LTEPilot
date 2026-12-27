# LTEPilot

以 Rust、Tauri 2 和 Vue 3 開發的 Huawei B525s-65a 桌面管理工具。直接連線至區網路由器，無需 PowerShell 代理或刷機。

[下載版本](https://github.com/s05061343/LTEPilot/releases) · [建置紀錄](https://github.com/s05061343/LTEPilot/actions)

## 連線及操作

1. 連上路由器所在網路，填入實際管理網址及帳密，例如 `http://192.168.7.1`。僅接受私有或回環 IPv4。預設 HTTP 沒有傳輸加密，請使用可信任的區網。
2. 登入後先與原廠頁面比對主頻、Cell ID、訊號值和網路模式。點選 RSRP、RSRQ、SINR 或 RSSI 可以切換曲線。4G+ 依 1011 狀態顯示，無法據此確定副載波。
3. 勾選 B1、B3、B7、B8、B28 或選取常用組合，確認遮罩再套用。例如 B1 + B3 + B7 為十六進位 45。這會寫入 LTE only（03），不保證特定 CA 配對。「全部 LTE」同樣維持 LTE only。
4. 掃描可能暫時中斷網際網路。開始前會在本機保存 NetworkMode、NetworkBand 及 LTEBand，結束、取消或發生錯誤時嘗試還原並回讀。若還原失敗，請重新登入相同網址，按「重試還原」。請勿同時用其他程式修改頻段。
5. 關閉視窗會保留在系統匣。從系統匣結束，或先中斷連線以清除本次記憶體內的登入資訊。設定保存在本機，SQLite 的 ltepilot.db 保存最近 30,000 筆樣本及未完成復原設定。歷史 CSV 依連線網址匯出，包含基地台資訊，分享前請檢查。

## 建置

安裝 Node.js 24、Rust stable 和 [Tauri 平台相依套件](https://v2.tauri.app/start/prerequisites/)。Windows 需要 WebView2。Linux 需要可顯示 AppIndicator 的桌面環境。

```sh
npm ci
npm test
npm run tauri dev
npm run tauri build
```

npm ci 會從 logo.svg 生成圖示。core/ 為獨立通訊模組，src-tauri/ 負責原生視窗、檔案和事件，src/ 提供操作介面。測試使用本機 HTTP 模擬裝置，未連線到真實 B525。不同電信韌體的登入協定、欄位或寫入權限可能不同。

主分支推送會建置測試包。手動執行 Desktop 工作流程會在全部平台成功後建立對應版本的 Release。正式簽章、公證和自動更新尚未啟用。

若 macOS 執行器長時間排隊，可在 Windows 與 Linux 三項工作均成功後，停止原本排隊的發布工作流程，手動執行 Resume desktop release。輸入原始 Desktop 手動執行編號，工作流程會核對來源、程式碼與建置狀態，以已驗證程式碼相同的目前主分支提交建立版本。可指定同一來源提交的 push 建置編號，待檢查成功後附加通用 DMG。留空則在 Intel 執行器重新建置。

維護者也可在 main 更新 `.github/workflows/release-sources.json` 內的 desktop 與 mac 建置編號以觸發同一接續流程。
