use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    // 1. Relay Server Base URL (Bebas diisi server VPS apa saja)
    pub relay_base_url: String,

    // 2. Kredensial Mode Kasir (Agent)
    pub store_id: String,
    pub store_token: String,
    pub rdp_target_addr: String,

    // 3. Kredensial Mode IT Support (Controller)
    pub it_client_name: String,
    pub it_token: String,
    pub it_listen_port: u16,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            // Default kosong tanpa ada hardcode kredensial
            relay_base_url: env::var("RDP_RELAY_URL").unwrap_or_default(),
            store_id: env::var("RDP_STORE_ID").unwrap_or_default(),
            store_token: env::var("RDP_STORE_TOKEN").unwrap_or_default(),
            rdp_target_addr: env::var("RDP_LOCAL_ADDR").unwrap_or_else(|_| "127.0.0.1:3389".to_string()),
            it_client_name: env::var("RDP_IT_NAME").unwrap_or_default(),
            it_token: env::var("RDP_IT_TOKEN").unwrap_or_default(),
            it_listen_port: env::var("RDP_IT_PORT")
                .ok()
                .and_then(|p| p.parse().ok())
                .unwrap_or(3390),
        }
    }
}

impl AppConfig {
    /// Menghasilkan URL WebSocket untuk Mode Kasir (/agent)
    pub fn agent_ws_url(&self) -> String {
        let base = self.relay_base_url.trim().trim_end_matches('/');
        if base.is_empty() {
            return String::new();
        }
        if base.ends_with("/agent") {
            base.to_string()
        } else {
            format!("{}/agent", base)
        }
    }

    /// Menghasilkan URL WebSocket untuk Mode IT Support (/client)
    pub fn it_ws_url(&self) -> String {
        let base = self.relay_base_url.trim().trim_end_matches('/');
        if base.is_empty() {
            return String::new();
        }
        if base.ends_with("/client") {
            base.to_string()
        } else {
            format!("{}/client", base)
        }
    }

    /// Mengecek apakah konfigurasi Kasir sudah lengkap diisi
    pub fn is_agent_configured(&self) -> bool {
        !self.relay_base_url.trim().is_empty()
            && !self.store_id.trim().is_empty()
            && !self.store_token.trim().is_empty()
    }

    /// Mengecek apakah konfigurasi IT Support sudah lengkap diisi
    pub fn is_it_configured(&self) -> bool {
        !self.relay_base_url.trim().is_empty()
            && !self.it_client_name.trim().is_empty()
            && !self.it_token.trim().is_empty()
    }
}

/// Mendapatkan path file konfigurasi `config.json` di direktori App Data OS
pub fn get_config_path(app_handle: &AppHandle) -> Result<PathBuf, String> {
    let dir = app_handle
        .path()
        .app_config_dir()
        .map_err(|e| format!("Gagal mendapatkan direktori app config: {}", e))?;

    if !dir.exists() {
        let _ = fs::create_dir_all(&dir);
    }

    Ok(dir.join("config.json"))
}

/// Membaca konfigurasi dari disk lokal, atau membuat default kosong jika belum ada
pub fn load_config(app_handle: &AppHandle) -> AppConfig {
    if let Ok(path) = get_config_path(app_handle) {
        if path.exists() {
            if let Ok(content) = fs::read_to_string(&path) {
                if let Ok(config) = serde_json::from_str::<AppConfig>(&content) {
                    println!("[Config] Memuat konfigurasi dari: {:?}", path);
                    return config;
                }
            }
        }

        // Jika file belum ada, buat file config baru
        let default_config = AppConfig::default();
        if let Ok(json_str) = serde_json::to_string_pretty(&default_config) {
            let _ = fs::write(&path, json_str);
            println!("[Config] Membuat config awal di: {:?}", path);
        }
        return default_config;
    }

    AppConfig::default()
}

/// Menyimpan konfigurasi baru yang diedit oleh user ke disk lokal
pub fn save_config(app_handle: &AppHandle, config: &AppConfig) -> Result<(), String> {
    let path = get_config_path(app_handle)?;
    let json_str = serde_json::to_string_pretty(config)
        .map_err(|e| format!("Gagal serialisasi config: {}", e))?;

    fs::write(&path, json_str)
        .map_err(|e| format!("Gagal menulis file config ke disk: {}", e))?;

    println!("[Config] Konfigurasi tersimpan di: {:?}", path);
    Ok(())
}
