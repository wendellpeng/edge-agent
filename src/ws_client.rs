//! Cloud HTTP polling client.
//!
//! The agent polls the Java backend configured on the Access Configuration page,
//! authenticates with the configured account/password (HTTP Basic, plus optional
//! portal gateway token), and pulls downlink commands (capture / get_tools / ping /
//! get_status). Results are posted back to the command ack endpoint.
//!
//! Poll request:
//!   GET {base}/edgeAgent/commands/poll?warehouseCode=WH001&clientId=edge-agent-xxx
//! Poll response:
//!   {"code":200,"data":{"commands":[
//!     {"type":"capture","command_id":"cap-1","tool_id":2,
//!      "upload_url":"https://cloud/.../edgeAgent/uploads"}
//!   ]}}
//!
//! Ack request:
//!   POST {base}/edgeAgent/commands/ack   body: snapshot_result / tools / status JSON
//! Heartbeat request:
//!   POST {base}/edgeAgent/heartbeat      body: {client_id, warehouse_code, version, tool_count}

use crate::api::tool::fetch_snapshot;
use crate::console_log as clog;
use crate::db::db_path;
use crate::models::Tool;
use base64::{engine::general_purpose::STANDARD, Engine};
use chrono::Local;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;
use url::Url;

const POLL_INTERVAL_SECS: u64 = 3;
const HEARTBEAT_SECS: u64 = 30;
const HTTP_TIMEOUT_SECS: u64 = 25;
const RETRY_MIN_SECS: u64 = 3;
const RETRY_MAX_SECS: u64 = 30;
const CHECK_INTERVAL_MS: u64 = 400;

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct AccessConfig {
    /// 云端 HTTP API 基址（由网关地址自动推导；兼容历史 ws(s):// 值，加载时自动归一化为 http(s)）
    #[serde(default)]
    pub ws_url: String,
    /// 后端 Basic 校验账号；留空时使用默认 edge_agent / edge_agent_2026
    #[serde(default)]
    pub account: String,
    #[serde(default)]
    pub password: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default = "default_enabled")]
    pub blur_enabled: bool,
    /// 复用门户网关登录机制（账号密码 -> sessionId -> x-user-token）
    #[serde(default)]
    pub gateway_login_enabled: bool,
    /// 网关地址（门户网关 API 基址，如 https://paas-portal.sgptest.zoomlion.com/api）
    #[serde(default)]
    pub gateway_api_base: String,
    #[serde(default)]
    pub gateway_account: String,
    #[serde(default)]
    pub gateway_password: String,
    /// 仓库编码，用于 poll/heartbeat 归属
    #[serde(default)]
    pub warehouse_code: String,
}

/// 后端 Basic 默认账号（与 zvos-abroad-wms 的 edge.agent.account/password 默认值一致）
const DEFAULT_BASIC_ACCOUNT: &str = "edge_agent";
const DEFAULT_BASIC_PASSWORD: &str = "edge_agent_2026";

fn default_enabled() -> bool { true }

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct WsStatus {
    pub state: String,
    pub connected: bool,
    pub server_url: String,
    pub connected_at: Option<String>,
    pub last_heartbeat: Option<String>,
    pub last_error: Option<String>,
    pub reconnect_in_secs: Option<u64>,
    pub messages_sent: u64,
    pub messages_received: u64,
}

impl Default for WsStatus {
    fn default() -> Self {
        WsStatus {
            state: "disconnected".to_string(),
            connected: false,
            server_url: String::new(),
            connected_at: None,
            last_heartbeat: None,
            last_error: None,
            reconnect_in_secs: None,
            messages_sent: 0,
            messages_received: 0,
        }
    }
}

fn get_setting(conn: &Connection, key: &str) -> String {
    conn.query_row(
        "SELECT value FROM settings WHERE key = ?1",
        [key],
        |row| row.get(0),
    )
    .unwrap_or_default()
}

pub fn load_config() -> AccessConfig {
    let cfg = AccessConfig {
        ws_url: String::new(),
        account: String::new(),
        password: String::new(),
        enabled: true,
        blur_enabled: true,
        gateway_login_enabled: false,
        gateway_api_base: String::new(),
        gateway_account: String::new(),
        gateway_password: String::new(),
        warehouse_code: String::new(),
    };
    match Connection::open(db_path()) {
        Ok(conn) => AccessConfig {
            ws_url: get_setting(&conn, "ws_url"),
            account: get_setting(&conn, "ws_account"),
            password: get_setting(&conn, "ws_password"),
            enabled: get_setting(&conn, "ws_enabled") != "false",
            blur_enabled: get_setting(&conn, "ws_blur_enabled") != "false",
            gateway_login_enabled: get_setting(&conn, "ws_gateway_login_enabled") == "true",
            gateway_api_base: get_setting(&conn, "ws_gateway_api_base"),
            gateway_account: get_setting(&conn, "ws_gateway_account"),
            gateway_password: get_setting(&conn, "ws_gateway_password"),
            warehouse_code: get_setting(&conn, "ws_warehouse_code"),
        },
        Err(e) => {
            log::error!("读取接入配置失败: {}", e);
            cfg
        }
    }
}

