use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn find_webview2_loader_dll(target_profile_dir: &Path, arch_dir: &str) -> Option<PathBuf> {
    let build_dir = target_profile_dir.join("build");
    if let Ok(entries) = fs::read_dir(&build_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("webview2-com-sys-") {
                let candidate = entry.path().join("out").join(arch_dir).join("WebView2Loader.dll");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/walle.rc");
    println!("cargo:rerun-if-changed=assets/walle.ico");

    let Ok(out_dir) = env::var("OUT_DIR") else {
        return;
    };
    let out_path = PathBuf::from(&out_dir);

    // Embed Windows application icon via windres on GNU targets
    if let Ok(manifest_dir) = env::var("CARGO_MANIFEST_DIR") {
        let assets_dir = PathBuf::from(&manifest_dir).join("assets");
        let rc_file = assets_dir.join("walle.rc");
        let ico_file = assets_dir.join("walle.ico");
        if rc_file.is_file() && ico_file.is_file() {
            let res_obj = out_path.join("walle_res.o");
            if let Ok(status) = Command::new("windres")
                .current_dir(&assets_dir)
                .args(["walle.rc", "-O", "coff", "-o"])
                .arg(&res_obj)
                .status()
            {
                if status.success() && res_obj.is_file() {
                    println!("cargo:rustc-link-arg-bins={}", res_obj.display());
                }
            }
        }
    }

    // Copy WebView2Loader.dll beside executable
    let Some(target_profile_dir) = out_path
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
    else {
        return;
    };

    let arch_dir = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("x86_64") => "x64",
        Ok("x86") => "x86",
        Ok("aarch64") => "arm64",
        _ => return,
    };

    if let Some(src) = find_webview2_loader_dll(target_profile_dir, arch_dir) {
        let dest = target_profile_dir.join("WebView2Loader.dll");
        let _ = fs::copy(src, dest);
    }
}
