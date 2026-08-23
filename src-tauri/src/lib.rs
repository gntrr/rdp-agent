pub mod config;
pub mod it_client;
pub mod protocol;
pub mod tunnel;
pub mod ws;

use std::sync::Arc;
use config::{load_config, save_config, AppConfig};
use it_client::{run_it_client_loop, ActiveITSession};
use protocol::{Message, MessageType};
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    Emitter, Manager, WindowEvent,
};
use tokio::sync::{mpsc, watch, Mutex};
use ws::run_agent_loop;

// Struct untuk menyimpan state aplikasi Tauri (Kasir & IT Support)
pub struct AppState {
    pub config: Arc<Mutex<AppConfig>>,
    pub reload_tx: watch::Sender<()>,
    pub outgoing_tx: mpsc::UnboundedSender<Message>,
    pub it_outgoing_tx: mpsc::UnboundedSender<Message>,
    pub active_it_session: Arc<Mutex<Option<ActiveITSession>>>,
    pub it_incoming_data_tx: Arc<Mutex<Option<mpsc::UnboundedSender<Vec<u8>>>>>,
}

#[tauri::command]
fn ping() -> String {
    "Pong".to_string()
}

// === Command Konfigurasi (Dynamic Settings) ===
#[tauri::command]
async fn get_app_config(state: tauri::State<'_, AppState>) -> Result<AppConfig, String> {
    let cfg = state.config.lock().await;
    Ok(cfg.clone())
}

#[tauri::command]
async fn save_app_config(
    new_config: AppConfig,
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    save_config(&app_handle, &new_config)?;
    {
        let mut cfg = state.config.lock().await;
        *cfg = new_config.clone();
    }
    // Kirim sinyal reload agar semua loop WebSocket reconnect segera dengan config baru
    let _ = state.reload_tx.send(());
    let _ = app_handle.emit("config:updated", new_config);
    Ok(())
}

// === Command untuk Mode Kasir (Agent) ===
#[tauri::command]
fn respond_remote_request(
    session_id: String,
    accepted: bool,
    state: tauri::State<AppState>,
) -> Result<(), String> {
    let msg = Message {
        msg_type: MessageType::RemoteResponse,
        session_id: Some(session_id),
        accepted: Some(accepted),
        ..Default::default()
    };

    state
        .outgoing_tx
        .send(msg)
        .map_err(|e| format!("Gagal mengirim respon approval: {}", e))
}

// === Command untuk Mode IT Support (Controller) ===
#[tauri::command]
fn it_request_remote(store_id: String, state: tauri::State<AppState>) -> Result<(), String> {
    let msg = Message {
        msg_type: MessageType::RequestRemote,
        store_id: Some(store_id),
        ..Default::default()
    };

    state
        .it_outgoing_tx
        .send(msg)
        .map_err(|e| format!("Gagal mengirim permintaan remote ke relay: {}", e))
}

#[tauri::command]
async fn it_disconnect_session(state: tauri::State<'_, AppState>) -> Result<(), String> {
    let mut session_guard = state.active_it_session.lock().await;
    if let Some(session) = session_guard.take() {
        let msg = Message {
            msg_type: MessageType::TunnelClose,
            session_id: Some(session.session_id.clone()),
            ..Default::default()
        };
        let _ = state.it_outgoing_tx.send(msg);
        *state.it_incoming_data_tx.lock().await = None;
        println!("[IT] Sesi remote {} diputuskan oleh IT.", session.session_id);
    }
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Muat .env jika tersedia (baik di src-tauri maupun di root project)
    let _ = dotenvy::dotenv();
    let _ = dotenvy::from_path("../.env");

    // Inisialisasi crypto provider default untuk Rustls (TLS wss://)
    let _ = rustls::crypto::ring::default_provider().install_default();

    // 1. Channel untuk Mode Kasir (Agent)
    let (outgoing_tx, outgoing_rx) = mpsc::unbounded_channel::<Message>();

    // 2. Channel untuk Mode IT Support (Controller)
    let (it_outgoing_tx, it_outgoing_rx) = mpsc::unbounded_channel::<Message>();
    let active_it_session = Arc::new(Mutex::new(None));
    let it_incoming_data_tx = Arc::new(Mutex::new(None));
    let config_state = Arc::new(Mutex::new(AppConfig::default()));

    // Channel reload sinyal untuk instan reload saat setting diubah
    let (reload_tx, reload_rx) = watch::channel(());

    let config_for_state = config_state.clone();
    let reload_tx_for_state = reload_tx.clone();

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(AppState {
            config: config_for_state,
            reload_tx: reload_tx_for_state,
            outgoing_tx: outgoing_tx.clone(),
            it_outgoing_tx: it_outgoing_tx.clone(),
            active_it_session: active_it_session.clone(),
            it_incoming_data_tx: it_incoming_data_tx.clone(),
        })
        .invoke_handler(tauri::generate_handler![
            ping,
            get_app_config,
            save_app_config,
            respond_remote_request,
            it_request_remote,
            it_disconnect_session
        ])
        .setup(move |app| {
            let app_handle = app.handle().clone();

            // Muat konfigurasi dari disk (config.json)
            let loaded_config = load_config(&app_handle);
            {
                let mut guard = config_state.blocking_lock();
                *guard = loaded_config;
            }

            // Menu System Tray
            let show_i = MenuItem::with_id(app, "show", "Buka RDP Control Center", true, None::<&str>)?;
            let sep = PredefinedMenuItem::separator(app)?;
            let quit_i = MenuItem::with_id(app, "quit", "Keluar", true, None::<&str>)?;
            let tray_menu = Menu::with_items(app, &[&show_i, &sep, &quit_i])?;

            // Build Tray Icon
            if let Some(icon) = app.default_window_icon() {
                let _tray = TrayIconBuilder::new()
                    .icon(icon.clone())
                    .menu(&tray_menu)
                    .show_menu_on_left_click(false)
                    .on_menu_event(|app, event| match event.id.as_ref() {
                        "show" => {
                            if let Some(window) = app.get_webview_window("main") {
                                let _ = window.show();
                                let _ = window.unminimize();
                                let _ = window.set_focus();
                            }
                        }
                        "quit" => {
                            app.exit(0);
                        }
                        _ => {}
                    })
                    .on_tray_icon_event(|tray, event| {
                        if let TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } = event
                        {
                            let app = tray.app_handle();
                            if let Some(window) = app.get_webview_window("main") {
                                let _ = window.show();
                                let _ = window.unminimize();
                                let _ = window.set_focus();
                            }
                        }
                    })
                    .build(app)?;
            }

            // Loop 1: Background Agent untuk Mode Kasir (localhost:3389)
            let app_handle_agent = app_handle.clone();
            let config_agent = config_state.clone();
            let reload_rx_agent = reload_rx.clone();
            tauri::async_runtime::spawn(async move {
                run_agent_loop(config_agent, app_handle_agent, outgoing_tx, outgoing_rx, reload_rx_agent).await;
            });

            // Loop 2: Background Controller untuk Mode IT Support (localhost:3390)
            let app_handle_it = app_handle.clone();
            let config_it = config_state.clone();
            let reload_rx_it = reload_rx.clone();
            tauri::async_runtime::spawn(async move {
                run_it_client_loop(
                    config_it,
                    app_handle_it,
                    it_outgoing_tx,
                    it_outgoing_rx,
                    active_it_session,
                    it_incoming_data_tx,
                    reload_rx_it,
                )
                .await;
            });

            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
