use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(root, &path, out);
        } else if path.is_file() {
            if let Ok(rel) = path.strip_prefix(root) {
                let rel_slash = rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                if let Ok(abs) = fs::canonicalize(&path) {
                    out.push((rel_slash, abs));
                }
            }
        }
    }
}

fn main() {
    println!("cargo:rerun-if-changed=../../web/apps/server/dist");
    let dist_root = Path::new("../../web/apps/server/dist");
    let mut files = Vec::new();
    if dist_root.is_dir() {
        collect_files(dist_root, dist_root, &mut files);
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut code = String::from(
        "pub fn get_embedded_asset(rel: &str) -> Option<&'static [u8]> {\n    match rel {\n",
    );
    for (rel, abs) in &files {
        let abs_str = abs.to_string_lossy();
        code.push_str(&format!(
            "        {:?} => Some(include_bytes!({:?})),\n",
            rel, abs_str
        ));
    }
    code.push_str("        _ => None,\n    }\n}\n");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    fs::write(out_dir.join("embedded_frontend.rs"), code).expect("write embedded_frontend.rs");
}
