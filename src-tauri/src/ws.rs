use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{mpsc, watch, Mutex};
use tokio::time::sleep;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as WsMessage;

use crate::config::AppConfig;
use crate::protocol::{Message, MessageType};
use crate::tunnel::TunnelManager;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ConnectionStatus {
    Disconnected,
    Connecting,
    Connected,
    Registered,
    Error(String),
}

/// Menjalankan loop background WebSocket client dengan dynamic config, auto-reconnect, dan instant reload.
pub async fn run_agent_loop(
    config_state: Arc<Mutex<AppConfig>>,
    app_handle: AppHandle,
    outgoing_tx: mpsc::UnboundedSender<Message>,
    mut outgoing_rx: mpsc::UnboundedReceiver<Message>,
    mut reload_rx: watch::Receiver<()>,
) {
    let seen_requests = Arc::new(Mutex::new(HashSet::<String>::new()));

    loop {
        // Ambil konfigurasi terbaru dari state
        let (relay_url, store_id, store_token, rdp_addr, is_configured) = {
            let cfg = config_state.lock().await;
            (
                cfg.agent_ws_url(),
                cfg.store_id.clone(),
                cfg.store_token.clone(),
                cfg.rdp_target_addr.clone(),
                cfg.is_agent_configured(),
            )
        };

        if !is_configured {
            let _ = app_handle.emit(
                "agent:status",
                ConnectionStatus::Disconnected,
            );
            println!("[WS] Menunggu konfigurasi ID Toko & Token diisi...");
            // Tunggu sampai user menyimpan pengaturan baru
            let _ = reload_rx.changed().await;
            continue;
        }

        let tunnel_manager = TunnelManager::new(rdp_addr);

        let _ = app_handle.emit("agent:status", ConnectionStatus::Connecting);
        println!("[WS] Menghubungkan ke {} sebagai toko {} ...", relay_url, store_id);

        tokio::select! {
            // Jika user mengubah konfigurasi saat sedang mencoba connect
            _ = reload_rx.changed() => {
                println!("[WS] Menerima sinyal reload konfigurasi. Mengulang koneksi...");
                continue;
            }

            conn_result = connect_async(&relay_url) => {
                match conn_result {
                    Ok((ws_stream, response)) => {
                        println!("[WS] Berhasil terhubung ke relay! HTTP Status: {}", response.status());
                        let _ = app_handle.emit("agent:status", ConnectionStatus::Connected);

                        let (mut ws_sender, mut ws_receiver) = ws_stream.split();

                        // Langkah Registrasi: Kirim pesan register pertama kali dengan token dari config
                        let register_msg = Message {
                            msg_type: MessageType::Register,
                            store_id: Some(store_id.clone()),
                            token: Some(store_token.clone()),
                            ..Default::default()
                        };

                        if let Ok(json_str) = serde_json::to_string(&register_msg) {
                            if let Err(e) = ws_sender.send(WsMessage::Text(json_str.into())).await {
                                eprintln!("[WS] Gagal mengirim pesan register: {:?}", e);
                                let _ = app_handle.emit("agent:status", ConnectionStatus::Error(e.to_string()));
                                sleep(Duration::from_secs(5)).await;
                                continue;
                            }
                            println!("[WS] Pesan register terkirim untuk toko: {}", store_id);
                            let _ = app_handle.emit("agent:status", ConnectionStatus::Registered);
                        }

                        // Loop pembacaan dan pengiriman data dua arah (full-duplex)
                        loop {
                            tokio::select! {
                                // Jika user mengubah konfigurasi, tutup koneksi lama dan hubungkan ulang
                                _ = reload_rx.changed() => {
                                    println!("[WS] Konfigurasi diubah oleh user. Memutuskan koneksi aktif...");
                                    break;
                                }

                                // Menerima pesan yang masuk dari Relay Server
                                incoming = ws_receiver.next() => {
                                    match incoming {
                                        Some(Ok(WsMessage::Text(text))) => {
                                            handle_incoming_message(
                                                &text,
                                                &app_handle,
                                                &tunnel_manager,
                                                &outgoing_tx,
                                                &seen_requests,
                                            ).await;
                                        }
                                        Some(Ok(WsMessage::Binary(bin))) => {
                                            println!("[WS] Menerima binary frame: {} bytes", bin.len());
                                        }
                                        Some(Ok(WsMessage::Ping(data))) => {
                                            let _ = ws_sender.send(WsMessage::Pong(data)).await;
                                        }
                                        Some(Ok(WsMessage::Pong(_))) => {}
                                        Some(Ok(WsMessage::Close(frame))) => {
                                            println!("[WS] Koneksi ditutup oleh relay: {:?}", frame);
                                            break;
                                        }
                                        Some(Err(e)) => {
                                            eprintln!("[WS] Error membaca stream: {:?}", e);
                                            break;
                                        }
                                        None => {
                                            println!("[WS] Stream selesai (None).");
                                            break;
                                        }
                                        _ => {}
                                    }
                                }

                                // Mengirim pesan dari internal Agent ke Relay
                                outgoing = outgoing_rx.recv() => {
                                    match outgoing {
                                        Some(msg) => {
                                            if let Ok(json_str) = serde_json::to_string(&msg) {
                                                if let Err(e) = ws_sender.send(WsMessage::Text(json_str.into())).await {
                                                    eprintln!("[WS] Gagal mengirim outgoing message: {:?}", e);
                                                    break;
                                                }
                                            }
                                        }
                                        None => {
                                            println!("[WS] Outgoing channel closed.");
                                            return;
                                        }
                                    }
                                }
                            }
                        }

                        let _ = app_handle.emit("agent:status", ConnectionStatus::Disconnected);
                    }
                    Err(e) => {
                        eprintln!("[WS] Gagal menghubungkan ke relay: {:?}", e);
                        let _ = app_handle.emit("agent:status", ConnectionStatus::Error(e.to_string()));
                    }
                }
            }
        }

        // Tunggu 5 detik sebelum reconnect, atau langsung lanjut jika ada sinyal reload config
        tokio::select! {
            _ = sleep(Duration::from_secs(5)) => {}
            _ = reload_rx.changed() => {
                println!("[WS] Menerima sinyal reload config. Reconnect segera...");
            }
        }
    }
}

