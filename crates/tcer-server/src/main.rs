use axum::{Json, Router, routing::get};
use serde_json::{Value, json};

async fn health() -> Json<Value> {
    Json(json!({
        "ok": true,
        "version": tcer_core::VERSION,
    }))
}

pub fn build_router() -> Router {
    Router::new().route("/api/health", get(health))
}

#[tokio::main]
async fn main() {
    let host = std::env::var("TCER_SERVER_HOST").unwrap_or_else(|_| "127.0.0.1".to_string());
    let port = std::env::var("TCER_SERVER_PORT").unwrap_or_else(|_| "8890".to_string());
    let addr = format!("{host}:{port}");
    println!("tcer-server v{} listening on http://{addr}", tcer_core::VERSION);
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .expect("bind tcer-server listener");
    axum::serve(listener, build_router())
        .await
        .expect("serve tcer-server");
}
