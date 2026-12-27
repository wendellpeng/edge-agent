use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct CameraDiscovery {
    pub endpoint: String,
    pub xaddr: Option<String>,
    pub name: Option<String>,
    pub scopes: Vec<String>,
    pub types: Vec<String>,
    #[serde(default)]
    pub source: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Tool {
    #[serde(default)]
    pub id: i64,
    pub tool_type: String,
    pub name: String,
    pub endpoint: String,
    pub xaddr: Option<String>,
    pub location: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    #[serde(default = "default_channel")]
    pub channel: i32,
    #[serde(default)]
    pub brand: Option<String>,
    pub enabled: bool,
    #[serde(default)]
    pub created_at: String,
}

fn default_channel() -> i32 { 1 }

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ApiResponse<T> {
    pub success: bool,
    pub data: Option<T>,
    pub error: Option<String>,
}

impl<T> ApiResponse<T> {
    pub fn ok(data: T) -> Self {
        ApiResponse { success: true, data: Some(data), error: None }
    }
    #[allow(dead_code)]
    pub fn err(msg: String) -> Self {
        ApiResponse { success: false, data: None, error: Some(msg) }
    }
}
