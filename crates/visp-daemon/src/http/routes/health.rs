use axum::Json;

use crate::http::AppState;
use crate::http::dto::HealthDto;

pub async fn health(state: axum::extract::State<AppState>) -> Json<HealthDto> {
    let uptime = state.start_time.elapsed().as_secs();
    Json(HealthDto {
        alive: true,
        version: env!("CARGO_PKG_VERSION").to_string(),
        uptime_seconds: uptime,
    })
}
