//! TCER Workbench 3.0 — Tauri v2 Desktop Host Library.

pub mod commands;

use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use commands::DesktopState;
use tauri::{Manager, PhysicalPosition, PhysicalSize, WindowEvent};
use tcer_core::prefs::ui::WindowBounds;

const MIN_WINDOW_WIDTH: u32 = 920;
const MIN_WINDOW_HEIGHT: u32 = 640;
const MAX_WINDOW_DIM: u32 = 16_384;
const MIN_VISIBLE_OVERLAP_X: i64 = 120;
const MIN_VISIBLE_OVERLAP_Y: i64 = 60;
const OFF_SCREEN_SENTINEL: i32 = -30_000;
const BOUNDS_PERSIST_DEBOUNCE_MS: u64 = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WorkAreaRect {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

fn validate_window_bounds(
    bounds: &WindowBounds,
    work_areas: &[WorkAreaRect],
) -> Option<WindowBounds> {
    if bounds.x <= OFF_SCREEN_SENTINEL || bounds.y <= OFF_SCREEN_SENTINEL {
        return None;
    }
    if bounds.width < MIN_WINDOW_WIDTH
        || bounds.height < MIN_WINDOW_HEIGHT
        || bounds.width > MAX_WINDOW_DIM
        || bounds.height > MAX_WINDOW_DIM
    {
        return None;
    }
    if work_areas.is_empty() {
        return None;
    }

    let bx0 = i64::from(bounds.x);
    let by0 = i64::from(bounds.y);
    let bx1 = bx0 + i64::from(bounds.width);
    let by1 = by0 + i64::from(bounds.height);

    let mut best_area: i64 = 0;
    let mut best_mon: Option<WorkAreaRect> = None;

    for &mon in work_areas {
        if mon.width == 0 || mon.height == 0 {
            continue;
        }
        let mx0 = i64::from(mon.x);
        let my0 = i64::from(mon.y);
        let mx1 = mx0 + i64::from(mon.width);
        let my1 = my0 + i64::from(mon.height);

        let overlap_x = bx1.min(mx1) - bx0.max(mx0);
        let overlap_y = by1.min(my1) - by0.max(my0);
        if overlap_x >= MIN_VISIBLE_OVERLAP_X && overlap_y >= MIN_VISIBLE_OVERLAP_Y {
            let area = overlap_x.saturating_mul(overlap_y);
            if area > best_area {
                best_area = area;
                best_mon = Some(mon);
            }
        }
    }

    let mon = best_mon?;
    let clamped_w = bounds
        .width
        .min(mon.width)
        .max(MIN_WINDOW_WIDTH.min(mon.width));
    let clamped_h = bounds
        .height
        .min(mon.height)
        .max(MIN_WINDOW_HEIGHT.min(mon.height));

    // Keep the top titlebar strip reachable inside the chosen monitor work area.
    let min_y = i64::from(mon.y);
    let max_y = (i64::from(mon.y) + i64::from(mon.height) - MIN_VISIBLE_OVERLAP_Y).max(min_y);
    let clamped_y = by0.clamp(min_y, max_y) as i32;

    let min_x = i64::from(mon.x) - i64::from(clamped_w) + MIN_VISIBLE_OVERLAP_X;
    let max_x = i64::from(mon.x) + i64::from(mon.width) - MIN_VISIBLE_OVERLAP_X;
    let clamped_x = if min_x <= max_x {
        bx0.clamp(min_x, max_x) as i32
    } else {
        mon.x
    };

    Some(WindowBounds {
        x: clamped_x,
        y: clamped_y,
        width: clamped_w,
        height: clamped_h,
        maximized: bounds.maximized,
    })
}

fn persist_window_bounds(bounds: &WindowBounds) {
    if let Ok(val) = serde_json::to_value(bounds) {
        let mut patch = serde_json::Map::new();
        patch.insert("window_bounds".to_string(), val);
        let _ = commands::save_ui_prefs_inner(patch);
    }
}

fn restore_window_bounds(win: &tauri::WebviewWindow) -> Option<WindowBounds> {
    let saved = tcer_core::prefs::ui::load_typed().window_bounds?;
    let monitors = win.available_monitors().ok()?;
    let work_areas: Vec<WorkAreaRect> = monitors
        .into_iter()
        .map(|m| {
            let wa = m.work_area();
            WorkAreaRect {
                x: wa.position.x,
                y: wa.position.y,
                width: wa.size.width,
                height: wa.size.height,
            }
        })
        .collect();
    let valid = validate_window_bounds(&saved, &work_areas)?;
    let _ = win.set_size(PhysicalSize::new(valid.width, valid.height));
    let _ = win.set_position(PhysicalPosition::new(valid.x, valid.y));
    if valid.maximized {
        let _ = win.maximize();
    }
    Some(valid)
}

#[cfg(windows)]
fn set_webview_memory_target(win: &tauri::WebviewWindow, minimized: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
        ICoreWebView2_19,
    };
    use windows_core::Interface;

    // Keep the document running so the delayed cache release can still fire.
    // Older WebView2 runtimes may not expose this optional interface.
    let _ = win.with_webview(move |webview| {
        // SAFETY: Tauri runs this callback on the WebView's owning UI thread.
        // All COM references stay inside the callback.
        unsafe {
            let Ok(core) = webview.controller().CoreWebView2() else { return };
            let Ok(view) = core.cast::<ICoreWebView2_19>() else { return };
            let _ = view.SetMemoryUsageTargetLevel(if minimized {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
            } else {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
            });
        }
    });
}

