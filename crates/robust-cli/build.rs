use std::env;
use std::fs;
use std::path::Path;

fn extract_package_version(toml: &str) -> Option<String> {
    let mut in_pkg = false;
    for line in toml.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_pkg = t == "[package]";
            continue;
        }
        if in_pkg {
            if let Some(rest) = t.strip_prefix("version") {
                let rest = rest.trim_start();
                if let Some(val) = rest.strip_prefix('=') {
                    let val = val.trim().trim_matches('"');
                    if !val.is_empty() {
                        return Some(val.to_string());
                    }
                }
            }
        }
    }
    None
}

fn main() {
    let manifest_dir = env::var("CARGO_MANIFEST_DIR").unwrap();
    let crates_dir = Path::new(&manifest_dir).parent().unwrap();
    let out_dir = env::var("OUT_DIR").unwrap();

    println!("cargo:rerun-if-changed=build.rs");

    let mut entries: Vec<(String, String)> = Vec::new();
    if let Ok(rd) = fs::read_dir(crates_dir) {
        for ent in rd.flatten() {
            let fname = ent.file_name().to_string_lossy().into_owned();
            if !fname.starts_with("cmd-") {
                continue;
            }
            let cargo_toml = ent.path().join("Cargo.toml");
            if cargo_toml.is_file() {
                println!("cargo:rerun-if-changed={}", cargo_toml.display());
                if let Ok(content) = fs::read_to_string(&cargo_toml) {
                    if let Some(ver) = extract_package_version(&content) {
                        entries.push((fname, ver));
                    }
                }
            }
        }
    }
    entries.sort();

    let mut code = String::from("fn crate_version(crate_name: &str) -> &'static str {\n    match crate_name {\n");
    for (name, ver) in &entries {
        code.push_str(&format!("        {name:?} => {ver:?},\n"));
    }
    code.push_str("        _ => env!(\"CARGO_PKG_VERSION\"),\n    }\n}\n");

    let out_path = Path::new(&out_dir).join("applet_versions.rs");
    fs::write(out_path, code).unwrap();
}
