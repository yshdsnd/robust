use std::env;
use std::fs;
use std::path::{Path, PathBuf};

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

fn generate_embedded_script(workspace_root: &Path, out_dir: &str) {
    println!("cargo:rerun-if-env-changed=ROBUST_EMBED_SCRIPT");
    println!("cargo:rerun-if-env-changed=ROBUST_EMBED_NAME");

    let out_path = Path::new(out_dir).join("embedded_script.rs");
    let script_env = env::var("ROBUST_EMBED_SCRIPT").unwrap_or_default();
    let script_env = script_env.trim();

    if script_env.is_empty() {
        fs::write(
            out_path,
            "const EMBEDDED_SCRIPT: Option<&str> = None;\nconst EMBEDDED_SCRIPT_NAME: Option<&str> = None;\n",
        )
        .unwrap();
        return;
    }

    if env::var_os("CARGO_FEATURE_ROSH").is_none() {
        panic!("ROBUST_EMBED_SCRIPT requires the `rosh` feature to be enabled");
    }

    let raw_path = PathBuf::from(script_env);
    let script_path = if raw_path.is_absolute() {
        raw_path
    } else if raw_path.is_file() {
        raw_path
    } else {
        workspace_root.join(&raw_path)
    };

    println!("cargo:rerun-if-changed={}", script_path.display());

    let content = fs::read_to_string(&script_path).unwrap_or_else(|e| {
        panic!(
            "ROBUST_EMBED_SCRIPT: failed to read '{}': {e}",
            script_path.display()
        )
    });

    let name = env::var("ROBUST_EMBED_NAME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            script_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("embedded.sh")
                .to_string()
        });

    let code = format!(
        "const EMBEDDED_SCRIPT: Option<&str> = Some({content:?});\nconst EMBEDDED_SCRIPT_NAME: Option<&str> = Some({name:?});\n"
    );
    fs::write(out_path, code).unwrap();
}

fn main() {
    let manifest_dir = env::var("CARGO_MANIFEST_DIR").unwrap();
    let crates_dir = Path::new(&manifest_dir).parent().unwrap();
    let workspace_root = crates_dir.parent().unwrap();
    let out_dir = env::var("OUT_DIR").unwrap();

    println!("cargo:rerun-if-changed=build.rs");

    generate_embedded_script(workspace_root, &out_dir);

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

    let mut code =
        String::from("fn crate_version(crate_name: &str) -> &'static str {\n    match crate_name {\n");
    for (name, ver) in &entries {
        code.push_str(&format!("        {name:?} => {ver:?},\n"));
    }
    code.push_str("        _ => env!(\"CARGO_PKG_VERSION\"),\n    }\n}\n");

    let out_path = Path::new(&out_dir).join("applet_versions.rs");
    fs::write(out_path, code).unwrap();
}
