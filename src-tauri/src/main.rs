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
    router: Mutex<Option<Router>>,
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
    let mut lock = state.router.lock().await;
    if op == "logout" {
        *lock = None;
        return Ok(Value::Null);
    }
    if op == "login" {
        let dir = app.path().app_local_data_dir().map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let field = |k: &str| data[k].as_str().unwrap_or_default().to_owned();
        let r = Router::new(
            &field("addr"),
            field("user"),
            field("password"),
            dir.join("ltepilot.db"),
        )?;
        r.login().await?;
        let info = json!({"mode":r.mode().await?,"pending":r.pending()?});
        *lock = Some(r);
        return Ok(info);
    }
    let r = lock.as_ref().ok_or("請先登入")?;
    match op.as_str() {
        "sample" => r.sample().await,
        "history" => Ok(json!(r.history()?)),
        "mode" => Ok(json!(r.mode().await?)),
        "pending" => Ok(json!(r.pending()?)),
        "set" | "scan" | "recover" => {
            state.working.store(true, Ordering::SeqCst);
            let _guard = Guard(&state.working);
            if op == "recover" {
                r.recover().await?
            } else {
                if r.pending()?.is_some() {
                    return Err("請先還原前次掃描".into());
                }
                if op == "scan" {
                    state.cancel.store(false, Ordering::SeqCst);
                    r.scan(&state.cancel, data.as_u64().unwrap_or(18), |event| {
                        let _ = app.emit("progress", event);
                    })
                    .await?
                } else {
                    r.set(&Mode::new(data.as_str().unwrap_or_default())?)
                        .await?
                }
            }
            Ok(json!(r.mode().await?))
        }
        _ => Err("不支援的指令".into()),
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
        .manage(Session::default())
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
