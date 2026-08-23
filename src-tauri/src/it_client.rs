use std::sync::Arc;
use std::time::Duration;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch, Mutex};
use tokio::time::sleep;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as WsMessage;

use crate::config::AppConfig;
use crate::protocol::{Message, MessageType};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveITSession {
    pub session_id: String,
    pub target_store: String,
    pub local_address: String,
}

/// Menjalankan WebSocket client untuk IT Support (Controller) dengan dynamic config & instant reload
pub async fn run_it_client_loop(
    config_state: Arc<Mutex<AppConfig>>,
    app_handle: AppHandle,
    outgoing_tx: mpsc::UnboundedSender<Message>,
    mut outgoing_rx: mpsc::UnboundedReceiver<Message>,
    active_session: Arc<Mutex<Option<ActiveITSession>>>,
    incoming_data_tx: Arc<Mutex<Option<mpsc::UnboundedSender<Vec<u8>>>>>,
    mut reload_rx: watch::Receiver<()>,
) {
    loop {
        // Ambil konfigurasi IT Support terbaru dari state
        let (relay_url, client_name, token, listen_port, is_configured) = {
            let cfg = config_state.lock().await;
            (
                cfg.it_ws_url(),
                cfg.it_client_name.clone(),
                cfg.it_token.clone(),
                cfg.it_listen_port,
                cfg.is_it_configured(),
            )
        };

        if !is_configured {
            let _ = app_handle.emit("it:status", "Belum Dikonfigurasi");
            println!("[IT-WS] Menunggu konfigurasi Operator IT & Token diisi...");
            let _ = reload_rx.changed().await;
            continue;
        }

        let _ = app_handle.emit("it:status", "Connecting");
        println!("[IT-WS] Menghubungkan ke {} sebagai {} ...", relay_url, client_name);

        tokio::select! {
            _ = reload_rx.changed() => {
                println!("[IT-WS] Menerima sinyal reload config. Mengulang koneksi...");
                continue;
            }

            conn_result = connect_async(&relay_url) => {
                match conn_result {
                    Ok((ws_stream, response)) => {
                        println!("[IT-WS] Terhubung ke relay! HTTP Status: {}", response.status());
                        let _ = app_handle.emit("it:status", "Connected");

                        let (mut ws_sender, mut ws_receiver) = ws_stream.split();

                        // Langkah 1: Identifikasi Client (IT Support)
                        let identify_msg = Message {
                            client_name: Some(client_name.clone()),
                            token: Some(token.clone()),
                            ..Default::default()
                        };

                        if let Ok(json_str) = serde_json::to_string(&identify_msg) {
                            if let Err(e) = ws_sender.send(WsMessage::Text(json_str.into())).await {
                                eprintln!("[IT-WS] Gagal kirim identifikasi IT: {:?}", e);
                                let _ = app_handle.emit("it:status", format!("Error: {}", e));
                                sleep(Duration::from_secs(5)).await;
                                continue;
                            }
                            println!("[IT-WS] Identifikasi terkirim untuk IT: {}", client_name);
                            let _ = app_handle.emit("it:status", "Authenticated");
                        }

                        // Loop full-duplex IT client
                        loop {
                            tokio::select! {
                                _ = reload_rx.changed() => {
                                    println!("[IT-WS] Konfigurasi diubah oleh user. Memutuskan koneksi aktif...");
                                    break;
                                }

                                incoming = ws_receiver.next() => {
                                    match incoming {
                                        Some(Ok(WsMessage::Text(text))) => {
                                            handle_it_incoming(
                                                &text,
                                                &app_handle,
                                                listen_port,
                                                &outgoing_tx,
                                                &active_session,
                                                &incoming_data_tx,
                                            ).await;
                                        }
                                        Some(Ok(WsMessage::Ping(data))) => {
                                            let _ = ws_sender.send(WsMessage::Pong(data)).await;
                                        }
                                        Some(Ok(WsMessage::Close(_))) => {
                                            println!("[IT-WS] Koneksi ditutup oleh relay.");
                                            break;
                                        }
                                        Some(Err(e)) => {
                                            eprintln!("[IT-WS] Error stream: {:?}", e);
                                            break;
                                        }
                                        None => break,
                                        _ => {}
                                    }
                                }

                                outgoing = outgoing_rx.recv() => {
                                    match outgoing {
                                        Some(msg) => {
                                            if let Ok(json_str) = serde_json::to_string(&msg) {
                                                if let Err(e) = ws_sender.send(WsMessage::Text(json_str.into())).await {
                                                    eprintln!("[IT-WS] Gagal mengirim outgoing message: {:?}", e);
                                                    break;
                                                }
                                            }
                                        }
                                        None => return,
                                    }
                                }
                            }
                        }

                        let _ = app_handle.emit("it:status", "Disconnected");
                    }
                    Err(e) => {
                        eprintln!("[IT-WS] Gagal connect ke relay: {:?}", e);
                        let _ = app_handle.emit("it:status", format!("Error: {}", e));
                    }
                }
            }
        }

        tokio::select! {
            _ = sleep(Duration::from_secs(5)) => {}
            _ = reload_rx.changed() => {
                println!("[IT-WS] Menerima sinyal reload config. Reconnect segera...");
            }
        }
    }
}