fn attach_window_bounds_listener(
    win: &tauri::WebviewWindow,
    initial_bounds: Option<WindowBounds>,
) {
    let (tx, rx) = mpsc::channel::<WindowBounds>();
    let _ = std::thread::Builder::new()
        .name("tcer-window-bounds".to_string())
        .spawn(move || {
            while let Ok(mut pending) = rx.recv() {
                loop {
                    match rx.recv_timeout(Duration::from_millis(BOUNDS_PERSIST_DEBOUNCE_MS)) {
                        Ok(newer) => pending = newer,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            persist_window_bounds(&pending);
                            break;
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                            persist_window_bounds(&pending);
                            return;
                        }
                    }
                }
            }
        });

    let last_normal = Arc::new(Mutex::new(initial_bounds));
    let win_handle = win.clone();
    #[cfg(windows)]
    let was_minimized = std::sync::atomic::AtomicBool::new(false);
    win.on_window_event(move |event| {
        if !matches!(event, WindowEvent::Resized(_) | WindowEvent::Moved(_)) {
            return;
        }
        let Ok(minimized) = win_handle.is_minimized() else { return };
        #[cfg(windows)]
        if was_minimized.swap(minimized, std::sync::atomic::Ordering::Relaxed) != minimized {
            set_webview_memory_target(&win_handle, minimized);
        }
        if minimized {
            return;
        }
        let is_maximized = win_handle.is_maximized().unwrap_or(false);
        if is_maximized {
            let candidate = {
                let guard = last_normal.lock().unwrap_or_else(|e| e.into_inner());
                guard.clone().map(|mut b| {
                    b.maximized = true;
                    b
                })
            };
            if let Some(b) = candidate {
                let _ = tx.send(b);
            }
            return;
        }

        let (Ok(pos), Ok(size)) = (win_handle.outer_position(), win_handle.inner_size()) else {
            return;
        };
        if pos.x <= OFF_SCREEN_SENTINEL
            || pos.y <= OFF_SCREEN_SENTINEL
            || size.width < MIN_WINDOW_WIDTH
            || size.height < MIN_WINDOW_HEIGHT
            || size.width > MAX_WINDOW_DIM
            || size.height > MAX_WINDOW_DIM
        {
            return;
        }
        let bounds = WindowBounds {
            x: pos.x,
            y: pos.y,
            width: size.width,
            height: size.height,
            maximized: false,
        };
        {
            let mut guard = last_normal.lock().unwrap_or_else(|e| e.into_inner());
            *guard = Some(bounds.clone());
        }
        let _ = tx.send(bounds);
    });
}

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
        .setup(|app| {
            if let Some(win) = app.get_webview_window("main") {
                #[cfg(target_os = "macos")]
                {
                    let _ = win.set_title_bar_style(tauri::TitleBarStyle::Overlay);
                }

                let restored = restore_window_bounds(&win);
                let initial_normal = restored.or_else(|| {
                    let (Ok(pos), Ok(size)) = (win.outer_position(), win.inner_size()) else {
                        return None;
                    };
                    if pos.x > OFF_SCREEN_SENTINEL
                        && pos.y > OFF_SCREEN_SENTINEL
                        && size.width >= MIN_WINDOW_WIDTH
                        && size.height >= MIN_WINDOW_HEIGHT
                        && size.width <= MAX_WINDOW_DIM
                        && size.height <= MAX_WINDOW_DIM
                    {
                        Some(WindowBounds {
                            x: pos.x,
                            y: pos.y,
                            width: size.width,
                            height: size.height,
                            maximized: false,
                        })
                    } else {
                        None
                    }
                });
                attach_window_bounds_listener(&win, initial_normal);

                // Always unconditionally show the main window so startup errors can never leave it hidden.
                let _ = win.show();
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_bootstrap_bundle,
            commands::list_projects_cmd,
            commands::analyze_project_cmd,
            commands::analyze_workspace_cmd,
            commands::sidebar_sessions_cmd,
            commands::peek_workspace_cmd,
            commands::activate_cached_workspace_cmd,
            commands::release_idle_caches_cmd,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_window_bounds_multi_monitor_and_minimized_guards() {
        let monitors = vec![
            WorkAreaRect {
                x: -1920,
                y: 0,
                width: 1920,
                height: 1040,
            },
            WorkAreaRect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1040,
            },
        ];

        // Normal bounds on primary monitor pass unchanged
        let ok = WindowBounds {
            x: 120,
            y: 80,
            width: 1400,
            height: 860,
            maximized: false,
        };
        assert_eq!(validate_window_bounds(&ok, &monitors), Some(ok.clone()));

        // Valid negative coordinate on left secondary monitor passes
        let left_ok = WindowBounds {
            x: -1700,
            y: 60,
            width: 1400,
            height: 860,
            maximized: true,
        };
        assert_eq!(
            validate_window_bounds(&left_ok, &monitors),
            Some(left_ok.clone())
        );

        // Windows minimized sentinel (-32000, -32000) must be rejected
        let minimized = WindowBounds {
            x: -32_000,
            y: -32_000,
            width: 1400,
            height: 860,
            maximized: false,
        };
        assert_eq!(validate_window_bounds(&minimized, &monitors), None);

        // Completely off-screen (e.g. disconnected right monitor) must be rejected
        let offscreen = WindowBounds {
            x: 2400,
            y: 100,
            width: 1400,
            height: 860,
            maximized: false,
        };
        assert_eq!(validate_window_bounds(&offscreen, &monitors), None);

        // Smaller than minWidth / minHeight must be rejected
        let too_small = WindowBounds {
            x: 100,
            y: 100,
            width: 600,
            height: 400,
            maximized: false,
        };
        assert_eq!(validate_window_bounds(&too_small, &monitors), None);

        // Window larger than current monitor work area gets clamped cleanly
        let oversized = WindowBounds {
            x: 50,
            y: -20,
            width: 2400,
            height: 1400,
            maximized: false,
        };
        let clamped = validate_window_bounds(&oversized, &monitors).expect("clamped");
        assert_eq!(clamped.width, 1920);
        assert_eq!(clamped.height, 1040);
        assert_eq!(clamped.y, 0);
    }
}
