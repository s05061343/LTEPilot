#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use ltepilot_core::{Mode, Router, R};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
    AppHandle, Emitter, Manager, State,
};
use tauri_plugin_dialog::DialogExt;
use tokio::sync::Mutex;
#[derive(Default)]
struct Session {
    router: Mutex<Option<Device>>,
    cancel: AtomicBool,
    working: AtomicBool,
}
struct Guard<'a>(&'a AtomicBool);
impl Drop for Guard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst)
    }
}
#[tauri::command]
async fn request(app: AppHandle, state: State<'_, Session>, op: String, data: Value) -> R<Value> {
    if op == "cancel" {
        state.cancel.store(true, Ordering::SeqCst);
        return Ok(Value::Null);
    }
    if op == "export" {
        let csv = data.as_str().ok_or("無資料")?.to_string();
        return tauri::async_runtime::spawn_blocking(move || {
            let Some(file) = app
                .dialog()
                .file()
                .add_filter("CSV", &["csv"])
                .set_file_name("LTEPilot.csv")
                .blocking_save_file()
            else {
                return Ok(Value::Bool(false));
            };
            let path = file.into_path().map_err(|e| e.to_string())?;
            if path.extension().and_then(|e| e.to_str()) != Some("csv") {
                return Err("請使用 .csv 副檔名".into());
            }
            std::fs::write(path, format!("\u{feff}{csv}")).map_err(|e| e.to_string())?;
            Ok(Value::Bool(true))
        })
        .await
        .map_err(|e| e.to_string())?;
    }
    if op == "login"
        && data["auto"] == true
        && data["saved"] == true
        && data["password"].as_str().is_some_and(|s| !s.is_empty())
    {
        return Err("自動登入僅使用系統憑證".into());
    }
    if op == "autostart" {
        let manager = app.autolaunch();
        if let Some(enabled) = data.as_bool() {
            if enabled {
                manager.enable()
            } else {
                manager.disable()
            }
            .map_err(|e| e.to_string())?;
        }
        return manager
            .is_enabled()
            .map(Value::Bool)
            .map_err(|e| e.to_string());
    }
    if op == "attention" {
        show(&app);
        return Ok(Value::Null);
    }
    if op == "forget" {
        vault(data, None, true).await?;
        return Ok(Value::Null);
    }
    let mut lock = state.router.lock().await;
    if op == "logout" {
        *lock = None;
        return Ok(Value::Null);
    }
    if op == "login" {
        *lock = None;
        let dir = app.path().app_local_data_dir().map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let field = |k: &str| data[k].as_str().unwrap_or_default().to_owned();
        let saved = data["saved"] == true;
        let auto = data["auto"] == true && saved;
        let password = if saved {
            vault(
                json!({"addr":field("addr"),"user":field("user")}),
                None,
                false,
            )
            .await?
        } else {
            field("password")
        };
        if password.is_empty() {
            return Err("請輸入密碼".into());
        }
        let mut device = Device {
            r: Router::new(
                &field("addr"),
                field("user"),
                password.clone(),
                dir.join("ltepilot.db"),
            )?,
            policy: policy(&data["policy"])?,
            watch: Watch::default(),
            next: Instant::now(),
            waiting: false,
            last: String::new(),
        };
        device.watch.reset(true);
        if let Err(e) = device.r.login().await {
            if auto && !device.r.rejected() && offline(&e) {
                device.waiting = true;
                device.next = Instant::now() + Duration::from_secs(10);
                *lock = Some(device);
                return Ok(json!({"waiting":true,"warning":e}));
            }
            return Err(e);
        }
        let mut warning = String::new();
        if !saved && data["remember"] == true {
            if let Err(e) = vault(
                json!({"addr":field("addr"),"user":field("user")}),
                Some(password),
                false,
            )
            .await
            {
                warning = e
            }
        }
        let mut info = device.info().await;
        info["vaultError"] = json!(warning);
        *lock = Some(device);
        return Ok(info);
    }
    let device = lock.as_mut().ok_or("請先登入")?;
    if device.waiting {
        return Err("正在等待路由器".into());
    }
    if op == "policy" {
        device.policy = policy(&data)?;
        device.watch.reset(false);
        device.last.clear();
        device.next = Instant::now();
        return Ok(Value::Null);
    }
    let r = &device.r;
    match op.as_str() {
        "sample" => r.sample().await,
        "history" => Ok(json!(r.history()?)),
        "mode" => {
            let m = r.mode().await?;
            device.reconcile(&app, m.clone());
            Ok(json!(m))
        }
        "pending" => Ok(json!(r.pending()?)),
        "set" | "scan" | "recover" => {
            state.working.store(true, Ordering::SeqCst);
            let _guard = Guard(&state.working);
            if op == "recover" {
                r.recover().await?;
                device.watch.paused = true
            } else {
                if r.pending()?.is_some() {
                    return Err("請先還原前次掃描".into());
                }
                if op == "scan" && device.watch.verifying.is_some() {
                    return Err("請等待套用結果，或重新儲存守護設定".into());
                }
                if op == "scan" {
                    state.cancel.store(false, Ordering::SeqCst);
                    r.scan(&state.cancel, data.as_u64().unwrap_or(18), |event| {
                        let _ = app.emit("progress", event);
                    })
                    .await?;
                } else {
                    let m = Mode::new(data["mask"].as_str().unwrap_or_default())?;
                    let result = r.apply(&m, false).await?;
                    device.watch.finish_manual(
                        &mut device.policy,
                        result.expected.clone(),
                        data["sync"] == true,
                        result.verified,
                    );
                    device.last.clear();
                    device.next = Instant::now()
                        + Duration::from_secs(if result.verified {
                            device.policy.seconds
                        } else {
                            5
                        });
                    return Ok(json!(result));
                }
            }
            device.next = Instant::now() + Duration::from_secs(device.policy.seconds);
            Ok(json!(r.mode().await?))
        }
        _ => Err("不支援的指令".into()),
    }
}
use ltepilot_core::guard::{Policy, Watch};
use std::time::{Duration, Instant};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_notification::NotificationExt;
struct Device {
    r: Router,
    policy: Policy,
    watch: Watch,
    next: Instant,
    waiting: bool,
    last: String,
}
fn policy(v: &Value) -> R<Policy> {
    let p: Policy = serde_json::from_value(v.clone()).map_err(|_| "無效的守護設定")?;
    p.validate()?;
    Ok(p)
}
fn offline(e: &str) -> bool {
    e.contains("error sending request")
        || e.contains("timed out")
        || e.contains("503 Service Unavailable")
}
async fn vault(profile: Value, secret: Option<String>, delete: bool) -> R<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let account = serde_json::to_string(&[
            profile["addr"].as_str().unwrap_or(""),
            profile["user"].as_str().unwrap_or(""),
        ])
        .map_err(|_| "帳號無效")?;
        let entry = keyring::Entry::new("io.github.s05061343.ltepilot", &account)
            .map_err(|_| "無法開啟系統憑證庫")?;
        if delete {
            match entry.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(String::new()),
                _ => Err("無法刪除系統憑證".to_string()),
            }
        } else if let Some(s) = secret {
            entry
                .set_password(&s)
                .map_err(|_| "已登入，但系統憑證庫儲存失敗")?;
            Ok(String::new())
        } else {
            entry
                .get_password()
                .map_err(|_| "找不到已儲存的密碼或系統憑證庫尚未解鎖，請手動登入".to_string())
        }
    })
    .await
    .map_err(|_| "系統憑證庫無法使用")?
}
impl Device {
    async fn info(&self) -> Value {
        let mut info = json!({"waiting":false});
        match self.r.pending() {
            Ok(v) => info["pending"] = json!(v),
            Err(_) => info["warning"] = json!("已登入，待還原紀錄無法讀取"),
        }
        match self.r.mode().await {
            Ok(m) => info["mode"] = json!(m),
            Err(e) => info["warning"] = json!(format!("已登入，但初始化頻段時失敗 · {e}")),
        }
        info
    }
    fn reconcile(&mut self, app: &AppHandle, m: Mode) {
        if let Some(result) = self.watch.reconcile(&mut self.policy, m) {
            let _ = app.emit(
                "verification",
                json!({"result":result,"sync":!self.watch.paused,"target":self.policy.target}),
            );
            self.next = Instant::now()
                + Duration::from_secs(if result.verified {
                    self.policy.seconds
                } else {
                    5
                });
            if result.verified {
                self.last.clear()
            }
        }
    }
    fn report(&mut self, app: &AppHandle, msg: String, mode: Option<Mode>, notify: bool) {
        let changed = self.last != msg;
        self.last = msg.clone();
        let _ = app.emit(
            "guard",
            json!({"message":msg,"mode":mode,"paused":self.watch.paused,"changed":changed}),
        );
        if notify && changed && self.policy.notify {
            if app
                .notification()
                .builder()
                .title("LTEPilot")
                .body(msg)
                .show()
                .is_err()
            {
                let _ = app.emit("notice-error", "系統通知傳送失敗");
            }
        }
    }
}
async fn worker(app: AppHandle) {
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let state = app.state::<Session>();
        let Ok(mut slot) = state.router.try_lock() else {
            continue;
        };
        let Some(d) = slot.as_mut() else { continue };
        if Instant::now() < d.next {
            continue;
        }
        if d.waiting {
            match d.r.login().await {
                Ok(()) => {
                    d.waiting = false;
                    let _ = app.emit("connected", d.info().await);
                }
                Err(e) if offline(&e) && !d.r.rejected() => {
                    d.report(
                        &app,
                        "尚未連上 B525，請確認電源與管理 IP。將繼續等待。".into(),
                        None,
                        true,
                    );
                    d.next = Instant::now() + Duration::from_secs(15);
                    continue;
                }
                Err(e) => {
                    d.report(
                        &app,
                        "無法自動登入，請確認帳號、密碼及路由器設定。".into(),
                        None,
                        true,
                    );
                    let _ = app.emit("stopped", &e);
                    show(&app);
                    *slot = None;
                    continue;
                }
            }
        }
        // The router acknowledged the write. Poll only; never re-post to obtain confirmation.
        if d.watch.verifying.is_some() {
            d.next = Instant::now() + Duration::from_secs(5);
            if !d.r.rejected() {
                match d.r.mode().await {
                    Ok(m) => d.reconcile(&app, m),
                    Err(e) => d.report(&app, format!("等待回讀 · {e}"), None, false),
                }
            }
            continue;
        }
        if d.watch.paused && d.watch.failures >= 3 && !d.r.rejected() {
            d.next = Instant::now() + Duration::from_secs(d.policy.seconds);
            if let Ok(actual) = d.r.mode().await {
                if Mode::new(&d.policy.target).is_ok_and(|m| m.matches(&actual, false)) {
                    d.watch.reset(false);
                    d.report(
                        &app,
                        format!("後續回讀已確認 · {}", actual.summary()),
                        Some(actual),
                        true,
                    );
                }
            }
            continue;
        }
        if !d.watch.active(&d.policy) {
            continue;
        }
        state.working.store(true, Ordering::SeqCst);
        let _guard = Guard(&state.working);
        match d.watch.check(&d.r, &d.policy).await {
            Ok((m, msg, notify)) => d.report(&app, msg, Some(m), notify),
            Err(e) => {
                if d.r.rejected() {
                    d.watch.paused = true
                }
                d.report(&app, e, None, true)
            }
        }
        d.next = Instant::now() + Duration::from_secs(d.policy.seconds);
    }
}
fn show(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}
fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show(app)))
        .manage(Session::default())
        .plugin(
            tauri_plugin_autostart::Builder::new()
                .arg("--background")
                .build(),
        )
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let open = MenuItem::with_id(app, "open", "開啟 LTEPilot", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "結束", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &quit])?;
            TrayIconBuilder::new()
                .icon(app.default_window_icon().unwrap().clone())
                .menu(&menu)
                .tooltip("LTEPilot")
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open" => show(app),
                    "quit" => {
                        if app.state::<Session>().working.load(Ordering::SeqCst) {
                            show(app)
                        } else {
                            app.exit(0)
                        }
                    }
                    _ => {}
                })
                .build(app)?;
            if !std::env::args().any(|a| a == "--background") {
                show(app.handle());
            }
            tauri::async_runtime::spawn(worker(app.handle().clone()));
            Ok(())
        })
        .on_window_event(|w, e| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = e {
                api.prevent_close();
                let _ = w.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![request])
        .run(tauri::generate_context!())
        .expect("LTEPilot failed to start")
}
