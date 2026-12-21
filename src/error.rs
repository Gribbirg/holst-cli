#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("failed to encode JSON")]
    Json(#[from] serde_json::Error),

    #[error("failed to write output")]
    Write(#[from] std::io::Error),
}
