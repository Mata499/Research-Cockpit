mod build_frontend;

use serde_json::Value;
use std::{env, fs, path::PathBuf};

fn configured_frontend(value: &Value) -> Option<Value> {
    value.get("build").and_then(|build| {
        build
            .get("frontendDist")
            .or_else(|| build.get("frontend-dist"))
            .cloned()
    })
}

fn main() {
    println!("cargo:rerun-if-changed=build_frontend.rs");
    println!("cargo:rerun-if-env-changed=TAURI_CONFIG");
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let config: Value = serde_json::from_str(
        &fs::read_to_string(root.join("tauri.conf.json")).expect("read tauri.conf.json"),
    )
    .expect("parse tauri.conf.json");
    let mut frontend = configured_frontend(&config);
    let windows_config = root.join("tauri.windows.conf.json");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") && windows_config.is_file() {
        let config: Value = serde_json::from_str(
            &fs::read_to_string(&windows_config).expect("read tauri.windows.conf.json"),
        )
        .expect("parse tauri.windows.conf.json");
        frontend = configured_frontend(&config).or(frontend);
    }
    if let Ok(overrides) = env::var("TAURI_CONFIG") {
        let overrides: Value = serde_json::from_str(&overrides).expect("parse TAURI_CONFIG");
        frontend = configured_frontend(&overrides).or(frontend);
    }
    let frontend = frontend
        .as_ref()
        .and_then(Value::as_str)
        .expect("frontendDist must be a relative directory containing index.html");
    // Dev/test may use devUrl without generating dist. Release must embed index.html.
    if env::var("PROFILE").as_deref() == Ok("release") {
        build_frontend::validate_frontend_directory(&root, frontend)
            .unwrap_or_else(|error| panic!("Invalid embedded frontend configuration: {error}"));
    }
    tauri_build::build()
}
