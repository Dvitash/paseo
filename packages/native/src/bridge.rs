use serde_json::{Value, json};
use std::{
    env,
    io::{self, BufRead, BufReader, BufWriter, Write},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
};

#[cfg(target_os = "linux")]
pub(crate) static CHILD_PID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The Node beside the executable (a release bundles one), else Node from PATH.
/// On Windows the desktop has no console, so keep Node's from opening a window,
/// and tell it where this executable is: alerts.mjs plays sounds through it.
pub(crate) fn node() -> io::Result<Command> {
    let exe = env::current_exe()?;
    let bundled = exe.with_file_name(format!("node{}", env::consts::EXE_SUFFIX));
    let command = Command::new(if bundled.is_file() {
        bundled
    } else {
        "node".into()
    });
    #[cfg(windows)]
    let command = {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut command = command;
        // Windows can start Paseo under a compatibility shim (PCA's
        // DetectorsAppHealth). Children inherit it, and Edge then exits at
        // once with code 0, so story previews fail. Keep it to Paseo.
        command
            .creation_flags(CREATE_NO_WINDOW)
            .env("PASEO_NATIVE_EXE", &exe)
            .env_remove("__COMPAT_LAYER");
        command
    };
    Ok(command)
}

#[derive(Clone)]
pub struct Sender(mpsc::Sender<Value>);

impl Sender {
    pub fn send(&self, command: Value) {
        // The reader reports disconnection even if the last write failed.
        let _ = self.0.send(command);
    }
}

pub fn connect() -> (Sender, async_channel::Receiver<Value>) {
    let (tx, commands) = mpsc::channel();
    let (events, rx) = async_channel::bounded(256);
    thread::spawn(move || {
        let message = match run(commands, &events) {
            Ok(()) => "Paseo connection helper stopped".to_string(),
            Err(err) => format!("Could not run Paseo connection helper: {err}"),
        };
        let _ = events.send_blocking(json!({"type":"status","connected":false,"message":message}));
    });
    (Sender(tx), rx)
}

// Keep the SDK outside the renderer. Only the I/O threads ever wait on a pipe or parse JSON.
fn run(commands: mpsc::Receiver<Value>, events: &async_channel::Sender<Value>) -> io::Result<()> {
    let bundle = env::current_exe()?.with_file_name("bridge.mjs");
    let mut command = node()?;
    // Launchers started before setup can lack the user's daemon URL.
    #[cfg(windows)]
    if env::var_os("PASEO_URL").is_none()
        && let Ok(url) = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
            .open_subkey("Environment")
            .and_then(|key| key.get_value::<String, _>("PASEO_URL"))
    {
        command.env("PASEO_URL", url);
    }
    if bundle.is_file() {
        command.arg(bundle);
    } else {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        command
            .current_dir(root)
            .args(["--import", "tsx", "bridge.mjs"]);
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    #[cfg(target_os = "linux")]
    CHILD_PID.store(child.id(), std::sync::atomic::Ordering::Relaxed);
    let mut input = BufWriter::new(child.stdin.take().unwrap());
    let output = BufReader::new(child.stdout.take().unwrap());
    thread::spawn(move || {
        for command in commands {
            if serde_json::to_writer(&mut input, &command).is_err()
                || input.write_all(b"\n").and_then(|_| input.flush()).is_err()
            {
                break;
            }
        }
    });
    for line in output.lines() {
        let event = match serde_json::from_str::<Value>(&line?) {
            Ok(event) => event,
            Err(error) => {
                eprintln!("Invalid Paseo bridge event: {error}");
                continue;
            }
        };
        if events.send_blocking(event).is_err() {
            break;
        }
    }
    child.wait()?;
    Ok(())
}
