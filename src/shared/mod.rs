pub mod auth;
pub mod grpc_auth;

pub fn env_or_default(name: &str, default_value: &str) -> String {
    match std::env::var(name) {
        Ok(val) if !val.trim().is_empty() => val.trim().to_string(),
        _ => default_value.to_string(),
    }
}

pub fn env_secret_or_dev_default(name: &str, dev_default: &str) -> Result<String, String> {
    if let Ok(val) = std::env::var(name) {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }

    if cfg!(debug_assertions) {
        eprintln!(
            "[CẢNH BÁO DEV] Chưa đặt biến môi trường '{name}', đang dùng giá trị mặc định cho demo local."
        );
        Ok(dev_default.to_string())
    } else {
        Err(format!(
            "Thiếu biến môi trường bảo mật bắt buộc '{name}' ở chế độ release"
        ))
    }
}

pub async fn shutdown_signal() {
    if let Err(err) = tokio::signal::ctrl_c().await {
        eprintln!("Không lắng nghe được tín hiệu Ctrl+C: {err}");
    }
    println!("\nĐã nhận tín hiệu dừng, đang đóng server gọn gàng...");
}
