use std::{env, os::unix::process::CommandExt, panic, path::PathBuf, process::Command};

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
            // Only the replacement process uses Mesa. A fresh launch retries the GPU.
            eprintln!("Paseo lost its Vulkan device. Using software rendering for this session.");
            let error = Command::new(&exe)
                .args(env::args_os().skip(1))
                .env("VK_DRIVER_FILES", &driver)
                .env(
                    "LP_NUM_THREADS",
                    env::var_os("LP_NUM_THREADS").unwrap_or_else(|| "2".into()),
                )
                .env_remove("ZED_DEVICE_ID")
                .exec();
            eprintln!("Paseo could not restart with Mesa: {error}");
        }
        previous(info);
    }));
}
