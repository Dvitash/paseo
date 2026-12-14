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
    let exe = env::current_exe()?;
    let bundle = exe.with_file_name("bridge.mjs");
    let node = exe.with_file_name("node");
    let mut command = Command::new(if node.is_file() { node } else { "node".into() });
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
