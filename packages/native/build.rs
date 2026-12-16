use std::{env, process::Command};

fn main() {
    for path in [
        "icons.mjs",
        "assets/providers",
        "../app/assets/icons",
        "../app/assets/images/butterfly-white.svg",
        "../app/src/components/icons",
        "../../package-lock.json",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    let status = Command::new("node")
        .arg("icons.mjs")
        .status()
        .expect("Node is required to render Paseo icons");
    assert!(status.success(), "Failed to render Paseo icons");

    // Releases replace the running desktop in place (workspace/reload.rs).
    println!("cargo::rustc-check-cfg=cfg(self_update)");
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if os == "linux" || os == "windows" {
        println!("cargo:rustc-cfg=self_update");
    }
    if os == "windows" {
        for path in [
            "windows/paseo.rc",
            "windows/paseo.manifest",
            "assets/paseo.ico",
        ] {
            println!("cargo:rerun-if-changed={path}");
        }
        embed_resource::compile("windows/paseo.rc", embed_resource::NONE)
            .manifest_required()
            .unwrap();
    }
}
