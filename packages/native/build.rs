use std::process::Command;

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
}
