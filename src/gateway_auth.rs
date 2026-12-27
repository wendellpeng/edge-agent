//! 复用 PaaS 门户网关的账号密码登录机制，获取 sessionId 作为 x-user-token，
//! 并在登录前主动调用 /api/webconfig 获取签名配置（apiSign/signVer/signSalt），
//! 按前端 utils/auth.js::getSign 算法为每个业务请求生成 x-sign 签名头。
//! 登录流程与前端 views/auth/api.js 保持一致：
//!   1) GET  {api_base}/webconfig -> apiSign/signVer/signSalt/systemId
//!   2) GET  {api_base}/tenantauth/uauthservice/passport/captcha/check?username=xxx -> loginUuid
//!   3) RSA PKCS1 v1.5 加密密码（固定公钥）
//!   4) POST {api_base}/login  -> data.sessionId
//! 后续轮询/上报/上传均携带 x-user-token + timestamp + x-sign 等网关鉴权头。

use base64::{engine::general_purpose::STANDARD, Engine};
use rand::rngs::OsRng;
use rand::Rng;
use rsa::{pkcs1v15::Pkcs1v15Encrypt, pkcs8::DecodePublicKey, RsaPublicKey};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// 前端 getSign() 使用的固定盐片段
const SIGN_FIXED_SALT: &str = "5a6e1fd0f6bef58";
/// 仓库维护页菜单编码（用于 resourceFullCode 头）
const RESOURCE_FULL_CODE: &str = "wms:system:warehouseBase";

/// 登录密码 RSA 公钥（与门户前端 views/auth/api.js 中的公钥一致，URL-safe base64）
const RSA_PUBLIC_KEY_URLSAFE: &str = "MIGfMA0GCSqGSIb3DQEBAQUAA4GNADCBiQKBgQCsocE2XYYLBfqzL3piy8E2GjWH6EiMK1GzeJv3yjEFFtXhkawTlR4MoK1TxumzdNkeOIVtVIiy4JbhR5kZm9FDn8a-jXWPEdJ-ehIGHElDZW21lIVn3fJsy80Hb8K4t_Jw_Kv4oksISJ7OmfltRUrUZkxGkUr1y-Z0EFmfUAaVlQIDAQAB";

const HTTP_TIMEOUT_SECS: u64 = 15;
/// token 缓存有效时长，到期前主动重新登录
const TOKEN_TTL_SECS: u64 = 20 * 60;

#[derive(Clone, Debug)]
pub struct GatewayToken {
    pub session_id: String,
    pub obtained_at: Instant,
}

impl GatewayToken {
    pub fn fresh(&self) -> bool {
        self.obtained_at.elapsed() < Duration::from_secs(TOKEN_TTL_SECS)
    }
}

/// 从 WebSocket 地址推导网关 API 基址，例如
/// wss://paas-portal.sgptest.zoomlion.com/api/wms/wms-dev-api/wms/edge-agent/ws
/// -> https://paas-portal.sgptest.zoomlion.com/api
pub fn derive_api_base(ws_url: &str) -> String {
    match url::Url::parse(ws_url.trim()) {
        Ok(u) => {
            let scheme = match u.scheme() {
                "wss" => "https",
                "ws" => "http",
                other => other,
            };
            let host = u.host_str().unwrap_or("");
            match u.port() {
                Some(p) => format!("{}://{}:{}/api", scheme, host, p),
                None => format!("{}://{}/api", scheme, host),
            }
        }
        Err(_) => String::new(),
    }
}

/// WMS 业务接口在网关下的固定路径前缀（拼接在网关 API 基址之后）
pub const WMS_API_PATH: &str = "/wms/wms-dev-api/wms";

