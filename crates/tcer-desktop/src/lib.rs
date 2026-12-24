/// Shared command & IPC handler entrypoints for the Tauri v2 desktop application.
pub fn app_version() -> &'static str {
    tcer_core::VERSION
}

pub fn metric_schema_json() -> String {
    serde_json::to_string(&tcer_core::metric_defs::schema_bundle())
        .expect("serialize metric_defs schema")
}