/// Menangani pesan yang datang dari Relay Server ke IT Support
async fn handle_it_incoming(
    text: &str,
    app_handle: &AppHandle,
    listen_port: u16,
    outgoing_tx: &mpsc::UnboundedSender<Message>,
    active_session: &Arc<Mutex<Option<ActiveITSession>>>,
    incoming_data_tx: &Arc<Mutex<Option<mpsc::UnboundedSender<Vec<u8>>>>>,
) {
    match serde_json::from_str::<Message>(text) {
        Ok(msg) => {
            match msg.msg_type {
                MessageType::StoreList => {
                    if let Some(stores) = msg.stores {
                        println!("[IT-WS] Menerima daftar toko: {} toko", stores.len());
                        let _ = app_handle.emit("it:stores", stores);
                    }
                }
                MessageType::RemoteResult => {
                    let session_id = msg.session_id.unwrap_or_default();
                    let accepted = msg.accepted.unwrap_or(false);

                    println!(
                        "[IT-WS] Hasil request remote (Session: {}): accepted={}",
                        session_id, accepted
                    );

                    let _ = app_handle.emit(
                        "it:remote_result",
                        serde_json::json!({
                            "session_id": session_id,
                            "accepted": accepted
                        }),
                    );

                    if accepted {
                        let sid = session_id.clone();
                        let out_tx = outgoing_tx.clone();
                        let app_clone = app_handle.clone();
                        let session_slot = active_session.clone();
                        let data_slot = incoming_data_tx.clone();

                        let session_info = ActiveITSession {
                            session_id: sid.clone(),
                            target_store: "".to_string(),
                            local_address: format!("127.0.0.1:{}", listen_port),
                        };
                        *session_slot.lock().await = Some(session_info.clone());
                        let _ = app_clone.emit("it:session_started", session_info);

                        tokio::spawn(async move {
                            start_local_rdp_listener(
                                listen_port,
                                sid,
                                out_tx,
                                app_clone,
                                session_slot,
                                data_slot,
                            )
                            .await;
                        });
                    }
                }
                MessageType::TunnelData => {
                    if let Some(data) = msg.data {
                        if let Some(ref tx) = *incoming_data_tx.lock().await {
                            let _ = tx.send(data);
                        }
                    }
                }
                MessageType::TunnelClose => {
                    println!("[IT-WS] Sesi remote ditutup oleh kasir / relay.");
                    *active_session.lock().await = None;
                    *incoming_data_tx.lock().await = None;
                    let _ = app_handle.emit("it:session_closed", ());
                }
                MessageType::Error => {
                    eprintln!("[IT-WS] Error dari Relay Server: {:?}", msg);
                    let _ = app_handle.emit("it:error", msg.session_id.unwrap_or_else(|| "Error".to_string()));
                }
                _ => {}
            }
        }
        Err(e) => {
            eprintln!("[IT-WS] Gagal parse JSON masuk: {:?}. Raw: {}", e, text);
        }
    }
}

/// Membuka TCP Listener di localhost:3390 agar aplikasi Microsoft Remote Desktop / mstsc IT bisa connect
async fn start_local_rdp_listener(
    port: u16,
    session_id: String,
    outgoing_tx: mpsc::UnboundedSender<Message>,
    app_handle: AppHandle,
    active_session: Arc<Mutex<Option<ActiveITSession>>>,
    incoming_data_tx: Arc<Mutex<Option<mpsc::UnboundedSender<Vec<u8>>>>>,
) {
    let addr = format!("127.0.0.1:{}", port);
    match TcpListener::bind(&addr).await {
        Ok(listener) => {
            println!("[IT-TCP] Siap menerima koneksi RDP Client di {}", addr);

            match listener.accept().await {
                Ok((tcp_stream, client_addr)) => {
                    println!("[IT-TCP] RDP Client IT tersambung dari: {}", client_addr);
                    let (mut tcp_read, mut tcp_write) = tcp_stream.into_split();

                    let (data_tx, mut data_rx) = mpsc::unbounded_channel::<Vec<u8>>();
                    *incoming_data_tx.lock().await = Some(data_tx);

                    let mut write_task = tokio::spawn(async move {
                        while let Some(chunk) = data_rx.recv().await {
                            if let Err(e) = tcp_write.write_all(&chunk).await {
                                eprintln!("[IT-TCP] Error kirim ke RDP client IT: {:?}", e);
                                break;
                            }
                        }
                    });

                    let sid_read = session_id.clone();
                    let out_tx_read = outgoing_tx.clone();
                    let mut read_task = tokio::spawn(async move {
                        let mut buf = vec![0u8; 16 * 1024];
                        loop {
                            match tcp_read.read(&mut buf).await {
                                Ok(0) => {
                                    println!("[IT-TCP] RDP client IT menutup koneksi.");
                                    break;
                                }
                                Ok(n) => {
                                    let msg = Message {
                                        msg_type: MessageType::TunnelData,
                                        session_id: Some(sid_read.clone()),
                                        data: Some(buf[..n].to_vec()),
                                        ..Default::default()
                                    };
                                    if let Err(e) = out_tx_read.send(msg) {
                                        eprintln!("[IT-TCP] Gagal kirim ke WS outgoing: {:?}", e);
                                        break;
                                    }
                                }
                                Err(e) => {
                                    eprintln!("[IT-TCP] Error membaca dari RDP client IT: {:?}", e);
                                    break;
                                }
                            }
                        }
                    });

                    tokio::select! {
                        _ = &mut write_task => {},
                        _ = &mut read_task => {},
                    }
                }
                Err(e) => {
                    eprintln!("[IT-TCP] Gagal accept koneksi RDP client: {:?}", e);
                }
            }

            println!("[IT-TCP] Menutup listener sesi {}", session_id);
            *active_session.lock().await = None;
            *incoming_data_tx.lock().await = None;

            let close_msg = Message {
                msg_type: MessageType::TunnelClose,
                session_id: Some(session_id),
                ..Default::default()
            };
            let _ = outgoing_tx.send(close_msg);
            let _ = app_handle.emit("it:session_closed", ());
        }
        Err(e) => {
            eprintln!("[IT-TCP] Gagal bind listener di {}: {:?}", addr, e);
        }
    }
}
