use std::collections::HashMap;
use std::sync::Arc;
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, Mutex};

use crate::protocol::{Message, MessageType};

/// Mengelola sesi tunneling TCP lokal antara Agent dan RDP Server (localhost:3389)
#[derive(Clone)]
pub struct TunnelManager {
    sessions: Arc<Mutex<HashMap<String, mpsc::UnboundedSender<Vec<u8>>>>>,
    rdp_addr: String,
}

impl TunnelManager {
    pub fn new(rdp_addr: String) -> Self {
        Self {
            sessions: Arc::new(Mutex::new(HashMap::new())),
            rdp_addr,
        }
    }

    /// Menangani stream data masuk dari WebSocket Relay ke TCP RDP lokal
    pub async fn handle_tunnel_data(
        &self,
        session_id: String,
        data: Vec<u8>,
        outgoing_tx: mpsc::UnboundedSender<Message>,
        app_handle: AppHandle,
    ) {
        let mut sessions = self.sessions.lock().await;

        if let Some(tx) = sessions.get(&session_id) {
            // Sesi TCP sudah aktif, langsung kirimkan chunk data
            let _ = tx.send(data);
        } else {
            // Sesi baru: Mulai koneksi TCP baru ke localhost:3389
            println!(
                "[Tunnel] Membuka koneksi TCP baru ke {} untuk sesi: {}",
                self.rdp_addr, session_id
            );

            let (incoming_tx, mut incoming_rx) = mpsc::unbounded_channel::<Vec<u8>>();
            let _ = incoming_tx.send(data);
            sessions.insert(session_id.clone(), incoming_tx);

            let rdp_addr = self.rdp_addr.clone();
            let sessions_clone = self.sessions.clone();
            let sid_clone = session_id.clone();
            let out_tx = outgoing_tx.clone();
            let app_clone = app_handle.clone();

            tokio::spawn(async move {
                match TcpStream::connect(&rdp_addr).await {
                    Ok(tcp_stream) => {
                        println!("[Tunnel] Sukses terhubung ke TCP RDP port: {}", rdp_addr);
                        let (mut tcp_read, mut tcp_write) = tcp_stream.into_split();

                        // Task A: Menerima byte dari WebSocket Relay dan menulis ke port RDP lokal
                        let mut write_task = tokio::spawn(async move {
                            while let Some(chunk) = incoming_rx.recv().await {
                                if let Err(e) = tcp_write.write_all(&chunk).await {
                                    eprintln!("[Tunnel] Gagal menulis ke socket TCP: {:?}", e);
                                    break;
                                }
                            }
                        });

                        // Task B: Membaca respon byte dari RDP lokal dan mengirim ke WebSocket Relay
                        let sid_read = sid_clone.clone();
                        let out_tx_read = out_tx.clone();
                        let mut read_task = tokio::spawn(async move {
                            let mut buf = vec![0u8; 16 * 1024]; // 16KB buffer per read
                            loop {
                                match tcp_read.read(&mut buf).await {
                                    Ok(0) => {
                                        println!("[Tunnel] Koneksi TCP ditutup oleh RDP server lokal.");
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
                                            eprintln!("[Tunnel] Gagal forward data ke WS outgoing: {:?}", e);
                                            break;
                                        }
                                    }
                                    Err(e) => {
                                        eprintln!("[Tunnel] Error membaca TCP socket: {:?}", e);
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
                        eprintln!(
                            "[Tunnel] Tidak dapat terhubung ke RDP server lokal ({}): {:?}. Pastikan RDP server berjalan.",
                            rdp_addr, e
                        );
                    }
                }

                // Cleanup sesi ketika koneksi selesai / disconnect
                println!("[Tunnel] Membersihkan sesi: {}", sid_clone);
                sessions_clone.lock().await.remove(&sid_clone);

                // Kirim sinyal tunnel_close ke relay
                let close_msg = Message {
                    msg_type: MessageType::TunnelClose,
                    session_id: Some(sid_clone.clone()),
                    ..Default::default()
                };
                let _ = out_tx.send(close_msg);
                let _ = app_clone.emit("tunnel:close", sid_clone);
            });
        }
    }

    /// Menutup sesi tunneling secara manual
    pub async fn close_session(&self, session_id: &str) {
        let mut sessions = self.sessions.lock().await;
        if sessions.remove(session_id).is_some() {
            println!("[Tunnel] Sesi {} ditutup.", session_id);
        }
    }
}
