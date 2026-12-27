use crate::console_log;
use crate::models::ApiResponse;
use actix_web::{get, post, web, HttpResponse, Result};
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
pub struct ConsoleQuery {
    #[serde(default)]
    pub after: Option<u64>,
    #[serde(default)]
    pub limit: Option<usize>,
}

/// 读取本机控制台日志：after 为客户端已收到的最大 seq，首次传 0 取最近若干条
#[get("/api/console")]
pub async fn get_console(q: web::Query<ConsoleQuery>) -> Result<HttpResponse> {
    let after = q.after.unwrap_or(0);
    let limit = q.limit.unwrap_or(300).clamp(1, 600);
    let (entries, last_seq, total) = console_log::snapshot(after, limit);
    Ok(HttpResponse::Ok().json(ApiResponse::ok(json!({
        "entries": entries,
        "lastSeq": last_seq,
        "total": total,
    }))))
}

/// 清空本机控制台日志
#[post("/api/console/clear")]
pub async fn clear_console() -> Result<HttpResponse> {
    let (removed, last_seq) = console_log::clear();
    Ok(HttpResponse::Ok().json(ApiResponse::ok(json!({
        "removed": removed,
        "lastSeq": last_seq,
    }))))
}
