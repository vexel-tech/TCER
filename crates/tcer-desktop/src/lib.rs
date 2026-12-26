//! TCER Workbench 3.0 — Tauri v2 Desktop Host Library.

pub mod commands;

use std::sync::Arc;

use commands::DesktopState;

#[derive(serde::Deserialize)]
struct WebBridgeReq {
    cmd: String,
    #[serde(default)]
    args: serde_json::Value,
}

fn parse_web_bridge_arg() -> Option<String> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--web-bridge" {
            return Some(args.next().unwrap_or_else(|| "127.0.0.1:1421".to_string()));
        }
        if let Some(rest) = arg.strip_prefix("--web-bridge=") {
            return Some(rest.to_string());
        }
    }
    None
}

fn locate_desktop_dist() -> Option<std::path::PathBuf> {
    let cwd = std::env::current_dir().ok()?;
    for cand in [
        cwd.join("web/apps/desktop/dist"),
        cwd.join("../../web/apps/desktop/dist"),
    ] {
        if cand.join("index.html").is_file() {
            return Some(cand);
        }
    }
    None
}

fn content_type_for(path: &std::path::Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}

async fn run_web_bridge(addr: &str) {
    let socket_addr: std::net::SocketAddr = addr
        .parse()
        .expect("invalid --web-bridge socket address (expected 127.0.0.1:PORT)");
    assert!(
        socket_addr.ip().is_loopback(),
        "--web-bridge only permits loopback addresses (127.0.0.1 / ::1)"
    );

    let dist_dir = locate_desktop_dist();
    let state = Arc::new(DesktopState::default());
    let app = axum::Router::new()
        .route(
            "/__tcer_ipc",
            axum::routing::post(
                |axum::extract::State(st): axum::extract::State<Arc<DesktopState>>,
                 axum::Json(req): axum::Json<WebBridgeReq>| async move {
                    let res = tokio::task::spawn_blocking(move || {
                        commands::dispatch_web_bridge_rpc(&st, &req.cmd, &req.args)
                    })
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r);

                    match res {
                        Ok(data) => (
                            axum::http::StatusCode::OK,
                            axum::Json(serde_json::json!({ "ok": true, "data": data })),
                        ),
                        Err(err) => (
                            axum::http::StatusCode::BAD_REQUEST,
                            axum::Json(serde_json::json!({ "ok": false, "error": err })),
                        ),
                    }
                },
            ),
        )
        .fallback(move |uri: axum::http::Uri| {
            let dist = dist_dir.clone();
            async move {
                let Some(root) = dist else {
                    return (
                        axum::http::StatusCode::NOT_FOUND,
                        [(axum::http::header::CONTENT_TYPE, "text/plain; charset=utf-8")],
                        b"desktop dist not built".to_vec(),
                    );
                };
                let raw_path = uri.path().trim_start_matches('/');
                let rel = if raw_path.is_empty() {
                    "index.html"
                } else if raw_path == "favicon.ico" {
                    "assets/tcer_logo_32.png"
                } else {
                    raw_path
                };
                if !rel.contains("..") {
                    let full = root.join(rel);
                    if full.is_file() {
                        if let Ok(bytes) = std::fs::read(&full) {
                            return (
                                axum::http::StatusCode::OK,
                                [(axum::http::header::CONTENT_TYPE, content_type_for(&full))],
                                bytes,
                            );
                        }
                    }
                }
                let index = root.join("index.html");
                if let Ok(bytes) = std::fs::read(&index) {
                    (
                        axum::http::StatusCode::OK,
                        [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")],
                        bytes,
                    )
                } else {
                    (
                        axum::http::StatusCode::NOT_FOUND,
                        [(axum::http::header::CONTENT_TYPE, "text/plain; charset=utf-8")],
                        b"not found".to_vec(),
                    )
                }
            }
        })
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(socket_addr)
        .await
        .expect("failed to bind --web-bridge listener");
    eprintln!("TCER desktop loopback web-bridge listening on http://{socket_addr}");
    axum::serve(listener, app)
        .await
        .expect("web-bridge server exited with error");
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let worker_threads = std::thread::available_parallelism()
        .map(|n| (n.get() / 4).clamp(2, 3))
        .unwrap_or(2);
    let _ = rayon::ThreadPoolBuilder::new()
        .num_threads(worker_threads)
        .thread_name(|idx| format!("tcer-scan-{idx}"))
        .build_global();

    if let Some(addr) = parse_web_bridge_arg() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("failed to create tokio runtime for web-bridge");
        rt.block_on(run_web_bridge(&addr));
        return;
    }

    tauri::Builder::default()
        .manage(Arc::new(DesktopState::default()))
        .invoke_handler(tauri::generate_handler![
            commands::get_bootstrap_bundle,
            commands::list_projects_cmd,
            commands::analyze_project_cmd,
            commands::analyze_workspace_cmd,
            commands::poll_live_telemetry_cmd,
            commands::preview_project_rule_cmd,
            commands::apply_project_rule_cmd,
            commands::list_session_subagents_cmd,
            commands::session_context_anatomy_cmd,
            commands::global_search_cmd,
            commands::peek_session_transcript_cmd,
            commands::spotlight_preview_cmd,
            commands::cancel_analysis_cmd,
            commands::scan_real_projects_cmd,
            commands::resolve_native_session_cmd,
            commands::load_session_transcript_cmd,
            commands::update_transcript_view_cmd,
            commands::read_transcript_content_cmd,
            commands::parse_tool_diff_cmd,
            commands::export_transcript_markdown_cmd,
            commands::collect_artifacts_cmd,
            commands::read_artifact_preview_cmd,
            commands::collect_weekly_cmd,
            commands::export_report_cmd,
            commands::preview_delete_cmd,
            commands::execute_delete_cmd,
            commands::unhide_session_cmd,
            commands::load_termbase_cmd,
            commands::save_termbase_entry_cmd,
            commands::delete_termbase_entry_cmd,
            commands::set_termbase_path_cmd,
            commands::export_termbase_markdown_cmd,
            commands::scan_text_terms_cmd,
            commands::save_llm_config_cmd,
            commands::test_llm_connection_cmd,
            commands::prepare_llm_request_cmd,
            commands::execute_confirmed_llm_cmd,
            commands::list_saved_llm_reports_cmd,
            commands::delete_saved_llm_report_cmd,
            commands::clear_typesafe_cache_cmd,
            commands::save_upload_config_cmd,
            commands::save_upload_prefs_cmd,
            commands::login_upload_server_cmd,
            commands::preview_upload_payload_cmd,
            commands::execute_upload_cmd,
            commands::check_update_cmd,
            commands::apply_update_cmd,
            commands::save_ui_prefs_cmd,
            commands::save_exported_file_cmd,
        ])
        .run(tauri::generate_context!())
        .expect("error while running TCER desktop workbench");
}