/// 解析用户填写的「网关地址」，返回 (网关 API 基址, WMS 云端业务基址)。
///
/// 兼容多种写法：
///   - https://paas-portal.sgptest.zoomlion.com           -> 补 /api
///   - https://paas-portal.sgptest.zoomlion.com/api       -> 网关即在此
///   - https://paas-portal.sgptest.zoomlion.com/api/wms/wms-dev-api/wms -> 已是业务基址
///   - 末尾带 /edgeAgent/... 或 /edge-agent/ws 的完整接口地址
pub fn resolve_gateway_address(raw: &str) -> Result<(String, String), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Gateway address is required".to_string());
    }
    let mut parsed = url::Url::parse(trimmed)
        .map_err(|e| format!("Invalid gateway address: {}", e))?;
    let scheme = match parsed.scheme() {
        "ws" | "http" => "http",
        "wss" | "https" => "https",
        other => return Err(format!("Gateway address must start with http:// or https:// (got {})", other)),
    };
    let _ = parsed.set_scheme(scheme);
    parsed.set_query(None);
    parsed.set_fragment(None);
    let host = parsed
        .host_str()
        .ok_or_else(|| "Gateway address has no host".to_string())?
        .to_string();
    let origin = match parsed.port() {
        Some(p) => format!("{}://{}:{}", scheme, host, p),
        None => format!("{}://{}", scheme, host),
    };
    let mut path = parsed.path().trim_end_matches('/').to_string();
    for suffix in [
        "/edgeAgent/commands/poll",
        "/edgeAgent/commands/ack",
        "/edgeAgent/heartbeat",
        "/edgeAgent/uploads",
        "/edgeAgent/status",
        "/edge-agent/ws",
        "/edgeAgent/ws",
    ] {
        if let Some(stripped) = path.strip_suffix(suffix) {
            path = stripped.trim_end_matches('/').to_string();
            break;
        }
    }

    let (gateway_base, cloud_base) = if path.is_empty() || path == "/api" {
        let gw = format!("{}/api", origin);
        (gw.clone(), format!("{}{}", gw, WMS_API_PATH))
    } else if path.starts_with("/api/") {
        (format!("{}/api", origin), format!("{}{}", origin, path))
    } else if path.starts_with(WMS_API_PATH) {
        let gw = format!("{}/api", origin);
        (gw, format!("{}{}", origin, path))
    } else {
        let gw = format!("{}{}", origin, path);
        (gw.clone(), format!("{}{}", gw, WMS_API_PATH))
    };
    Ok((gateway_base, cloud_base))
}

fn rsa_encrypt_password(password: &str) -> Result<String, String> {
    let b64 = RSA_PUBLIC_KEY_URLSAFE.replace('-', "+").replace('_', "/");
    let der = STANDARD.decode(b64).map_err(|e| format!("RSA public key decode failed: {}", e))?;
    let pub_key = RsaPublicKey::from_public_key_der(&der)
        .map_err(|e| format!("RSA public key parse failed: {}", e))?;
    let mut rng = OsRng;
    let encrypted = pub_key
        .encrypt(&mut rng, Pkcs1v15Encrypt, password.as_bytes())
        .map_err(|e| format!("RSA password encrypt failed: {}", e))?;
    Ok(STANDARD.encode(encrypted))
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(HTTP_TIMEOUT_SECS))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

fn ms_timestamp() -> String {
    chrono::Utc::now().timestamp_millis().to_string()
}