/// Menangani pesan yang datang dari Relay Server
async fn handle_incoming_message(
    text: &str,
    app_handle: &AppHandle,
    tunnel_manager: &TunnelManager,
    outgoing_tx: &mpsc::UnboundedSender<Message>,
    seen_requests: &Arc<Mutex<HashSet<String>>>,
) {
    match serde_json::from_str::<Message>(text) {
        Ok(msg) => {
            match msg.msg_type {
                MessageType::RemoteRequest => {
                    if let Some(session_id) = &msg.session_id {
                        let mut seen = seen_requests.lock().await;
                        if seen.contains(session_id) {
                            println!("[WS] Mengabaikan duplicate remote_request untuk session: {}", session_id);
                            return;
                        }
                        seen.insert(session_id.clone());
                    }

                    println!("[WS] Permintaan remote masuk dari IT: {:?}", msg.requester);
                    if let Some(window) = app_handle.get_webview_window("main") {
                        let _ = window.show();
                        let _ = window.unminimize();
                        let _ = window.set_focus();
                    }
                    let _ = app_handle.emit("remote:request", msg);
                }
                MessageType::TunnelData => {
                    if let (Some(session_id), Some(data)) = (msg.session_id, msg.data) {
                        tunnel_manager
                            .handle_tunnel_data(session_id, data, outgoing_tx.clone(), app_handle.clone())
                            .await;
                    }
                }
                MessageType::TunnelClose => {
                    if let Some(session_id) = &msg.session_id {
                        println!("[WS] Sesi tunnel ditutup oleh relay: {}", session_id);
                        tunnel_manager.close_session(session_id).await;
                        seen_requests.lock().await.remove(session_id);
                        let _ = app_handle.emit("tunnel:close", session_id);
                    }
                }
                MessageType::Error => {
                    let err_detail = msg.store_id.unwrap_or_else(|| "unauthorized".to_string());
                    eprintln!("[WS] Error dari Relay: {}", err_detail);
                    let _ = app_handle.emit(
                        "agent:status",
                        ConnectionStatus::Error(format!("Autentikasi ditolak relay: {}", err_detail)),
                    );
                }
                MessageType::Pong => {
                    println!("[WS] Pong diterima dari relay.");
                }
                _ => {
                    println!("[WS] Pesan lain diterima: {:?}", msg.msg_type);
                }
            }
        }
        Err(e) => {
            eprintln!("[WS] Gagal parse pesan masuk JSON: {:?}. Raw: {}", e, text);
        }
    }
}
