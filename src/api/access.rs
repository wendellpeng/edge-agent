use crate::{
    api::ApiError,
    models::ApiResponse,
    ws_client::{AccessConfig, WsManager, WsStatus},
};
use actix_web::{get, post, put, web, HttpResponse, Result};
use serde::Serialize;

#[derive(Serialize)]
pub struct AccessConfigView {
    pub ws_url: String,
    pub account: String,
    pub password: String,
    pub enabled: bool,
    pub blur_enabled: bool,
    pub gateway_login_enabled: bool,
    pub gateway_api_base: String,
    pub gateway_account: String,
    pub gateway_password: String,
    pub derived_api_base: String,
    pub status: WsStatus,
    pub local_http_url: String,
}

fn local_http_url() -> String {
    let port = std::env::var("BIND_ADDR")
        .ok()
        .and_then(|s| s.rsplit(':').next().map(|p| p.to_string()))
        .unwrap_or_else(|| "8080".to_string());
    format!("http://127.0.0.1:{}", port)
}

fn access_view(config: AccessConfig, status: WsStatus) -> AccessConfigView {
    let derived_api_base = crate::gateway_auth::gateway_api_base(&config);
    AccessConfigView {
        ws_url: config.ws_url,
        account: config.account,
        password: config.password,
        enabled: config.enabled,
        blur_enabled: config.blur_enabled,
        gateway_login_enabled: config.gateway_login_enabled,
        derived_api_base,
        gateway_api_base: config.gateway_api_base,
        gateway_account: config.gateway_account,
        gateway_password: config.gateway_password,
        status,
        local_http_url: local_http_url(),
    }
}

#[get("/api/settings/access")]
pub async fn get_access(manager: web::Data<WsManager>) -> Result<HttpResponse> {
    let config = manager.get_config().await;
    let status = manager.get_status().await;
    Ok(HttpResponse::Ok().json(ApiResponse::ok(access_view(config, status))))
}

#[put("/api/settings/access")]
pub async fn update_access(
    body: web::Json<AccessConfig>,
    manager: web::Data<WsManager>,
) -> Result<HttpResponse> {
    manager.update_config(body.into_inner()).await
        .map_err(ApiError)?;
    let config = manager.get_config().await;
    let status = manager.get_status().await;
    Ok(HttpResponse::Ok().json(ApiResponse::ok(access_view(config, status))))
}

#[get("/api/settings/access/status")]
pub async fn get_access_status(manager: web::Data<WsManager>) -> Result<HttpResponse> {
    Ok(HttpResponse::Ok().json(ApiResponse::ok(manager.get_status().await)))
}

#[post("/api/settings/access/reconnect")]
pub async fn reconnect_access(manager: web::Data<WsManager>) -> Result<HttpResponse> {
    manager.reconnect().await;
    Ok(HttpResponse::Ok().json(ApiResponse::ok(manager.get_status().await)))
}