/// 执行一次门户登录，返回 sessionId
pub async fn login(api_base: &str, account: &str, password: &str) -> Result<String, String> {
    let base = api_base.trim().trim_end_matches('/');
    if base.is_empty() || account.trim().is_empty() || password.is_empty() {
        return Err("Gateway login requires api_base, account and password".to_string());
    }
    let client = client();
    let ua = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0 Safari/537.36";

    // 1) captcha/check -> loginUuid
    let check_url = format!(
        "{}/tenantauth/uauthservice/passport/captcha/check?username={}",
        base,
        urlencoding_simple(account.trim())
    );
    let check_resp = client
        .get(&check_url)
        .header("User-Agent", ua)
        .send()
        .await
        .map_err(|e| format!("Gateway captcha check failed: {}", e))?;
    let check_json: Value = check_resp
        .json()
        .await
        .map_err(|e| format!("Gateway captcha check parse failed: {}", e))?;
    if check_json.get("code").and_then(|v| v.as_i64()) != Some(200) {
        return Err(format!(
            "Gateway captcha check rejected: {}",
            check_json.get("msg").and_then(|v| v.as_str()).unwrap_or("unknown")
        ));
    }
    let data = check_json.get("data").cloned().unwrap_or(json!({}));
    if data.get("needCapture").and_then(|v| v.as_bool()).unwrap_or(false) {
        return Err("Gateway requires a captcha for this account; please log in once in a browser".to_string());
    }
    let login_uuid = data.get("loginUuid").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if login_uuid.is_empty() {
        return Err("Gateway captcha check returned no loginUuid".to_string());
    }

    // 2) RSA 加密密码
    let encrypted_pwd = rsa_encrypt_password(password)?;

    // 3) POST /login
    let body = json!({
        "username": account.trim(),
        "password": encrypted_pwd,
        "loginUuid": login_uuid,
        "loginType": "uua",
        "grant_type": "password",
        "encryptType": "1",
    });
    let login_url = format!("{}/login", base);
    let login_resp = client
        .post(&login_url)
        .header("Content-Type", "application/json;charset=UTF-8")
        .header("Accept", "application/json")
        .header("User-Agent", ua)
        .header("x-client-type", "PC")
        .header("x-system-name", "WMS")
        .header("timestamp", ms_timestamp())
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("Gateway login request failed: {}", e))?;
    let login_json: Value = login_resp
        .json()
        .await
        .map_err(|e| format!("Gateway login parse failed: {}", e))?;
    if login_json.get("code").and_then(|v| v.as_i64()) != Some(200) {
        return Err(format!(
            "Gateway login rejected: {}",
            login_json.get("msg").and_then(|v| v.as_str()).unwrap_or("unknown")
        ));
    }
    let session = login_json
        .get("data")
        .and_then(|d| d.get("sessionId"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if session.is_empty() {
        return Err("Gateway login returned no sessionId".to_string());
    }
    log::info!("网关登录成功，account={}", account.trim());
    crate::console_log::success("gateway", format!("网关登录成功 account={}", account.trim()), Some(json!({
        "api_base": base,
        "account": account.trim(),
        "session_id_len": session.len(),
    })));
    Ok(session)
}

/// 从 /api/webconfig 获取的签名配置
#[derive(Clone, Debug)]
pub struct WebConfig {
    pub api_sign: bool,
    pub sign_ver: i64,
    pub sign_salt: String,
    pub system_id: String,
    pub system_key: String,
}

impl WebConfig {
    /// 与前端 utils/auth.js::getSign 完全一致
    pub fn sign(&self, params: &str, data: &str, timestamp: &str, url: &str, token: &str) -> String {
        let sr: String = self.sign_salt.chars().rev().collect();
        let content = if self.sign_ver == 6 {
            format!("{}{}{}{}{}{}{}", params, data, timestamp, url, token, SIGN_FIXED_SALT, sr)
        } else {
            format!("{}{}{}{}{}{}", params, data, timestamp, url, SIGN_FIXED_SALT, sr)
        };
        let digest = crate::md5::md5_hex(content.as_bytes());
        let prefix_len = if self.sign_ver == 6 { 6 } else { 4 };
        let alphabet = b"abcdefghijklmnopqrstuvwxyz0123456789";
        let mut rng = OsRng;
        let mut prefix = String::with_capacity(prefix_len);
        for _ in 0..prefix_len {
            let idx = rng.gen_range(0..alphabet.len());
            prefix.push(alphabet[idx] as char);
        }
        format!("{}{}", prefix, digest)
    }
}

/// 主动调用 GET {api_base}/webconfig 获取签名配置（登录前即可匿名调用，登录后也可带 token 重试）
pub async fn fetch_web_config(api_base: &str, token: Option<&str>) -> Result<WebConfig, String> {
    let base = api_base.trim().trim_end_matches('/');
    let url = format!("{}/webconfig", base);
    let client = client();
    let mut req = client
        .get(&url)
        .header("User-Agent", UA_CHROME)
        .header("Accept", "application/json")
        .header("Accept-Language", "zh")
        .header("timestamp", ms_timestamp())
        .header("x-client-type", "pc")
        .header("x-timezone", "Asia/Shanghai")
        .header("Referer", "https://paas-portal.sgptest.zoomlion.com/auth/login");
    if let Some(t) = token {
        req = req.header("x-user-token", t).header("token", t);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("webconfig request failed: {}", e))?;
    let json: Value = resp
        .json()
        .await
        .map_err(|e| format!("webconfig parse failed: {}", e))?;
    if json.get("code").and_then(|v| v.as_i64()) != Some(200) {
        return Err(format!(
            "webconfig rejected: {} {}",
            json.get("bizCode").and_then(|v| v.as_str()).unwrap_or(""),
            json.get("msg").and_then(|v| v.as_str()).unwrap_or("unknown")
        ));
    }
    let data = json.get("data").cloned().unwrap_or(json!({}));
    let sign_salt = data.get("signSalt").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let api_sign = data.get("apiSign").and_then(|v| v.as_bool()).unwrap_or(false);
    let sign_ver = data.get("signVer").and_then(|v| v.as_i64()).unwrap_or(0);
    let system_id = data.get("systemId").and_then(|v| v.as_str()).unwrap_or("100042").to_string();
    let system_key = data.get("systemKey").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if api_sign && sign_salt.is_empty() {
        return Err("webconfig apiSign=true but signSalt is empty".to_string());
    }
    log::info!("网关签名配置已获取: apiSign={}, signVer={}, systemId={}", api_sign, sign_ver, system_id);
    Ok(WebConfig { api_sign, sign_ver, sign_salt, system_id, system_key })
}

const UA_CHROME: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0 Safari/537.36";

/// 生成网关鉴权所需的 HTTP 头（含 x-sign 签名，与前端 request.js 保持一致）。
/// - `method`: GET / POST
/// - `url`: 完整请求 URL（用于取 path + query，签名 url = path 去掉 /api 前缀）
/// - `body`: POST 请求体的 JSON 字符串（GET 传空串）
pub fn gateway_headers(
    token: &str,
    web_config: Option<&WebConfig>,
    method: &str,
    url: &url::Url,
    body: &str,
) -> Vec<(String, String)> {
    let timestamp = ms_timestamp();
    let mut headers = vec![
        ("x-user-token".to_string(), token.to_string()),
        ("token".to_string(), token.to_string()),
        ("timestamp".to_string(), timestamp.clone()),
        ("x-client-type".to_string(), "pc".to_string()),
        ("x-system-name".to_string(), "WMS".to_string()),
        ("x-system-id".to_string(), "100042".to_string()),
        ("x-timezone".to_string(), "Asia/Shanghai".to_string()),
        ("Accept-Language".to_string(), "zh".to_string()),
        ("resourceFullCode".to_string(), RESOURCE_FULL_CODE.to_string()),
        ("User-Agent".to_string(), UA_CHROME.to_string()),
    ];
    if let Some(wc) = web_config {
        if wc.api_sign && !wc.sign_salt.is_empty() {
            if !wc.system_id.is_empty() {
                if let Some(h) = headers.iter_mut().find(|(k, _)| k == "x-system-id") {
                    h.1 = wc.system_id.clone();
                }
            }
            let path = url.path().trim_start_matches("/api");
            let params = url.query().unwrap_or("");
            let data = if method.eq_ignore_ascii_case("GET") { "" } else { body };
            let sign = wc.sign(params, data, &timestamp, path, token);
            headers.push(("x-sign".to_string(), sign));
        }
    }
    headers
}

fn urlencoding_simple(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

/// 带缓存的网关 token + 签名配置管理器
#[derive(Clone, Default)]
pub struct GatewayAuth {
    cached: std::sync::Arc<tokio::sync::Mutex<Option<GatewayToken>>>,
    web_config: std::sync::Arc<tokio::sync::Mutex<Option<WebConfig>>>,
}

impl GatewayAuth {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn invalidate(&self) {
        *self.cached.lock().await = None;
        *self.web_config.lock().await = None;
    }

    /// 获取签名配置（登录前主动调用 /api/webconfig，失败则降级为不签名）
    /// token 传 Some 时用于匿名调用被拒后的带登录态重试
    pub async fn web_config(
        &self,
        cfg: &crate::ws_client::AccessConfig,
        token: Option<&str>,
    ) -> Option<WebConfig> {
        {
            let guard = self.web_config.lock().await;
            if let Some(ref wc) = *guard {
                return Some(wc.clone());
            }
        }
        let api_base = gateway_api_base(cfg);
        if api_base.is_empty() {
            return None;
        }
        match fetch_web_config(&api_base, token).await {
            Ok(wc) => {
                crate::console_log::info("gateway", format!("获取网关签名配置（apiSign={}, signVer={}）", wc.api_sign, wc.sign_ver), Some(json!({
                    "url": format!("{}/webconfig", api_base),
                    "with_token": token.is_some(),
                    "apiSign": wc.api_sign,
                    "signVer": wc.sign_ver,
                    "systemId": wc.system_id,
                    "signSalt_len": wc.sign_salt.len(),
                })));
                *self.web_config.lock().await = Some(wc.clone());
                Some(wc)
            }
            Err(e) => {
                log::warn!("获取网关 webconfig 失败（将不携带 x-sign）: {}", e);
                crate::console_log::warn("gateway", format!("获取网关 webconfig 失败（将不携带 x-sign）: {}", e), Some(json!({
                    "url": format!("{}/webconfig", api_base),
                    "with_token": token.is_some(),
                })));
                None
            }
        }
    }

    /// 获取有效 token；启用网关登录时自动登录/刷新
    pub async fn token(&self, cfg: &crate::ws_client::AccessConfig, force: bool) -> Result<Option<String>, String> {
        if !cfg.gateway_login_enabled {
            return Ok(None);
        }
        let (api_base, account, password) = (
            gateway_api_base(cfg),
            cfg.gateway_account.trim().to_string(),
            cfg.gateway_password.clone(),
        );
        if api_base.is_empty() || account.is_empty() || password.is_empty() {
            return Err("Gateway login enabled but api_base / account / password is empty".to_string());
        }
        // 登录前主动匿名拉取 webconfig 签名配置
        let _ = self.web_config(cfg, None).await;
        let mut guard = self.cached.lock().await;
        if !force {
            if let Some(ref t) = *guard {
                if t.fresh() {
                    let sid = t.session_id.clone();
                    drop(guard);
                    // 匿名未拿到时，用已有 token 重试一次
                    let _ = self.web_config(cfg, Some(&sid)).await;
                    return Ok(Some(sid));
                }
            }
        }
        let session = match login(&api_base, &account, &password).await {
            Ok(s) => s,
            Err(e) => {
                crate::console_log::error("gateway", format!("网关登录失败: {}", e), Some(json!({
                    "api_base": api_base,
                    "account": account,
                })));
                return Err(e);
            }
        };
        *guard = Some(GatewayToken {
            session_id: session.clone(),
            obtained_at: Instant::now(),
        });
        drop(guard);
        // 登录后若仍未拿到签名配置，带 token 重试一次
        let _ = self.web_config(cfg, Some(&session)).await;
        Ok(Some(session))
    }
}

pub fn gateway_api_base(cfg: &crate::ws_client::AccessConfig) -> String {
    if !cfg.gateway_api_base.trim().is_empty() {
        return cfg.gateway_api_base.trim().trim_end_matches('/').to_string();
    }
    derive_api_base(&cfg.ws_url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_gateway_address_forms() {
        let expected = (
            "https://paas-portal.sgptest.zoomlion.com/api".to_string(),
            "https://paas-portal.sgptest.zoomlion.com/api/wms/wms-dev-api/wms".to_string(),
        );
        for raw in [
            "https://paas-portal.sgptest.zoomlion.com",
            "https://paas-portal.sgptest.zoomlion.com/",
            "https://paas-portal.sgptest.zoomlion.com/api",
            "https://paas-portal.sgptest.zoomlion.com/api/",
            "https://paas-portal.sgptest.zoomlion.com/api/wms/wms-dev-api/wms",
            "https://paas-portal.sgptest.zoomlion.com/api/wms/wms-dev-api/wms/",
            "https://paas-portal.sgptest.zoomlion.com/api/wms/wms-dev-api/wms/edgeAgent/commands/poll",
        ] {
            assert_eq!(resolve_gateway_address(raw).unwrap(), expected, "raw={}", raw);
        }
        assert!(resolve_gateway_address("").is_err());
        assert!(resolve_gateway_address("ftp://x").is_err());
    }
    #[test]
    fn sign_matches_frontend_getsign() {
        let wc = WebConfig {
            api_sign: true,
            sign_ver: 6,
            sign_salt: "AbCdEf123456".to_string(),
            system_id: "100042".to_string(),
            system_key: "paas-portal".to_string(),
        };
        let params = "warehouseCode=WH001&clientId=edge-agent-001&version=0.3.1";
        let sign = wc.sign(params, "", "1798347641630",
            "/wms/wms-dev-api/wms/edgeAgent/commands/poll",
            "1275bf0a57df348d7a6e9d5d0b450fe10x2");
        assert_eq!(sign.len(), 38); // 6 位随机前缀 + 32 位 md5
        assert!(sign.ends_with("c1c842c46d591231da53a202acd7104f"), "got {}", sign);

        let wc2 = WebConfig { sign_ver: 0, ..wc };
        let sign2 = wc2.sign(params, "", "1798347641630",
            "/wms/wms-dev-api/wms/edgeAgent/commands/poll",
            "1275bf0a57df348d7a6e9d5d0b450fe10x2");
        assert_eq!(sign2.len(), 36); // 4 位随机前缀 + 32 位 md5
        assert!(sign2.ends_with("ab8f98ec081a4cc0a0c12752717c86e5"), "got {}", sign2);
    }
}
