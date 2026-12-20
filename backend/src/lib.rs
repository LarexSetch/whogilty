pub mod api;
mod auth;
mod mcp;
pub mod model;
pub mod store;

use std::path::Path;
use std::sync::Arc;

use axum::middleware::from_fn_with_state;
use axum::routing::post;
use axum::Router;
use tower_http::services::ServeDir;

use store::Store;

pub struct App {
    pub store: Store,
    /// Required from everybody but the runners when set.
    pub admin_token: Option<String>,
}

pub fn router(app: Arc<App>, ui_dir: &Path) -> Router {
    let user = api::user_routes().layer(from_fn_with_state(app.clone(), auth::admin_only));
    let runner = api::runner_routes().layer(from_fn_with_state(app.clone(), auth::runner_only));
    let mcp = Router::new()
        .route("/mcp", post(mcp::handle))
        .layer(from_fn_with_state(app.clone(), auth::anyone_known));
    Router::new()
        .nest("/api/runner", runner)
        .nest("/api", user)
        .merge(mcp)
        .fallback_service(ServeDir::new(ui_dir))
        .with_state(app)
}
