use crate::{api::ApiError, models::ApiResponse, rtsp_mock};
use actix_web::{get, post, web, HttpResponse, Result};
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
pub struct StartRequest {
    pub file_path: String,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub fps: Option<u32>,
}

#[get("/api/mock-rtsp/status")]
pub async fn get_status() -> Result<HttpResponse> {
    Ok(HttpResponse::Ok().json(ApiResponse::ok(rtsp_mock::status().await)))
}

#[post("/api/mock-rtsp/start")]
pub async fn start(body: web::Json<StartRequest>) -> Result<HttpResponse> {
    let st = rtsp_mock::start(body.file_path.clone(), body.port, body.fps)
        .await
        .map_err(ApiError)?;
    Ok(HttpResponse::Ok().json(ApiResponse::ok(st)))
}

#[post("/api/mock-rtsp/stop")]
pub async fn stop() -> Result<HttpResponse> {
    rtsp_mock::stop().await;
    Ok(HttpResponse::Ok().json(ApiResponse::ok(rtsp_mock::status().await)))
}

/// 上传本地录像文件：请求体为文件原始字节，query 带 filename
/// 返回保存后的本地路径，可直接传给 /api/mock-rtsp/start
#[post("/api/mock-rtsp/upload")]
pub async fn upload(
    query: web::Query<std::collections::HashMap<String, String>>,
    body: web::Bytes,
) -> Result<HttpResponse> {
    if body.is_empty() {
        return Err(ApiError("empty upload body".to_string()).into());
    }
    let filename = query.get("filename").map(|s| s.as_str()).unwrap_or("video.mp4");
    let path = rtsp_mock::save_uploaded_video(&body, filename).map_err(ApiError)?;
    Ok(HttpResponse::Ok().json(ApiResponse::ok(json!({
        "file_path": path,
        "size": body.len(),
    }))))
}
