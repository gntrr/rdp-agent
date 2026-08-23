import { useEffect, useState, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  Desktop,
  ShieldCheck,
  Broadcast,
  PlugsConnected,
  Terminal,
  CheckCircle,
  XCircle,
  Trash,
  WarningCircle,
  Storefront,
  ArrowsClockwise,
  Wrench,
  Copy,
  ArrowSquareOut,
  Power,
  Gear,
  FloppyDisk,
  Eye,
  EyeSlash,
  Broom,
} from "@phosphor-icons/react";
import "./App.css";

interface RemoteRequestPayload {
  session_id?: string;
  requester?: string;
  store_id?: string;
}

interface StoreItem {
  store_id: string;
  online: boolean;
}

interface ActiveITSession {
  session_id: string;
  target_store: string;
  local_address: string;
}

interface AppConfig {
  relay_base_url: string;
  store_id: string;
  store_token: string;
  rdp_target_addr: string;
  it_client_name: string;
  it_token: string;
  it_listen_port: number;
}

type ConnectionStatusType = "Disconnected" | "Connecting" | "Connected" | "Registered" | "Authenticated" | "Error";

interface LogItem {
  id: string;
  time: string;
  message: string;
  level: "info" | "success" | "warn" | "error";
  mode: "agent" | "it";
}

