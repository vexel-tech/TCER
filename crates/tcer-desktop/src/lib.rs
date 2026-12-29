//! TCER Workbench 3.0 — Tauri v2 Desktop Host Library.

pub mod commands;

use std::sync::Arc;

use commands::DesktopState;

// The default debug build supports --web-bridge. Cargo resolves dependencies
// for both profiles, even though the normal release omits the bridge below.
#[cfg(not(any(debug_assertions, feature = "dev-web-bridge")))]
use axum as _;

#[cfg(any(debug_assertions, feature = "dev-web-bridge"))]
mod dev_bridge {
    use std::path::{Component, Path, PathBuf};
    use std::sync::Arc;

    use crate::commands::{self, DesktopState};

    #[derive(serde::Deserialize)]
    struct WebBridgeReq {
        cmd: String,
        #[serde(default)]
        args: serde_json::Value,
    }

    pub fn parse_web_bridge_arg() -> Option<String> {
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

    fn locate_desktop_dist() -> Option<PathBuf> {
        let cwd = std::env::current_dir().ok()?;
        for cand in [
            cwd.join("web/apps/desktop/dist"),
            cwd.join("../../web/apps/desktop/dist"),
        ] {
            if cand.join("index.html").is_file() {
                if let Ok(canon) = std::fs::canonicalize(&cand) {
                    return Some(canon);
                }
            }
        }
        None
    }

    fn content_type_for(path: &Path) -> &'static str {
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
            "jpg" | "jpeg" => "image/jpeg",
            "ico" => "image/x-icon",
            "woff2" => "font/woff2",
            _ => "application/octet-stream",
        }
    }

    fn is_loopback_host_header(headers: &axum::http::HeaderMap, port: u16) -> bool {
        let Some(host) = headers
            .get(axum::http::header::HOST)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
        else {
            return false;
        };
        let allowed = [
            format!("127.0.0.1:{port}"),
            format!("localhost:{port}"),
            format!("[::1]:{port}"),
        ];
        if !allowed.iter().any(|a| host.eq_ignore_ascii_case(a)) {
            return false;
        }
        if let Some(origin) = headers
            .get(axum::http::header::ORIGIN)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
        {
            let allowed_origins = [
                format!("http://127.0.0.1:{port}"),
                format!("http://localhost:{port}"),
                format!("http://[::1]:{port}"),
            ];
            if !allowed_origins
                .iter()
                .any(|o| origin.eq_ignore_ascii_case(o))
            {
                return false;
            }
        }
        true
    }

    fn resolve_contained_static_file(canon_root: &Path, rel: &str) -> Option<PathBuf> {
        let rel_path = Path::new(rel);
        for comp in rel_path.components() {
            match comp {
                Component::Normal(_) | Component::CurDir => {}
                Component::Prefix(_) | Component::RootDir | Component::ParentDir => return None,
            }
        }
        let candidate = canon_root.join(rel_path);
        let canon = std::fs::canonicalize(&candidate).ok()?;
        if canon.starts_with(canon_root) && canon.is_file() {
            Some(canon)
        } else {
            None
        }
    }

    pub async fn run_web_bridge(addr: &str) {
        let socket_addr: std::net::SocketAddr = addr
            .parse()
            .expect("invalid --web-bridge socket address (expected 127.0.0.1:PORT)");
        assert!(
            socket_addr.ip().is_loopback(),
            "--web-bridge only permits loopback addresses (127.0.0.1 / ::1)"
        );

        let listener = tokio::net::TcpListener::bind(socket_addr)
            .await
            .expect("failed to bind --web-bridge listener");
        let bound_addr = listener.local_addr().expect("bound local_addr");
        let bound_port = bound_addr.port();

        let dist_dir = locate_desktop_dist();
        let state = Arc::new(DesktopState::default());
        let app = axum::Router::new()
            .route(
                "/__tcer_ipc",
                axum::routing::post(
                    move |axum::extract::State(st): axum::extract::State<Arc<DesktopState>>,
                          headers: axum::http::HeaderMap,
                          axum::Json(req): axum::Json<WebBridgeReq>| async move {
                        if !is_loopback_host_header(&headers, bound_port) {
                            return (
                                axum::http::StatusCode::FORBIDDEN,
                                axum::Json(serde_json::json!({
                                    "ok": false,
                                    "error": "forbidden: invalid Host or Origin header"
                                })),
                            );
                        }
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
            .fallback(move |headers: axum::http::HeaderMap, uri: axum::http::Uri| {
                let dist = dist_dir.clone();
                async move {
                    if !is_loopback_host_header(&headers, bound_port) {
                        return (
                            axum::http::StatusCode::FORBIDDEN,
                            [(axum::http::header::CONTENT_TYPE, "text/plain; charset=utf-8")],
                            b"forbidden".to_vec(),
                        );
                    }
                    let Some(canon_root) = dist else {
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
                    if let Some(full) = resolve_contained_static_file(&canon_root, rel) {
                        if let Ok(bytes) = std::fs::read(&full) {
                            return (
                                axum::http::StatusCode::OK,
                                [(axum::http::header::CONTENT_TYPE, content_type_for(&full))],
                                bytes,
                            );
                        }
                    }
                    if let Some(index) = resolve_contained_static_file(&canon_root, "index.html") {
                        if let Ok(bytes) = std::fs::read(&index) {
                            return (
                                axum::http::StatusCode::OK,
                                [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")],
                                bytes,
                            );
                        }
                    }
                    (
                        axum::http::StatusCode::NOT_FOUND,
                        [(axum::http::header::CONTENT_TYPE, "text/plain; charset=utf-8")],
                        b"not found".to_vec(),
                    )
                }
            })
            .with_state(state);

        eprintln!("TCER desktop loopback web-bridge listening on http://{bound_addr}");
        axum::serve(listener, app)
            .await
            .expect("web-bridge server exited with error");
    }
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

    #[cfg(any(debug_assertions, feature = "dev-web-bridge"))]
    if let Some(addr) = dev_bridge::parse_web_bridge_arg() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("failed to create tokio runtime for web-bridge");
        rt.block_on(dev_bridge::run_web_bridge(&addr));
        return;
    }

    tauri::Builder::default()
        .manage(Arc::new(DesktopState::default()))
        .invoke_handler(tauri::generate_handler![
            commands::get_bootstrap_bundle,
            commands::list_projects_cmd,
            commands::analyze_project_cmd,
            commands::analyze_workspace_cmd,
            commands::peek_workspace_cmd,
            commands::activate_cached_workspace_cmd,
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
