use std::{env, fs, os::unix::process::CommandExt, panic, path::PathBuf, process::Command};

fn driver_record() -> Option<(PathBuf, String)> {
    let version = fs::read_to_string("/proc/driver/nvidia/version").ok()?;
    let state = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(env::var_os("HOME")?).join(".local/state")))?;
    Some((state.join("paseo-native/lost-device"), version))
}

pub(super) fn prepare() {
    // Respect explicit driver selection. This also prevents a relaunch loop.
    if env::var_os("VK_DRIVER_FILES").is_some() || env::var_os("VK_ICD_FILENAMES").is_some() {
        return;
    }
    let Ok(exe) = env::current_exe() else { return };
    let Some(driver) = [
        PathBuf::from("/usr/share/vulkan/icd.d/lvp_icd.json"),
        PathBuf::from("/usr/share/vulkan/icd.d/lvp_icd.x86_64.json"),
        exe.with_file_name("lvp_icd.json"),
    ]
    .into_iter()
    .find(|path| path.is_file()) else {
        return;
    };

    let restart = move || {
        let error = Command::new(&exe)
            .args(env::args_os().skip(1))
            .env("VK_DRIVER_FILES", &driver)
            .env_remove("ZED_DEVICE_ID")
            .exec();
        eprintln!("Paseo could not restart with Mesa: {error}");
    };
    let record = driver_record();
    if let Some((path, version)) = &record
        && fs::read_to_string(path).as_ref().ok() == Some(version)
    {
        restart();
    }

    // Blade panics on VK_ERROR_DEVICE_LOST. Unwinding through its locked queue
    // triggers a second panic during teardown, so replace the process first.
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        if info
            .location()
            .is_some_and(|loc| loc.file().ends_with("/vulkan/command.rs"))
            && info
                .payload_as_str()
                .is_some_and(|s| s.starts_with("GPU has crashed"))
        {
            eprintln!("Paseo lost its Vulkan device. Restarting with Mesa.");
            if let Some((path, version)) = &record {
                // Try hardware again after an NVIDIA driver update.
                if let Some(parent) = path.parent() {
                    let _ = fs::create_dir_all(parent).and_then(|_| fs::write(path, version));
                }
            }
            restart();
        }
        previous(info);
    }));
}