function App() {
  // Navigation Mode: "agent" (Kasir) vs "it" (IT Support)
  const [activeMode, setActiveMode] = useState<"agent" | "it">("agent");

  // === Dynamic App Config State (100% Dynamic, No Hardcoding) ===
  const [config, setConfig] = useState<AppConfig>({
    relay_base_url: "",
    store_id: "",
    store_token: "",
    rdp_target_addr: "127.0.0.1:3389",
    it_client_name: "",
    it_token: "",
    it_listen_port: 3390,
  });
  const [isSettingsOpen, setIsSettingsOpen] = useState(false);
  const [tempConfig, setTempConfig] = useState<AppConfig>(config);
  const [showStoreToken, setShowStoreToken] = useState(false);
  const [showITToken, setShowITToken] = useState(false);
  const [isSavingConfig, setIsSavingConfig] = useState(false);

  // === Kasir Agent State ===
  const [agentStatus, setAgentStatus] = useState<ConnectionStatusType>("Connecting");
  const [agentStatusDetail, setAgentStatusDetail] = useState<string>("Menunggu konfigurasi...");
  const [pendingRequest, setPendingRequest] = useState<RemoteRequestPayload | null>(null);
  const [activeKasirSession, setActiveKasirSession] = useState<string | null>(null);

  // === IT Support Controller State ===
  const [itStatus, setItStatus] = useState<ConnectionStatusType>("Connecting");
  const [itStatusDetail, setItStatusDetail] = useState<string>("Menunggu konfigurasi...");
  const [stores, setStores] = useState<StoreItem[]>([]);
  const [searchQuery, setSearchQuery] = useState<string>("");
  const [activeITSession, setActiveITSession] = useState<ActiveITSession | null>(null);
  const [requestingStore, setRequestingStore] = useState<string | null>(null);
  const [copiedEndpoint, setCopiedEndpoint] = useState(false);

  // === Activity Logs ===
  const [logs, setLogs] = useState<LogItem[]>([]);
  const logsEndRef = useRef<HTMLDivElement>(null);

  const addLog = (message: string, level: LogItem["level"] = "info", mode: LogItem["mode"] = "agent") => {
    const now = new Date();
    const timeStr = now.toTimeString().split(" ")[0] + "." + String(now.getMilliseconds()).padStart(3, "0");
    setLogs((prev) => [...prev.slice(-99), { id: Math.random().toString(), time: timeStr, message, level, mode }]);
  };

  useEffect(() => {
    // 0. Muat konfigurasi dari Rust / disk
    invoke<AppConfig>("get_app_config")
      .then((cfg) => {
        setConfig(cfg);
        setTempConfig(cfg);
        if (cfg.relay_base_url) {
          addLog(`Config dimuat dari disk: ${cfg.relay_base_url}`, "info", "agent");
        } else {
          addLog("Belum ada konfigurasi tersimpan. Silakan atur di menu Pengaturan (⚙️).", "warn", "agent");
          setIsSettingsOpen(true);
        }
      })
      .catch((err) => addLog(`Gagal muat config: ${err}`, "error", "agent"));

    // 1. Listen status Mode Kasir (Agent)
    const unlistenAgentStatus = listen<any>("agent:status", (event) => {
      const p = event.payload;
      if (typeof p === "string") {
        setAgentStatus(p as ConnectionStatusType);
        if (p === "Registered") {
          setAgentStatusDetail("Online & Siap menerima remote");
          addLog(`[Kasir] Terdaftar di relay sebagai ${config.store_id}`, "success", "agent");
        } else if (p === "Connected") {
          setAgentStatusDetail("Terhubung ke relay server");
        } else if (p === "Connecting") {
          setAgentStatusDetail("Menghubungkan ke relay...");
        } else if (p === "Disconnected") {
          setAgentStatusDetail("Belum aktif / Belum diatur");
        }
      } else if (typeof p === "object" && p.Error) {
        setAgentStatus("Error");
        setAgentStatusDetail(p.Error);
        addLog(`[Kasir] Error: ${p.Error}`, "error", "agent");
      }
    });

    // 2. Listen permintaan remote masuk untuk Kasir
    const unlistenRequest = listen<RemoteRequestPayload>("remote:request", (event) => {
      const req = event.payload;
      addLog(`[Kasir] Permintaan remote dari IT: ${req.requester || "IT Support"} (Sesi: ${req.session_id})`, "warn", "agent");
      setPendingRequest(req);
    });

    // 3. Listen status Mode IT Support
    const unlistenITStatus = listen<string>("it:status", (event) => {
      const p = event.payload;
      setItStatus(p as ConnectionStatusType);
      if (p === "Authenticated") {
        setItStatusDetail("Online & Sinkronisasi toko");
        addLog(`[IT] Login sukses sebagai ${config.it_client_name}`, "success", "it");
      } else {
        setItStatusDetail(p);
      }
    });

    // 4. Listen daftar toko online/offline untuk IT Support
    const unlistenStores = listen<StoreItem[]>("it:stores", (event) => {
      setStores(event.payload);
      addLog(`[IT] Daftar toko diperbarui: ${event.payload.length} toko`, "info", "it");
    });

    // 5. Listen respon hasil request remote IT
    const unlistenRemoteResult = listen<{ session_id: string; accepted: boolean }>("it:remote_result", (event) => {
      setRequestingStore(null);
      if (event.payload.accepted) {
        addLog(`[IT] Kasir MENYETUJUI remote (Sesi: ${event.payload.session_id})`, "success", "it");
      } else {
        addLog(`[IT] Kasir MENOLAK permintaan remote.`, "warn", "it");
      }
    });

    // 6. Listen sesi IT dimulai
    const unlistenSessionStarted = listen<ActiveITSession>("it:session_started", (event) => {
      setActiveITSession(event.payload);
      addLog(`[IT] RDP Bridge aktif di ${event.payload.local_address}. Buka RDP Client sekarang!`, "success", "it");
    });

    // 7. Listen sesi IT ditutup
    const unlistenSessionClosed = listen<any>("it:session_closed", () => {
      setActiveITSession(null);
      addLog(`[IT] Sesi remote telah ditutup.`, "info", "it");
    });

    // 8. Listen tunnel close untuk kasir
    const unlistenKasirTunnelClose = listen<any>("tunnel:close", (event) => {
      addLog(`[Kasir] Sesi tunnel ditutup (${event.payload || ""})`, "info", "agent");
      setActiveKasirSession(null);
    });

    // 9. Listen config updated event
    const unlistenConfigUpdated = listen<AppConfig>("config:updated", (event) => {
      setConfig(event.payload);
      addLog("Konfigurasi diperbarui & disimpan ke disk.", "success", "agent");
    });

    return () => {
      unlistenAgentStatus.then((fn) => fn());
      unlistenRequest.then((fn) => fn());
      unlistenITStatus.then((fn) => fn());
      unlistenStores.then((fn) => fn());
      unlistenRemoteResult.then((fn) => fn());
      unlistenSessionStarted.then((fn) => fn());
      unlistenSessionClosed.then((fn) => fn());
      unlistenKasirTunnelClose.then((fn) => fn());
      unlistenConfigUpdated.then((fn) => fn());
    };
  }, []);

  useEffect(() => {
    logsEndRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [logs]);

  // === Save Settings to Disk ===
  const handleSaveConfig = async () => {
    setIsSavingConfig(true);
    try {
      await invoke("save_app_config", { newConfig: tempConfig });
      setConfig(tempConfig);
      setIsSettingsOpen(false);
      addLog("Pengaturan berhasil disimpan & diterapkan langsung.", "success", activeMode);
    } catch (err) {
      addLog(`Gagal menyimpan pengaturan: ${err}`, "error", activeMode);
    } finally {
      setIsSavingConfig(false);
    }
  };

  const handleClearForm = () => {
    setTempConfig({
      relay_base_url: "",
      store_id: "",
      store_token: "",
      rdp_target_addr: "127.0.0.1:3389",
      it_client_name: "",
      it_token: "",
      it_listen_port: 3390,
    });
  };

  // === Actions Kasir ===
  const handleKasirResponse = async (accepted: boolean) => {
    if (!pendingRequest?.session_id) return;
    try {
      await invoke("respond_remote_request", {
        sessionId: pendingRequest.session_id,
        accepted,
      });

      if (accepted) {
        addLog(`[Kasir] Persetujuan remote DIIZINKAN untuk: ${pendingRequest.requester || "IT Support"}`, "success", "agent");
        setActiveKasirSession(pendingRequest.session_id);
      } else {
        addLog(`[Kasir] Persetujuan remote DITOLAK.`, "warn", "agent");
      }
    } catch (err) {
      addLog(`[Kasir] Gagal respon approval: ${err}`, "error", "agent");
    } finally {
      setPendingRequest(null);
    }
  };

  // === Actions IT Support ===
  const handleRequestRemote = async (targetStoreId: string) => {
    setRequestingStore(targetStoreId);
    addLog(`[IT] Mengirim permintaan remote ke ${targetStoreId}...`, "info", "it");
    try {
      await invoke("it_request_remote", { storeId: targetStoreId });
    } catch (err) {
      addLog(`[IT] Gagal request remote: ${err}`, "error", "it");
      setRequestingStore(null);
    }
  };

  const handleDisconnectIT = async () => {
    try {
      await invoke("it_disconnect_session");
      setActiveITSession(null);
      addLog("[IT] Memutuskan sesi remote...", "info", "it");
    } catch (err) {
      addLog(`[IT] Gagal disconnect: ${err}`, "error", "it");
    }
  };

  const handleCopyEndpoint = (text: string) => {
    navigator.clipboard.writeText(text);
    setCopiedEndpoint(true);
    setTimeout(() => setCopiedEndpoint(false), 2000);
  };

  // Filtered store list
  const filteredStores = stores.filter((s) =>
    s.store_id.toLowerCase().includes(searchQuery.toLowerCase())
  );

  const isConfigured = activeMode === "agent"
    ? (config.relay_base_url && config.store_id && config.store_token)
    : (config.relay_base_url && config.it_client_name && config.it_token);

  return (
    <div className="app-container">
      {/* Top Header */}
      <header className="app-header">
        <div className="brand-section">
          <div className={`brand-logo ${activeMode === "agent" ? "agent" : "controller"}`}>
            {activeMode === "agent" ? <Desktop size={20} weight="bold" /> : <Wrench size={20} weight="bold" />}
          </div>
          <div className="brand-info">
            <h1>{activeMode === "agent" ? "Kasir RDP Agent" : "IT Remote Controller"}</h1>
            <p>
              {activeMode === "agent"
                ? `ID Toko: ${config.store_id || "(Belum diatur)"}`
                : `Operator: ${config.it_client_name || "(Belum diatur)"}`}
            </p>
          </div>
        </div>

        {/* Mode Switcher Tabs */}
        <div className="mode-switcher">
          <button
            className={`mode-tab ${activeMode === "agent" ? "active agent" : ""}`}
            onClick={() => setActiveMode("agent")}
          >
            <Desktop size={15} /> Mode Kasir
          </button>
          <button
            className={`mode-tab ${activeMode === "it" ? "active controller" : ""}`}
            onClick={() => setActiveMode("it")}
          >
            <Wrench size={15} /> Mode IT Support
          </button>
        </div>

        {/* Status Pill & Settings Button */}
        <div className="header-status">
          <div
            className={`status-pill ${activeMode === "agent" ? agentStatus.toLowerCase() : itStatus.toLowerCase()}`}
            title={activeMode === "agent" ? agentStatusDetail : itStatusDetail}
          >
            <span className="status-dot"></span>
            <span>
              {!isConfigured
                ? "Belum Dikonfigurasi"
                : activeMode === "agent"
                ? agentStatus === "Registered" ? "Online / Siap" : agentStatus
                : itStatus === "Authenticated" ? "IT Online" : itStatus}
            </span>
          </div>

          <button
            className="btn-ghost-sm"
            onClick={() => {
              setTempConfig(config);
              setIsSettingsOpen(true);
            }}
            title="Buka Pengaturan Kredensial & URL Relay"
            style={{ padding: "6px 8px" }}
          >
            <Gear size={18} />
          </button>
        </div>
      </header>

      {/* VIEW 1: MODE KASIR (AGENT) */}
      {activeMode === "agent" && (
        <main className="dashboard-grid">
          <section className="card">
            <div className="card-header">
              <div className="card-title-group">
                <Broadcast className="card-icon" weight="duotone" />
                <span className="card-title">Relay Server</span>
              </div>
              <PlugsConnected size={16} color={agentStatus === "Registered" ? "var(--accent-emerald)" : "var(--text-muted)"} />
            </div>
            <div className="card-body">
              <div className="card-value">
                {config.relay_base_url ? (agentStatus === "Registered" ? "Terhubung" : agentStatus) : "Belum Diatur"}
              </div>
              <p className="card-subtext" title={config.relay_base_url || "Belum ada URL relay"}>
                {config.relay_base_url || "Atur di Pengaturan (⚙️)"}
              </p>
            </div>
          </section>

          <section className="card">
            <div className="card-header">
              <div className="card-title-group">
                <Storefront className="card-icon" weight="duotone" />
                <span className="card-title">Port RDP Lokal</span>
              </div>
              <ShieldCheck size={16} color="var(--accent-emerald)" />
            </div>
            <div className="card-body">
              <div className="card-value">{config.rdp_target_addr || "127.0.0.1:3389"}</div>
              <p className="card-subtext">
                {activeKasirSession ? `Sesi aktif: ${activeKasirSession}` : "Standby (Menunggu remote)"}
              </p>
            </div>
          </section>

          <section className="card">
            <div className="card-header">
              <div className="card-title-group">
                <ShieldCheck className="card-icon" weight="duotone" />
                <span className="card-title">Izin Remote</span>
              </div>
              <span style={{ fontSize: "0.75rem", color: isConfigured ? "var(--accent-emerald)" : "var(--text-muted)", fontWeight: 600 }}>
                {isConfigured ? "Aktif" : "Menunggu Setup"}
              </span>
            </div>
            <div className="card-body">
              <div className="card-value">Popup Kasir</div>
              <p className="card-subtext">Wajib persetujuan manual</p>
            </div>
          </section>
        </main>
      )}

      {/* VIEW 2: MODE IT SUPPORT (CONTROLLER) */}
      {activeMode === "it" && (
        <div className="it-section">
          {/* Active Session Banner (When Remote Connected) */}
          {activeITSession && (
            <div className="active-session-banner">
              <div className="banner-left">
                <div className="banner-icon">
                  <ArrowSquareOut weight="bold" />
                </div>
                <div className="banner-content">
                  <h3>Sesi Remote Aktif! Sambungkan RDP Client</h3>
                  <p>Buka Microsoft Remote Desktop / mstsc dan hubungkan ke alamat berikut:</p>
                  <div className="endpoint-tag">
                    <span>{activeITSession.local_address}</span>
                  </div>
                </div>
              </div>
              <div className="action-buttons">
                <button
                  className="btn btn-secondary btn-sm"
                  onClick={() => handleCopyEndpoint(activeITSession.local_address)}
                >
                  <Copy size={14} /> {copiedEndpoint ? "Tersalin!" : "Salin Alamat"}
                </button>
                <button className="btn btn-danger btn-sm" onClick={handleDisconnectIT}>
                  <Power size={14} /> Putuskan Sesi
                </button>
              </div>
            </div>
          )}

          {/* Store List Card */}
          <div className="store-list-container">
            <div className="store-list-header">
              <h2>
                <Storefront size={18} weight="bold" /> Daftar Toko Cabang ({filteredStores.length})
              </h2>
              <input
                type="text"
                className="search-input"
                placeholder="Cari ID Toko..."
                value={searchQuery}
                onChange={(e) => setSearchQuery(e.target.value)}
              />
            </div>

            <div className="store-grid">
              {!isConfigured ? (
                <div style={{ color: "var(--accent-amber)", fontSize: "0.82rem", padding: "16px" }}>
                  ⚠️ Operator IT atau Token belum diisi. Buka menu Pengaturan (⚙️) untuk memulai.
                </div>
              ) : filteredStores.length === 0 ? (
                <div style={{ color: "var(--text-dim)", fontSize: "0.82rem", padding: "16px" }}>
                  {stores.length === 0 ? "Belum ada toko yang terhubung ke relay server." : "Toko tidak ditemukan."}
                </div>
              ) : (
                filteredStores.map((s) => (
                  <div key={s.store_id} className={`store-item ${s.online ? "online" : "offline"}`}>
                    <div>
                      <div className="store-name">{s.store_id}</div>
                      <div className="store-status-text">
                        {s.online ? "🟢 Online / Siap" : "⚪ Offline"}
                      </div>
                    </div>

                    <button
                      className="btn btn-primary-blue btn-sm"
                      disabled={!s.online || requestingStore === s.store_id || !!activeITSession}
                      onClick={() => handleRequestRemote(s.store_id)}
                    >
                      {requestingStore === s.store_id ? "Meminta..." : "Minta Remote"}
                    </button>
                  </div>
                ))
              )}
            </div>
          </div>
        </div>
      )}

      {/* Monospace Audit & Activity Feed */}
      <section className="terminal-section">
        <div className="terminal-header">
          <div className="terminal-header-title">
            <Terminal size={15} weight="bold" />
            <span>Activity Stream ({activeMode === "agent" ? "Kasir Agent" : "IT Controller"})</span>
          </div>
          <div className="terminal-controls">
            <button className="btn-ghost-sm" onClick={() => setLogs([])} title="Bersihkan log">
              <Trash size={13} /> Clear
            </button>
          </div>
        </div>

        <div className="terminal-logs">
          {logs.length === 0 ? (
            <div className="log-entry" style={{ color: "var(--text-dim)" }}>
              <span>Menunggu aktivitas jaringan...</span>
            </div>
          ) : (
            logs.map((log) => (
              <div key={log.id} className="log-entry">
                <span className="log-time">[{log.time}]</span>
                <span className={`log-msg ${log.level}`}>{log.message}</span>
              </div>
            ))
          )}
          <div ref={logsEndRef} />
        </div>
      </section>

      {/* Footer Bar */}
      <footer className="action-bar">
        <div className="action-bar-info">
          <ShieldCheck size={15} color="var(--accent-emerald)" />
          <span>WebSocket Tunneling • 100% Dynamic Config</span>
        </div>
        <div className="action-buttons">
          <button
            className="btn btn-secondary btn-sm"
            onClick={async () => {
              const res = await invoke<string>("ping");
              addLog(`IPC Ping response: ${res}`, "success", activeMode);
            }}
          >
            <ArrowsClockwise size={13} /> Ping Core
          </button>
          {activeMode === "agent" && isConfigured && (
            <button
              className="btn btn-secondary btn-sm"
              onClick={() => {
                setPendingRequest({
                  session_id: "sim-" + Math.floor(Math.random() * 10000),
                  requester: "IT Support - Pratama (Simulasi)",
                  store_id: config.store_id || "Toko-Kasir",
                });
              }}
            >
              Tes Approval Kasir
            </button>
          )}
        </div>
      </footer>

      {/* MODAL 1: Approval Kasir (When IT requests remote access) */}
      {pendingRequest && (
        <div className="modal-backdrop">
          <div className="approval-modal" role="dialog" aria-modal="true">
            <div className="modal-header-icon">
              <WarningCircle weight="bold" />
            </div>

            <div className="modal-title-group">
              <h2>Permintaan Akses Remote</h2>
              <p>Tim IT Support meminta izin untuk mengakses layar & sistem PC kasir ini.</p>
            </div>

            <div className="modal-details">
              <div className="detail-row">
                <span className="detail-label">Pemohon (IT):</span>
                <span className="detail-value">{pendingRequest.requester || "IT Support Helpdesk"}</span>
              </div>
              <div className="detail-row">
                <span className="detail-label">ID Toko:</span>
                <span className="detail-value">{config.store_id}</span>
              </div>
              <div className="detail-row">
                <span className="detail-label">Session ID:</span>
                <span className="detail-value">{pendingRequest.session_id}</span>
              </div>
            </div>

            <div className="modal-actions">
              <button className="btn btn-danger" onClick={() => handleKasirResponse(false)}>
                <XCircle size={17} weight="bold" /> Tolak
              </button>
              <button className="btn btn-primary-emerald" onClick={() => handleKasirResponse(true)}>
                <CheckCircle size={17} weight="bold" /> Izinkan Akses
              </button>
            </div>
          </div>
        </div>
      )}

      {/* MODAL 2: Settings / Pengaturan Kredensial & Endpoint Bebas Kustom */}
      {isSettingsOpen && (
        <div className="modal-backdrop">
          <div className="settings-modal" role="dialog" aria-modal="true">
            <div className="settings-header">
              <h2>
                <Gear size={20} weight="bold" /> Pengaturan Endpoint & Kredensial
              </h2>
              <button className="btn-ghost-sm" onClick={() => setIsSettingsOpen(false)}>
                <XCircle size={18} />
              </button>
            </div>

            {/* Relay Config */}
            <div className="form-group">
              <label className="form-label">Relay Server URL (Bebas diisi server VPS apa saja)</label>
              <input
                type="text"
                className="form-input"
                value={tempConfig.relay_base_url}
                onChange={(e) => setTempConfig({ ...tempConfig, relay_base_url: e.target.value })}
                placeholder="Contoh: wss://relay.perusahaananda.com atau ws://192.168.1.100:8080"
              />
            </div>

            {/* Kasir Config */}
            <div className="settings-section-title">🏪 Pengaturan Mode Kasir (Agent Host)</div>
            <div className="form-grid-2">
              <div className="form-group">
                <label className="form-label">ID Toko (Store ID)</label>
                <input
                  type="text"
                  className="form-input"
                  value={tempConfig.store_id}
                  onChange={(e) => setTempConfig({ ...tempConfig, store_id: e.target.value })}
                  placeholder="Contoh: store-bdg-01, kasir-jogja-01"
                />
              </div>
              <div className="form-group">
                <div style={{ display: "flex", justifyContent: "space-between" }}>
                  <label className="form-label">Token Toko</label>
                  <button
                    type="button"
                    onClick={() => setShowStoreToken(!showStoreToken)}
                    style={{ background: "none", border: "none", color: "var(--text-muted)", cursor: "pointer", fontSize: "0.75rem", display: "flex", alignItems: "center", gap: "4px" }}
                  >
                    {showStoreToken ? <EyeSlash size={13} /> : <Eye size={13} />} {showStoreToken ? "Sembunyikan" : "Lihat"}
                  </button>
                </div>
                <input
                  type={showStoreToken ? "text" : "password"}
                  className="form-input"
                  value={tempConfig.store_token}
                  onChange={(e) => setTempConfig({ ...tempConfig, store_token: e.target.value })}
                  placeholder="Masukkan token rahasia toko..."
                />
              </div>
            </div>
            <div className="form-group">
              <label className="form-label">Alamat & Port RDP Kasir Lokal</label>
              <input
                type="text"
                className="form-input"
                value={tempConfig.rdp_target_addr}
                onChange={(e) => setTempConfig({ ...tempConfig, rdp_target_addr: e.target.value })}
                placeholder="127.0.0.1:3389"
              />
            </div>

            {/* IT Support Config */}
            <div className="settings-section-title it">🛠️ Pengaturan Mode IT Support (Controller)</div>
            <div className="form-grid-2">
              <div className="form-group">
                <label className="form-label">Nama Akun Operator IT</label>
                <input
                  type="text"
                  className="form-input"
                  value={tempConfig.it_client_name}
                  onChange={(e) => setTempConfig({ ...tempConfig, it_client_name: e.target.value })}
                  placeholder="Contoh: itsupport-01, tech-admin"
                />
              </div>
              <div className="form-group">
                <div style={{ display: "flex", justifyContent: "space-between" }}>
                  <label className="form-label">Token Operator IT</label>
                  <button
                    type="button"
                    onClick={() => setShowITToken(!showITToken)}
                    style={{ background: "none", border: "none", color: "var(--text-muted)", cursor: "pointer", fontSize: "0.75rem", display: "flex", alignItems: "center", gap: "4px" }}
                  >
                    {showITToken ? <EyeSlash size={13} /> : <Eye size={13} />} {showITToken ? "Sembunyikan" : "Lihat"}
                  </button>
                </div>
                <input
                  type={showITToken ? "text" : "password"}
                  className="form-input"
                  value={tempConfig.it_token}
                  onChange={(e) => setTempConfig({ ...tempConfig, it_token: e.target.value })}
                  placeholder="Masukkan token rahasia IT..."
                />
              </div>
            </div>
            <div className="form-group">
              <label className="form-label">Local Listen Port untuk RDP Client</label>
              <input
                type="number"
                className="form-input"
                value={tempConfig.it_listen_port}
                onChange={(e) => setTempConfig({ ...tempConfig, it_listen_port: parseInt(e.target.value) || 3390 })}
                placeholder="3390"
              />
            </div>

            <div className="settings-footer">
              <button
                type="button"
                className="btn btn-secondary"
                onClick={handleClearForm}
                title="Kosongkan semua form isian"
              >
                <Broom size={14} /> Kosongkan Form
              </button>
              <div style={{ display: "flex", gap: "8px" }}>
                <button className="btn btn-secondary" onClick={() => setIsSettingsOpen(false)}>
                  Batal
                </button>
                <button
                  className="btn btn-primary-emerald"
                  onClick={handleSaveConfig}
                  disabled={isSavingConfig}
                >
                  <FloppyDisk size={16} weight="bold" /> {isSavingConfig ? "Menyimpan..." : "Simpan & Terapkan"}
                </button>
              </div>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

export default App;
