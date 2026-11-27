pub mod browse;
pub mod client_version;
pub mod health;
pub mod js_errors;
pub mod preview;
pub mod publish;
pub mod sessions;
pub mod test_results;

use axum::Router;
use tower_http::cors::{Any, CorsLayer};

use super::AppState;
use super::ws::handler::ws_handler;

/// 构建 axum Router
pub fn build_router(state: AppState) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    Router::new()
        .route("/api/health", axum::routing::get(health::health))
        .route(
            "/api/client-version/latest",
            axum::routing::get(client_version::latest),
        )
        .route(
            "/api/sessions",
            axum::routing::get(sessions::list).post(sessions::create),
        )
        .route(
            "/api/sessions/{id}",
            axum::routing::get(sessions::get).delete(sessions::delete),
        )
        .route(
            "/api/sessions/{id}/messages",
            axum::routing::get(sessions::messages),
        )
        .route(
            "/api/sessions/{id}/children",
            axum::routing::get(sessions::children),
        )
        .route(
            "/api/sessions/{id}/images/{filename}",
            axum::routing::get(sessions::image),
        )
        .route(
            "/api/sessions/{id}/images",
            axum::routing::post(sessions::upload_image),
        )
        .route(
            "/api/sessions/{id}/publish",
            axum::routing::post(publish::publish),
        )
        .route(
            "/api/sessions/{id}/preview/watch",
            axum::routing::get(preview::preview_watch),
        )
        .route(
            "/api/sessions/{id}/preview/{*file_path}",
            axum::routing::get(preview::preview_file),
        )
        .route(
            "/api/sessions/{id}/files",
            axum::routing::get(browse::files),
        )
        .route("/api/browse", axum::routing::get(browse::browse))
        .route(
            "/api/sessions/{id}/test/results",
            axum::routing::post(test_results::submit).get(test_results::get_results),
        )
        .route(
            "/api/sessions/{id}/js-errors",
            axum::routing::post(js_errors::submit).get(js_errors::get_errors),
        )
        .route("/api/chat", axum::routing::get(ws_handler))
        .layer(cors)
        .with_state(state)
}
