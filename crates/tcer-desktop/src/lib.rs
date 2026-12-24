//! TCER Workbench 3.0 — Tauri v2 Desktop Host Library.

pub mod commands;

use std::sync::Arc;

use commands::DesktopState;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(Arc::new(DesktopState::default()))
        .invoke_handler(tauri::generate_handler![
            commands::get_bootstrap_bundle,
            commands::list_projects_cmd,
            commands::analyze_project_cmd,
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
        ])
        .run(tauri::generate_context!())
        .expect("error while running TCER desktop workbench");
}
