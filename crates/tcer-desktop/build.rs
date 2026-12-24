use std::fs;
use std::path::Path;

fn main() {
    let dist = Path::new("../../web/apps/desktop/dist");
    println!("cargo:rerun-if-changed=../../web/apps/desktop/dist");
    if !dist.join("index.html").is_file() {
        let _ = fs::create_dir_all(dist);
        let _ = fs::write(
            dist.join("index.html"),
            "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"UTF-8\"><title>TCER</title></head><body style=\"background:#0a0c10;color:#e5e7eb;font-family:sans-serif;padding:32px\">请先在仓库根目录运行 <code>pnpm install &amp;&amp; pnpm -r build</code> 构建前端资源后重新编译。</body></html>",
        );
    }
    tauri_build::build();
}
