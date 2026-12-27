//! 本机控制台日志：记录 agent 与后端（网关 / WMS 轮询接口）交互的详细信息，
//! 供网页端 Console 页面实时查看，便于排查轮询、回执、上传、签名等问题。

use chrono::Local;
use serde::Serialize;
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

const MAX_ENTRIES: usize = 600;

#[derive(Clone, Serialize)]
pub struct ConsoleEntry {
    pub seq: u64,
    pub time: String,
    pub level: String,
    pub category: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
}

static SEQ: AtomicU64 = AtomicU64::new(1);
static LOGS: OnceLock<Mutex<VecDeque<ConsoleEntry>>> = OnceLock::new();

fn store() -> &'static Mutex<VecDeque<ConsoleEntry>> {
    LOGS.get_or_init(|| Mutex::new(VecDeque::with_capacity(MAX_ENTRIES)))
}

pub fn push(level: &str, category: &str, title: impl Into<String>, detail: Option<Value>) {
    let entry = ConsoleEntry {
        seq: SEQ.fetch_add(1, Ordering::SeqCst),
        time: Local::now().format("%H:%M:%S%.3f").to_string(),
        level: level.to_string(),
        category: category.to_string(),
        title: title.into(),
        detail,
    };
    if let Ok(mut guard) = store().lock() {
        while guard.len() >= MAX_ENTRIES {
            guard.pop_front();
        }
        guard.push_back(entry);
    }
}

pub fn info(category: &str, title: impl Into<String>, detail: Option<Value>) {
    push("info", category, title, detail);
}

pub fn success(category: &str, title: impl Into<String>, detail: Option<Value>) {
    push("success", category, title, detail);
}

pub fn warn(category: &str, title: impl Into<String>, detail: Option<Value>) {
    push("warn", category, title, detail);
}

pub fn error(category: &str, title: impl Into<String>, detail: Option<Value>) {
    push("error", category, title, detail);
}

fn last_seq() -> u64 {
    SEQ.load(Ordering::SeqCst).saturating_sub(1)
}

/// 返回 seq > after 的日志（after=0 时返回最近 limit 条），以及最新序号与总条数
pub fn snapshot(after: u64, limit: usize) -> (Vec<ConsoleEntry>, u64, usize) {
    let guard = match store().lock() {
        Ok(g) => g,
        Err(_) => return (Vec::new(), last_seq(), 0),
    };
    let total = guard.len();
    let limit = limit.max(1);
    let entries: Vec<ConsoleEntry> = if after == 0 {
        guard.iter().rev().take(limit).cloned().collect::<Vec<_>>().into_iter().rev().collect()
    } else {
        guard.iter().filter(|e| e.seq > after).take(limit).cloned().collect()
    };
    (entries, last_seq(), total)
}

/// 清空日志，返回 (清空条数, 当前最新序号)
pub fn clear() -> (usize, u64) {
    let mut removed = 0;
    if let Ok(mut guard) = store().lock() {
        removed = guard.len();
        guard.clear();
    }
    (removed, last_seq())
}