pub fn save_config(cfg: &AccessConfig) -> Result<(), String> {
    let conn = Connection::open(db_path()).map_err(|e| e.to_string())?;
    let now = Local::now().to_rfc3339();
    for (key, value) in [
        ("ws_url", cfg.ws_url.as_str()),
        ("ws_account", cfg.account.as_str()),
        ("ws_password", cfg.password.as_str()),
        ("ws_enabled", if cfg.enabled { "true" } else { "false" }),
        ("ws_blur_enabled", if cfg.blur_enabled { "true" } else { "false" }),
        ("ws_gateway_login_enabled", if cfg.gateway_login_enabled { "true" } else { "false" }),
        ("ws_gateway_api_base", cfg.gateway_api_base.as_str()),
        ("ws_gateway_account", cfg.gateway_account.as_str()),
        ("ws_gateway_password", cfg.gateway_password.as_str()),
        ("ws_warehouse_code", cfg.warehouse_code.as_str()),
    ] {
        conn.execute(
            "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
            rusqlite::params![key, value, now],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// 归一化云端 HTTP 基址：接受 http/https/ws/wss，ws(s) 转为 http(s)，
/// 兼容历史地址末尾的 /edge-agent/ws 与查询串，去掉尾部斜杠。
pub fn validate_ws_url(raw: &str) -> Result<Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Cloud API base URL is required".to_string());
    }
    let mut parsed = Url::parse(trimmed).map_err(|e| format!("Invalid Cloud API URL: {}", e))?;
    let scheme = match parsed.scheme() {
        "ws" | "http" => "http",
        "wss" | "https" => "https",
        other => return Err(format!("URL must start with http:// or https:// (got {})", other)),
    };
    let _ = parsed.set_scheme(scheme);
    parsed.set_query(None);
    parsed.set_fragment(None);
    let path = parsed.path().trim_end_matches('/').to_string();
    let path = path
        .strip_suffix("/edge-agent/ws")
        .or_else(|| path.strip_suffix("/edgeAgent/ws"))
        .unwrap_or(&path)
        .trim_end_matches('/')
        .to_string();
    let _ = parsed.set_path(&path);
    if parsed.host_str().is_none() {
        return Err("Cloud API URL has no host".to_string());
    }
    Ok(parsed)
}

struct Inner {
    config: AccessConfig,
    status: WsStatus,
    generation: u64,
    poll_alive: bool,
    reconnect_at: Option<Instant>,
    fail_count: u32,
}

pub struct WsManager {
    inner: Arc<Mutex<Inner>>,
    gateway_auth: crate::gateway_auth::GatewayAuth,
    http: reqwest::Client,
}

impl WsManager {
    pub fn new() -> Self {
        let config = load_config();
        let should_poll = config.enabled && !config.ws_url.is_empty();
        WsManager {
            gateway_auth: crate::gateway_auth::GatewayAuth::new(),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(HTTP_TIMEOUT_SECS))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            inner: Arc::new(Mutex::new(Inner {
                config: config.clone(),
                status: WsStatus {
                    state: if should_poll { "connecting".to_string() } else { "disconnected".to_string() },
                    server_url: config.ws_url.clone(),
                    ..Default::default()
                },
                generation: 0,
                poll_alive: false,
                reconnect_at: if should_poll { Some(Instant::now()) } else { None },
                fail_count: 0,
            })),
        }
    }

    pub async fn get_config(&self) -> AccessConfig {
        self.inner.lock().await.config.clone()
    }

    pub async fn get_status(&self) -> WsStatus {
        let mut inner = self.inner.lock().await;
        if let Some(at) = inner.reconnect_at {
            let left = at.saturating_duration_since(Instant::now()).as_secs();
            inner.status.reconnect_in_secs = if left > 0 { Some(left) } else { None };
        } else {
            inner.status.reconnect_in_secs = None;
        }
        inner.status.clone()
    }

    pub async fn update_config(&self, cfg: AccessConfig) -> Result<(), String> {
        // 新配置只需要「网关地址 + 账号 + 密码」：网关地址同时决定登录入口和 WMS 业务基址
        let (gateway_api_base, cloud_base) = if !cfg.gateway_api_base.trim().is_empty() {
            if cfg.gateway_account.trim().is_empty() || cfg.gateway_password.is_empty() {
                return Err("Gateway account and password are required".to_string());
            }
            crate::gateway_auth::resolve_gateway_address(&cfg.gateway_api_base)?
        } else if !cfg.ws_url.trim().is_empty() {
            // 兼容旧配置/旧接口调用：直接给云端 API 基址
            let parsed = validate_ws_url(&cfg.ws_url)?;
            (
                cfg.gateway_api_base.trim().to_string(),
                parsed.to_string().trim_end_matches('/').to_string(),
            )
        } else {
            return Err("Gateway address is required".to_string());
        };
        let parsed_cloud = validate_ws_url(&cloud_base)?;
        let normalized = AccessConfig {
            ws_url: parsed_cloud.to_string().trim_end_matches('/').to_string(),
            account: cfg.account.trim().to_string(),
            password: cfg.password,
            enabled: cfg.enabled,
            blur_enabled: cfg.blur_enabled,
            gateway_login_enabled: !gateway_api_base.is_empty(),
            gateway_api_base,
            gateway_account: cfg.gateway_account.trim().to_string(),
            gateway_password: cfg.gateway_password,
            warehouse_code: cfg.warehouse_code.trim().to_string(),
        };
        save_config(&normalized)?;
        self.gateway_auth.invalidate().await;

        let mut inner = self.inner.lock().await;
        inner.config = normalized.clone();
        inner.generation += 1;
        inner.poll_alive = false;
        inner.fail_count = 0;
        inner.status = WsStatus {
            state: if normalized.enabled { "connecting".to_string() } else { "disconnected".to_string() },
            connected: false,
            server_url: normalized.ws_url.clone(),
            last_error: None,
            ..Default::default()
        };
        inner.reconnect_at = if normalized.enabled { Some(Instant::now()) } else { None };
        log::info!(
            "接入配置已保存，网关: {} -> 云端 API: {}",
            normalized.gateway_api_base,
            normalized.ws_url
        );
        clog::info("system", "接入配置已保存", Some(json!({
            "gateway_api_base": normalized.gateway_api_base,
            "ws_url": normalized.ws_url,
            "gateway_account": normalized.gateway_account,
            "warehouse_code": normalized.warehouse_code,
            "enabled": normalized.enabled,
            "blur_enabled": normalized.blur_enabled,
        })));
        Ok(())
    }

    pub async fn reconnect(&self) {
        let mut inner = self.inner.lock().await;
        inner.generation += 1;
        inner.poll_alive = false;
        inner.fail_count = 0;
        inner.status.state = "connecting".to_string();
        inner.status.connected = false;
        inner.status.last_error = None;
        inner.reconnect_at = if inner.config.enabled && !inner.config.ws_url.is_empty() {
            Some(Instant::now())
        } else {
            None
        };
    }

    async fn is_current(&self, gen: u64) -> bool {
        self.inner.lock().await.generation == gen
    }

    async fn schedule_retry(&self, gen: u64, error: String) {
        let mut inner = self.inner.lock().await;
        if inner.generation != gen {
            return;
        }
        inner.fail_count = inner.fail_count.saturating_add(1);
        let backoff = RETRY_MIN_SECS.saturating_mul(1u64 << (inner.fail_count - 1).min(4))
            .min(RETRY_MAX_SECS);
        inner.status.state = "disconnected".to_string();
        inner.status.connected = false;
        inner.status.connected_at = None;
        inner.status.last_error = Some(error.clone());
        inner.reconnect_at = Some(Instant::now() + Duration::from_secs(backoff));
        inner.poll_alive = false;
        log::warn!("云端轮询中断: {}，{} 秒后重试", error, backoff);
        clog::error("poll", format!("轮询中断: {}", error), Some(json!({
            "backoff_secs": backoff,
            "fail_count": inner.fail_count,
            "server_url": inner.config.ws_url,
        })));
    }

    pub async fn spawn(self: Arc<Self>) {
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(CHECK_INTERVAL_MS)).await;
                let spawn_info = {
                    let mut inner = self.inner.lock().await;
                    if inner.poll_alive {
                        continue;
                    }
                    let due = match inner.reconnect_at {
                        Some(at) => Instant::now() >= at,
                        None => false,
                    };
                    if !due || !inner.config.enabled || inner.config.ws_url.is_empty() {
                        if !inner.config.enabled || inner.config.ws_url.is_empty() {
                            inner.status.state = "disconnected".to_string();
                            inner.status.connected = false;
                            inner.status.reconnect_in_secs = None;
                        }
                        continue;
                    }
                    inner.poll_alive = true;
                    inner.reconnect_at = None;
                    inner.status.state = "connecting".to_string();
                    (inner.generation, inner.config.clone())
                };
                let manager = self.clone();
                tokio::spawn(async move {
                    manager.poll_task(spawn_info.0, spawn_info.1).await;
                });
            }
        });
    }

    /// 按单个请求的方法、URL、请求体生成网关鉴权头（含 x-sign 签名）
    async fn build_headers(
        &self,
        cfg: &AccessConfig,
        method: &str,
        url: &url::Url,
        body: &str,
    ) -> Result<HeaderMap, String> {
        let mut headers = HeaderMap::new();
        headers.insert("User-Agent", HeaderValue::from_static(
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0 Safari/537.36"
        ));
        {
            // 单配置模式下不再要求填后端 Basic 账号，留空回落到后端默认账号
            let (basic_account, basic_password) = if cfg.account.trim().is_empty() {
                (DEFAULT_BASIC_ACCOUNT, DEFAULT_BASIC_PASSWORD)
            } else {
                (cfg.account.trim(), cfg.password.as_str())
            };
            let basic = STANDARD.encode(format!("{}:{}", basic_account, basic_password));
            headers.insert("Authorization", HeaderValue::from_str(&format!("Basic {}", basic))
                .map_err(|e| e.to_string())?);
        }
        if cfg.gateway_login_enabled {
            match self.gateway_auth.token(cfg, false).await {
                Ok(Some(token)) => {
                    let wc = self.gateway_auth.web_config(cfg, Some(&token)).await;
                    for (k, v) in crate::gateway_auth::gateway_headers(
                        &token, wc.as_ref(), method, url, body,
                    ) {
                        if let (Ok(name), Ok(val)) = (
                            HeaderName::from_bytes(k.as_bytes()),
                            HeaderValue::from_str(&v),
                        ) {
                            headers.insert(name, val);
                        }
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    clog::warn("gateway", format!("网关登录态获取失败: {}", e), Some(json!({
                        "gateway_api_base": crate::gateway_auth::gateway_api_base(cfg),
                        "gateway_account": cfg.gateway_account,
                        "request": format!("{} {}", method, url.path()),
                    })));
                }
            }
        }
        Ok(headers)
    }

    async fn poll_task(self: Arc<Self>, gen: u64, cfg: AccessConfig) {
        let base = match validate_ws_url(&cfg.ws_url) {
            Ok(u) => u.to_string().trim_end_matches('/').to_string(),
            Err(e) => {
                self.schedule_retry(gen, e).await;
                return;
            }
        };
        let client_id = format!("edge-agent-{}", machine_id());
        let poll_url = format!("{}/edgeAgent/commands/poll", base);
        let ack_url = format!("{}/edgeAgent/commands/ack", base);
        let heartbeat_url = format!("{}/edgeAgent/heartbeat", base);
        let mut last_heartbeat = Instant::now() - Duration::from_secs(HEARTBEAT_SECS);
        let mut last_poll_log = Instant::now() - Duration::from_secs(60);
        clog::info("system", "开始轮询后端指令", Some(json!({
            "poll_url": poll_url,
            "ack_url": ack_url,
            "client_id": client_id,
            "warehouse_code": cfg.warehouse_code,
            "gateway_login": cfg.gateway_login_enabled,
            "gateway_api_base": cfg.gateway_api_base,
            "version": env!("CARGO_PKG_VERSION"),
        })));

        loop {
            if !self.is_current(gen).await {
                let mut inner = self.inner.lock().await;
                if inner.generation == gen {
                    inner.poll_alive = false;
                }
                return;
            }

            if cfg.gateway_login_enabled {
                if let Err(e) = self.gateway_auth.token(&cfg, false).await {
                    clog::error("gateway", format!("网关登录失败: {}", e), Some(json!({
                        "gateway_api_base": crate::gateway_auth::gateway_api_base(&cfg),
                        "gateway_account": cfg.gateway_account,
                    })));
                    self.schedule_retry(gen, format!("Gateway login failed: {}", e)).await;
                    return;
                }
            }

            let mut url = Url::parse(&poll_url).unwrap();
            {
                let mut q = url.query_pairs_mut();
                if !cfg.warehouse_code.trim().is_empty() {
                    q.append_pair("warehouseCode", cfg.warehouse_code.trim());
                }
                q.append_pair("clientId", &client_id);
                q.append_pair("version", env!("CARGO_PKG_VERSION"));
            }

            let headers = match self.build_headers(&cfg, "GET", &url, "").await {
                Ok(h) => h,
                Err(e) => {
                    self.schedule_retry(gen, format!("Build headers failed: {}", e)).await;
                    return;
                }
            };

            let resp = self.http.get(url.clone()).headers(headers.clone()).send().await;
            match resp {
                Ok(r) => {
                    let status = r.status();
                    if status == reqwest::StatusCode::UNAUTHORIZED {
                        self.handle_auth_failed(gen, "HTTP 401 Unauthorized").await;
                        tokio::time::sleep(Duration::from_secs(RETRY_MAX_SECS)).await;
                        continue;
                    }
                    let text = r.text().await.unwrap_or_default();
                    if !status.is_success() {
                        clog::error("poll", format!("GET /edgeAgent/commands/poll → HTTP {}", status), Some(json!({
                            "url": url.as_str(),
                            "method": "GET",
                            "request_headers": header_debug(&headers),
                            "status": status.as_u16(),
                            "response": short(&text),
                        })));
                        self.schedule_retry(gen, format!("Poll HTTP {}: {}", status, short(&text))).await;
                        return;
                    }
                    let payload = match parse_payload(&text) {
                        Ok(v) => v,
                        Err(e) => {
                            clog::error("poll", format!("轮询响应解析失败: {}", e), Some(json!({
                                "url": url.as_str(),
                                "status": status.as_u16(),
                                "response": short(&text),
                            })));
                            self.schedule_retry(gen, format!("Poll response invalid: {}", e)).await;
                            return;
                        }
                    };
                    if !self.is_current(gen).await {
                        continue;
                    }

                    let was_connected = {
                        let mut inner = self.inner.lock().await;
                        let prev = inner.status.connected;
                        if inner.generation == gen {
                            inner.fail_count = 0;
                            inner.status.state = "connected".to_string();
                            inner.status.connected = true;
                            inner.status.server_url = cfg.ws_url.clone();
                            inner.status.connected_at = Some(Local::now().to_rfc3339());
                            inner.status.last_heartbeat = Some(Local::now().to_rfc3339());
                            inner.status.last_error = None;
                            inner.reconnect_at = None;
                        }
                        prev
                    };
                    if !was_connected {
                        clog::success("poll", "轮询连接成功", Some(json!({
                            "url": url.as_str(),
                            "status": status.as_u16(),
                            "request_headers": header_debug(&headers),
                            "response": short(&text),
                        })));
                    }

                    let commands = payload.get("commands").and_then(|v| v.as_array()).cloned()
                        .unwrap_or_default();
                    if commands.is_empty() {
                        // 无指令的轮询很频繁，每分钟最多记录一条心跳式记录，避免刷屏
                        if last_poll_log.elapsed() >= Duration::from_secs(60) {
                            last_poll_log = Instant::now();
                            clog::info("poll", format!("GET /edgeAgent/commands/poll → HTTP {}（无指令）", status.as_u16()), Some(json!({
                                "url": url.as_str(),
                                "status": status.as_u16(),
                                "response": short(&text),
                            })));
                        }
                    } else {
                        last_poll_log = Instant::now();
                        clog::info("poll", format!("收到 {} 条指令", commands.len()), Some(json!({
                            "url": url.as_str(),
                            "status": status.as_u16(),
                            "commands": commands,
                        })));
                    }
                    for cmd in commands {
                        {
                            let mut inner = self.inner.lock().await;
                            if inner.generation == gen {
                                inner.status.messages_received += 1;
                            }
                        }
                        let manager = self.clone();
                        let ack_url = ack_url.clone();
                        let cfg = cfg.clone();
                        let base = base.clone();
                        let client_id = client_id.clone();
                        tokio::spawn(async move {
                            manager.dispatch_command(gen, cmd, cfg, base, client_id, ack_url).await;
                        });
                    }

                    if last_heartbeat.elapsed() >= Duration::from_secs(HEARTBEAT_SECS) {
                        last_heartbeat = Instant::now();
                        let body = json!({
                            "client_id": client_id,
                            "warehouse_code": cfg.warehouse_code,
                            "version": env!("CARGO_PKG_VERSION"),
                            "tool_count": count_tools(),
                            "timestamp": Local::now().to_rfc3339(),
                        });
                        let body_str = body.to_string();
                        if let Ok(hb_url) = Url::parse(&heartbeat_url) {
                            if let Ok(hb_headers) = self.build_headers(&cfg, "POST", &hb_url, &body_str).await {
                                match self.http.post(&heartbeat_url)
                                    .headers(hb_headers.clone())
                                    .body(body_str.clone())
                                    .header("Content-Type", "application/json;charset=UTF-8")
                                    .send()
                                    .await
                                {
                                    Ok(r) => {
                                        let st = r.status();
                                        let rb = r.text().await.unwrap_or_default();
                                        if st.is_success() {
                                            clog::info("heartbeat", format!("POST /edgeAgent/heartbeat → HTTP {}", st), Some(json!({
                                                "url": heartbeat_url,
                                                "request": body,
                                                "status": st.as_u16(),
                                                "response": short(&rb),
                                            })));
                                        } else {
                                            clog::error("heartbeat", format!("心跳上报失败 HTTP {}", st), Some(json!({
                                                "url": heartbeat_url,
                                                "request": body,
                                                "status": st.as_u16(),
                                                "response": short(&rb),
                                                "request_headers": header_debug(&hb_headers),
                                            })));
                                        }
                                    }
                                    Err(e) => {
                                        clog::error("heartbeat", format!("心跳上报失败: {}", e), Some(json!({
                                            "url": heartbeat_url,
                                            "request": body,
                                        })));
                                    }
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    self.schedule_retry(gen, format!("Poll request failed: {}", e)).await;
                    return;
                }
            }

            tokio::time::sleep(Duration::from_secs(POLL_INTERVAL_SECS)).await;
        }
    }

    async fn handle_auth_failed(&self, gen: u64, error: &str) {
        let mut inner = self.inner.lock().await;
        if inner.generation == gen {
            inner.status.state = "auth_failed".to_string();
            inner.status.connected = false;
            inner.status.connected_at = None;
            inner.status.last_error = Some(error.to_string());
            inner.fail_count = 5;
            inner.reconnect_at = Some(Instant::now() + Duration::from_secs(RETRY_MAX_SECS));
        }
        log::warn!("云端认证失败: {}", error);
        clog::error("poll", format!("云端认证失败: {}", error), Some(json!({
            "error": error,
            "action": "等待重试",
        })));
    }

    async fn post_ack(&self, cfg: &AccessConfig, ack_url: &str, msg: Value) {
        let msg_type = msg.get("type").and_then(|v| v.as_str()).unwrap_or("ack").to_string();
        let command_id = msg.get("command_id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let body_str = msg.to_string();
        let mut logged = msg.clone();
        if let Some(obj) = logged.as_object_mut() {
            if let Some(b64) = obj.get("image_base64").and_then(|v| v.as_str()) {
                let len = b64.len();
                obj.insert("image_base64".to_string(), json!(format!("<omitted {} chars>", len)));
            }
        }
        let headers = match Url::parse(ack_url) {
            Ok(u) => match self.build_headers(cfg, "POST", &u, &body_str).await {
                Ok(h) => h,
                Err(e) => {
                    log::warn!("ACK 上报失败: 构造请求头失败: {}", e);
                    clog::error("ack", format!("回执 {} 未发送: 构造请求头失败", msg_type), Some(json!({
                        "command_id": command_id, "error": e,
                    })));
                    return;
                }
            },
            Err(_) => {
                log::warn!("ACK 上报失败: 无效 URL");
                clog::error("ack", format!("回执 {} 未发送: 无效 URL", msg_type), Some(json!({"url": ack_url})));
                return;
            }
        };
        match self.http.post(ack_url).headers(headers.clone()).body(body_str)
            .header("Content-Type", "application/json;charset=UTF-8")
            .send().await {
            Ok(r) => {
                let st = r.status();
                let rb = r.text().await.unwrap_or_default();
                if st.is_success() {
                    clog::success("ack", format!("回执 {} → HTTP {}", msg_type, st), Some(json!({
                        "url": ack_url,
                        "command_id": command_id,
                        "status": st.as_u16(),
                        "request": logged,
                        "response": short(&rb),
                    })));
                } else {
                    log::warn!("ACK 上报失败: HTTP {}", st);
                    clog::error("ack", format!("回执 {} 失败 HTTP {}", msg_type, st), Some(json!({
                        "url": ack_url,
                        "command_id": command_id,
                        "status": st.as_u16(),
                        "request": logged,
                        "response": short(&rb),
                        "request_headers": header_debug(&headers),
                    })));
                }
            }
            Err(e) => {
                log::warn!("ACK 上报失败: {}", e);
                clog::error("ack", format!("回执 {} 发送失败: {}", msg_type, e), Some(json!({
                    "url": ack_url,
                    "command_id": command_id,
                    "request": logged,
                })));
            }
        }
    }

    async fn dispatch_command(
        self: Arc<Self>,
        gen: u64,
        cmd: Value,
        cfg: AccessConfig,
        base: String,
        client_id: String,
        ack_url: String,
    ) {
        let msg_type = cmd.get("type").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let command_id = command_id_of(&cmd);
        match msg_type.as_str() {
            "capture" | "snapshot" | "take_snapshot" => {
                self.execute_capture(gen, cmd, cfg, base, client_id, ack_url).await;
            }
            "get_tools" | "tools" => {
                let tools = load_all_tools();
                let list: Vec<Value> = tools.iter().map(|t| json!({
                    "id": t.id, "name": t.name, "tool_type": t.tool_type,
                    "endpoint": t.endpoint, "location": t.location,
                    "channel": t.channel, "enabled": t.enabled,
                })).collect();
                self.post_ack(&cfg, &ack_url, json!({
                    "type": "tools", "command_id": command_id, "tools": list,
                })).await;
            }
            "get_status" | "status" => {
                let status = self.get_status().await;
                self.post_ack(&cfg, &ack_url, json!({
                    "type": "status", "command_id": command_id,
                    "version": env!("CARGO_PKG_VERSION"),
                    "connected": status.connected,
                    "tool_count": count_tools(),
                })).await;
            }
            "ping" => {
                self.post_ack(&cfg, &ack_url, json!({
                    "type": "pong", "command_id": command_id,
                    "timestamp": Local::now().to_rfc3339(),
                })).await;
            }
            _ => {
                self.post_ack(&cfg, &ack_url, json!({
                    "type": "error", "command_id": command_id,
                    "error": format!("Unknown command type: {}", msg_type),
                })).await;
            }
        }
    }

    async fn execute_capture(
        self: Arc<Self>,
        gen: u64,
        cmd: Value,
        cfg: AccessConfig,
        base: String,
        _client_id: String,
        ack_url: String,
    ) {
        let command_id = command_id_of(&cmd);
        // 上传地址优先用 agent 自己配置推导出的业务基址，避免后端经网关拼接出错误前缀
        let default_upload_url = format!("{}/edgeAgent/uploads", base.trim_end_matches('/'));
        let upload_url = match cmd.get("upload_url").and_then(|v| v.as_str()).map(|s| s.trim()) {
            Some(u) if !u.is_empty() && u.starts_with(&format!("{}/", base.trim_end_matches('/'))) => {
                u.to_string()
            }
            _ => default_upload_url,
        };
        let upload_headers = cmd.get("upload_headers")
            .and_then(|v| v.as_object())
            .map(|m| m.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect::<HashMap<String, String>>())
            .unwrap_or_default();
        let include_base64 = cmd.get("include_base64").and_then(|v| v.as_bool()).unwrap_or(false);

        clog::info("capture", format!("收到抓拍指令 command_id={}", command_id), Some(json!({
            "command": cmd,
            "upload_url_used": upload_url,
            "upload_url_from_command": cmd.get("upload_url"),
            "blur_enabled": cfg.blur_enabled,
        })));

        let tools = match select_tools(&cmd) {
            Ok(t) => t,
            Err(e) => {
                clog::error("capture", format!("抓拍目标解析失败: {}", e), Some(json!({
                    "command_id": command_id, "command": cmd,
                })));
                self.post_ack(&cfg, &ack_url, json!({
                    "type": "snapshot_result", "command_id": command_id,
                    "success": false, "error": e,
                })).await;
                self.post_ack(&cfg, &ack_url, json!({
                    "type": "capture_finished", "command_id": command_id,
                    "total": 0, "succeeded": 0, "success": false, "error": e,
                })).await;
                return;
            }
        };
        let total_tools = tools.len();
        let mut succeeded = 0usize;
        clog::info("capture", format!("本次抓拍 {} 路摄像头", total_tools), Some(json!({
            "command_id": command_id,
            "tools": tools.iter().map(|t| json!({
                "id": t.id, "name": t.name, "tool_type": t.tool_type,
                "endpoint": t.endpoint, "enabled": t.enabled,
            })).collect::<Vec<_>>(),
        })));

        // 上传二进制图片，x-sign 的 data 部分按空串计算（与前端签名约定一致）
        let upload_req_headers = match Url::parse(&upload_url) {
            Ok(u) => self.build_headers(&cfg, "POST", &u, "").await.unwrap_or_default(),
            Err(_) => HeaderMap::new(),
        };

        for tool in tools {
            let filename = format!("snap_{}_{}.jpg", tool.id, Local::now().format("%Y%m%d_%H%M%S"));
            let result = match fetch_snapshot(&tool).await {
                Ok(raw_bytes) => {
                    let (bytes, blur_stats) = if cfg.blur_enabled {
                        match crate::privacy::blur_sensitive(&raw_bytes) {
                            Ok((blurred, stats)) => (blurred, Some(stats)),
                            Err(e) => {
                                log::error!("脱敏失败，已阻止上传 [{}]: {}", tool.name, e);
                                clog::error("capture", format!("脱敏失败，已阻止上传 [{}]", tool.name), Some(json!({
                                    "command_id": command_id, "tool_id": tool.id, "error": e,
                                })));
                                self.post_ack(&cfg, &ack_url, json!({
                                    "type": "snapshot_result", "command_id": command_id,
                                    "success": false, "tool_id": tool.id, "tool_name": tool.name,
                                    "filename": filename, "privacy_blur": true,
                                    "timestamp": Local::now().to_rfc3339(),
                                    "error": format!("Privacy blur failed, upload blocked: {}", e),
                                })).await;
                                continue;
                            }
                        }
                    } else {
                        (raw_bytes, None)
                    };

                    let upload_status = match upload_image(
                        &self.http, &upload_url, &bytes,
                        &filename, &command_id, tool.id, &upload_headers, &upload_req_headers,
                    ).await {
                        Ok(reply) => {
                            clog::success("upload", format!("上传成功 [{}] {} → HTTP {}", tool.name, human_size(bytes.len()), reply.status), Some(json!({
                                "url": upload_url,
                                "command_id": command_id,
                                "tool_id": tool.id,
                                "filename": filename,
                                "size": bytes.len(),
                                "privacy_blur": cfg.blur_enabled,
                                "blur_stats": blur_stats.as_ref().map(|s| json!({
                                    "faces": s.faces,
                                    "text_regions": s.text_regions,
                                    "blurred_regions": s.blurred_regions,
                                })),
                                "request_headers": header_debug(&upload_req_headers),
                                "upload_headers": upload_headers,
                                "status": reply.status,
                                "response": reply.body,
                            })));
                            "uploaded".to_string()
                        }
                        Err(e) => {
                            log::error!("抓图上传失败 [{}]: {}", tool.name, e);
                            clog::error("upload", format!("上传失败 [{}]: {}", tool.name, e), Some(json!({
                                "url": upload_url,
                                "command_id": command_id,
                                "tool_id": tool.id,
                                "filename": filename,
                                "size": bytes.len(),
                                "error": e,
                                "request_headers": header_debug(&upload_req_headers),
                                "upload_headers": upload_headers,
                            })));
                            format!("failed: {}", e)
                        }
                    };
                    let upload_ok = upload_status == "uploaded";
                    if upload_ok {
                        succeeded += 1;
                    }
                    let mut msg = json!({
                        "type": "snapshot_result",
                        "command_id": command_id,
                        "success": upload_ok,
                        "tool_id": tool.id,
                        "tool_name": tool.name,
                        "filename": filename,
                        "size": bytes.len(),
                        "timestamp": Local::now().to_rfc3339(),
                        "upload_url": upload_url,
                        "upload_status": upload_status,
                        "privacy_blur": cfg.blur_enabled,
                    });
                    if let Some(stats) = blur_stats {
                        msg["blur_stats"] = json!({
                            "faces": stats.faces,
                            "text_regions": stats.text_regions,
                            "blurred_regions": stats.blurred_regions,
                        });
                    }
                    if include_base64 {
                        msg["image_base64"] = json!(STANDARD.encode(&bytes));
                    }
                    if !upload_ok {
                        msg["error"] = json!(upload_status);
                    }
                    msg
                }
                Err(e) => {
                    log::error!("抓拍失败 [{}]: {}", tool.name, e);
                    clog::error("capture", format!("抓拍失败 [{}]: {}", tool.name, e), Some(json!({
                        "command_id": command_id, "tool_id": tool.id, "tool_name": tool.name,
                        "error": e,
                    })));
                    json!({
                        "type": "snapshot_result", "command_id": command_id,
                        "success": false, "tool_id": tool.id, "tool_name": tool.name,
                        "filename": filename, "timestamp": Local::now().to_rfc3339(),
                        "error": e,
                    })
                }
            };
            let _ = gen;
            self.post_ack(&cfg, &ack_url, result).await;
        }
        // 全部摄像头处理完毕后发送收尾回执，供服务端判断轮询/监控墙抓拍已完成
        clog::info("capture", format!("抓拍完成 {}/{}", succeeded, total_tools), Some(json!({
            "command_id": command_id, "total": total_tools, "succeeded": succeeded,
        })));
        self.post_ack(&cfg, &ack_url, json!({
            "type": "capture_finished", "command_id": command_id,
            "total": total_tools, "succeeded": succeeded,
            "success": succeeded > 0,
            "timestamp": Local::now().to_rfc3339(),
        })).await;
    }
}

fn short(s: &str) -> String {
    s.chars().take(300).collect()
}

/// 兼容 WrapperResponse.ok(data) 的 {"code":200,"data":...} 与直接对象两种格式；
/// 识别网关 GEX4033 / GEX4010 等错误码。
fn parse_payload(text: &str) -> Result<Value, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if v.get("bizCode").is_some() && v.get("code").and_then(|c| c.as_i64()) != Some(200) {
        let msg = v.get("msg").and_then(|m| m.as_str()).unwrap_or("gateway error");
        return Err(format!("{}: {}", v.get("bizCode").and_then(|b| b.as_str()).unwrap_or("ERROR"), msg));
    }
    if let Some(code) = v.get("code").and_then(|c| c.as_i64()) {
        if code != 200 && code != 0 {
            return Err(format!("API code {}: {}", code,
                v.get("msg").and_then(|m| m.as_str()).unwrap_or("error")));
        }
        if let Some(data) = v.get("data") {
            return Ok(data.clone());
        }
    }
    Ok(v)
}

fn command_id_of(cmd: &Value) -> String {
    cmd.get("command_id")
        .or_else(|| cmd.get("commandId"))
        .or_else(|| cmd.get("id"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("auto-{}", Local::now().format("%Y%m%d%H%M%S%3f")))
}

fn machine_id() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "unknown".to_string())
}

fn count_tools() -> usize {
    Connection::open(db_path())
        .and_then(|conn| conn.query_row("SELECT COUNT(*) FROM tools", [], |r| r.get::<_, i64>(0)))
        .unwrap_or(0) as usize
}

fn load_all_tools() -> Vec<Tool> {
    let conn = match Connection::open(db_path()) {
        Ok(c) => c,
        Err(_) => return Vec::new(),
    };
    let mut stmt = match conn.prepare("SELECT * FROM tools ORDER BY id") {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    stmt.query_map([], crate::api::tool::row_to_tool)
        .ok()
        .map(|rows| rows.filter_map(|r| r.ok()).collect())
        .unwrap_or_default()
}

fn parse_int(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

fn is_truthy(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_i64().map(|x| x != 0).unwrap_or(false),
        Value::String(s) => matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes" | "all"),
        _ => false,
    }
}

fn select_tools(cmd: &Value) -> Result<Vec<Tool>, String> {
    let all = load_all_tools();
    let enabled: Vec<Tool> = all.iter().filter(|t| t.enabled).cloned().collect();
    if cmd.get("all").map(is_truthy).unwrap_or(false) {
        return if enabled.is_empty() {
            Err("No enabled camera tools configured".to_string())
        } else {
            Ok(enabled)
        };
    }
    if let Some(v) = cmd.get("tool_ids").or_else(|| cmd.get("toolIds")) {
        let ids: Vec<i64> = match v {
            Value::Array(arr) => arr.iter().filter_map(parse_int).collect(),
            other => parse_int(other).into_iter().collect(),
        };
        if ids.is_empty() {
            return Err("tool_ids is empty in capture command".to_string());
        }
        let picked: Vec<Tool> = all.iter().filter(|t| ids.contains(&t.id)).cloned().collect();
        if picked.is_empty() {
            return Err(format!("Tools not found: {:?}", ids));
        }
        return Ok(picked);
    }
    if let Some(v) = cmd.get("tool_id").or_else(|| cmd.get("toolId")).or_else(|| cmd.get("id")) {
        if let Some(id) = parse_int(v) {
            return match all.into_iter().find(|t| t.id == id) {
                Some(t) => Ok(vec![t]),
                None => Err(format!("Tool {} not found", id)),
            };
        }
    }
    if let Some(name) = cmd.get("tool_name").or_else(|| cmd.get("toolName")).and_then(|v| v.as_str()) {
        if !name.trim().is_empty() {
            return match all.into_iter().find(|t| t.name == name) {
                Some(t) => Ok(vec![t]),
                None => Err(format!("Tool '{}' not found", name)),
            };
        }
    }
    // 未指定目标（如后端「抓拍全部」只下发 type=capture）：默认抓拍全部已启用摄像头
    if enabled.is_empty() {
        Err("No enabled camera tools configured".to_string())
    } else {
        Ok(enabled)
    }
}

struct UploadReply {
    status: u16,
    body: String,
}

#[allow(clippy::too_many_arguments)]
async fn upload_image(
    http: &reqwest::Client,
    url: &str,
    bytes: &[u8],
    filename: &str,
    command_id: &str,
    tool_id: i64,
    extra_headers: &HashMap<String, String>,
    base_headers: &HeaderMap,
) -> Result<UploadReply, String> {
    let mut builder = http.post(url)
        .header("Content-Type", "image/jpeg")
        .header("X-Command-Id", command_id)
        .header("X-Tool-Id", tool_id.to_string())
        .header("X-Filename", filename)
        .timeout(Duration::from_secs(60));
    for (k, v) in extra_headers {
        builder = builder.header(k.as_str(), v.as_str());
    }
    let mut headers = base_headers.clone();
    headers.remove("Content-Type");
    let req = builder.headers(headers).body(bytes.to_vec()).build()
        .map_err(|e| format!("Build upload request failed: {}", e))?;
    let resp = http.execute(req).await.map_err(|e| format!("Upload request failed: {}", e))?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("Upload HTTP {}: {}", status, short(&body)));
    }
    // 若网关返回业务错误码（如 GEX4033），也视为失败
    if let Ok(v) = serde_json::from_str::<Value>(&body) {
        if v.get("bizCode").is_some() && v.get("code").and_then(|c| c.as_i64()) != Some(200) {
            return Err(format!("Upload rejected: {}", short(&body)));
        }
    }
    // 若后端/网关返回业务失败标记，也视为失败（便于控制台直接看到后端错误原因）
    if let Ok(v) = serde_json::from_str::<Value>(&body) {
        if v.get("success").and_then(|s| s.as_bool()) == Some(false) {
            return Err(format!("Upload failed: {}", short(&body)));
        }
    }
    Ok(UploadReply { status: status.as_u16(), body: short(&body) })
}

/// 汇总请求头用于控制台展示：脱敏 token / Basic 凭据，保留签名是否携带等诊断信息
fn header_debug(headers: &HeaderMap) -> Value {
    let mut out = serde_json::Map::new();
    let keys = [
        "Authorization",
        "x-user-token",
        "token",
        "x-sign",
        "timestamp",
        "resourceFullCode",
        "x-system-id",
        "x-client-type",
        "x-command-id",
        "x-tool-id",
        "x-filename",
    ];
    for key in keys {
        if let Some(v) = headers.get(key).and_then(|v| v.to_str().ok()) {
            let shown = match key {
                "Authorization" => {
                    let scheme = v.split_whitespace().next().unwrap_or("");
                    format!("{} ***", scheme)
                }
                "x-user-token" | "token" => mask_secret(v),
                _ => v.to_string(),
            };
            out.insert(key.to_string(), Value::String(shown));
        }
    }
    Value::Object(out)
}

fn mask_secret(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= 8 {
        return "***".to_string();
    }
    let head: String = chars.iter().take(6).collect();
    format!("{}…(len {})", head, chars.len())
}

fn human_size(bytes: usize) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.2} MB", bytes as f64 / 1048576.0)
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{} B", bytes)
    }
}
