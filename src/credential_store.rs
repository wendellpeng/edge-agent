#![allow(dead_code)]

use keyring::Entry;

const SERVICE_PREFIX: &str = "com.edgeagent.app";

pub fn save_credential(id: &str, _service: &str, username: &str, password: &str) -> Result<(), String> {
    let entry = Entry::new(&format!("{}.{}", SERVICE_PREFIX, id), username)
        .map_err(|e| format!("Failed to create keychain entry: {}", e))?;
    entry.set_password(password)
        .map_err(|e| format!("Failed to save password: {}", e))?;
    log::info!("凭据 [{}] 已保存", id);
    Ok(())
}

pub fn get_password(id: &str, username: &str) -> Result<String, String> {
    let entry = Entry::new(&format!("{}.{}", SERVICE_PREFIX, id), username)
        .map_err(|e| format!("Failed to read keychain entry: {}", e))?;
    entry.get_password()
        .map_err(|e| format!("Failed to read password: {}", e))
}

pub fn delete_credential(id: &str, username: &str) -> Result<(), String> {
    let entry = Entry::new(&format!("{}.{}", SERVICE_PREFIX, id), username)
        .map_err(|e| format!("Failed to delete keychain entry: {}", e))?;
    entry.delete_credential()
        .map_err(|e| format!("Failed to delete password: {}", e))
}
