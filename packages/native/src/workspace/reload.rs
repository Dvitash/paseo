use super::*;
#[cfg(target_os = "linux")]
use rustix::{
    fs::{MemfdFlags, memfd_create},
    process::{Pid, WaitOptions, waitpid},
};
use serde::Serialize;
#[cfg(windows)]
use std::path::PathBuf;
use std::{
    cell::Cell,
    fs,
    io::{self, BufWriter, Write},
    process::Command,
    rc::Rc,
    time::Duration,
};
#[cfg(target_os = "linux")]
use std::{fs::File, io::Seek, os::unix::process::CommandExt, sync::atomic::Ordering};

const HANDOFF: &str = "--resume-update";

#[derive(Default)]
pub(super) struct Pending {
    pub(super) last_input: Rc<Cell<Option<Instant>>>,
    pub(super) reconnecting: bool,
    pub(super) directory_ready: bool,
    pub(super) explorer: Option<crate::explorer::Reload>,
    pub(super) list: Option<ListOffset>,
    pub(super) projects: Option<Point<Pixels>>,
    pub(super) adhoc: Option<Point<Pixels>>,
}

// Only the replacement process gets this data. Never put prompts, file paths or
// attachment ownership in the bridge's persistent layout or command line.
#[derive(Serialize, Deserialize)]
pub(crate) struct Handoff {
    #[cfg(target_os = "linux")]
    bridge_pid: u32,
    // The process that named the pasted temporary files. exec keeps the PID on
    // Linux; on Windows the replacement is a new process that adopts them.
    #[serde(default)]
    paste_owner: Option<u32>,
    bounds: Bounds<Pixels>,
    maximized: bool,
    fullscreen: bool,
    nav: Navigation,
    serial: u64,
    tabs: HashMap<String, SavedTab>,
    focused_input: Option<String>,
    board_chat: Option<String>,
    new_workspace: Option<String>,
    cwd: String,
    display: Value,
    plugins: Value,
    explorer: Option<crate::explorer::Reload>,
    collapsed: HashSet<String>,
    list: (usize, Pixels),
    projects: Point<Pixels>,
    adhoc: Point<Pixels>,
}

#[derive(Serialize, Deserialize)]
enum SavedTab {
    Projects,
    Terminal {
        cwd: String,
        offset: usize,
    },
    Conversation {
        cwd: String,
        composer: Value,
        scroll: Value,
        resume: Value,
    },
}

impl Handoff {
    pub(crate) fn bounds(&self) -> WindowBounds {
        if self.fullscreen {
            WindowBounds::Fullscreen(self.bounds)
        } else if self.maximized {
            WindowBounds::Maximized(self.bounds)
        } else {
            WindowBounds::Windowed(self.bounds)
        }
    }

    #[cfg(target_os = "linux")]
    fn exec(&self, executable: &Path) -> io::Result<()> {
        let mut file = File::from(memfd_create("paseo-update", MemfdFlags::CLOEXEC)?);
        let mut out = BufWriter::new(&mut file);
        serde_json::to_writer(&mut out, self)?;
        out.flush()?;
        drop(out);
        file.rewind()?;
        // exec preserves the PID and closes the old bridge pipes. If it fails,
        // the current window and all its subscriptions are still usable.
        let err = Command::new(executable).arg(HANDOFF).stdin(file).exec();
        rustix::stdio::dup2_stdin(File::open("/dev/null")?)?;
        Err(err)
    }

    // Windows has no exec, and a running executable can be renamed but not
    // replaced. The release sync renamed the old files aside, so the same path
    // now starts the new build. Hand it the state in a private temporary file
    // and exit; the old bridge sees its stdin close and detaches from the daemon.
    #[cfg(windows)]
    fn exec(&self, executable: &Path) -> io::Result<()> {
        let mut file = tempfile::Builder::new()
            .prefix("paseo-update-")
            .suffix(".json")
            .tempfile()?;
        let mut out = BufWriter::new(file.as_file_mut());
        serde_json::to_writer(&mut out, self)?;
        out.flush()?;
        drop(out);
        let path = file.into_temp_path();
        Command::new(executable)
            .arg(HANDOFF)
            .arg(path.as_os_str())
            .spawn()?;
        // The new process owns and deletes the file.
        let _ = path.keep();
        std::process::exit(0)
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn take() -> Option<Handoff> {
    if env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new(HANDOFF)) {
        return None;
    }
    let result = serde_json::from_reader::<_, Handoff>(io::stdin().lock());
    rustix::stdio::dup2_stdin(File::open("/dev/null").unwrap()).expect("close Paseo handoff");
    let state = result
        .inspect_err(|err| eprintln!("Could not restore Paseo update: {err}"))
        .ok()?;
    // The old reader thread disappeared during exec. Reap its Node child after
    // the SDK has detached from the daemon and released the old subscriptions.
    if let Some(pid) = Pid::from_raw(state.bridge_pid as i32) {
        std::thread::spawn(move || {
            let _ = waitpid(Some(pid), WaitOptions::empty());
        });
    }
    Some(state)
}

#[cfg(windows)]
pub(crate) fn take() -> Option<Handoff> {
    let mut args = env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new(HANDOFF)) {
        return None;
    }
    let path = PathBuf::from(args.next()?);
    let result = fs::read(&path)
        .map_err(|err| err.to_string())
        .and_then(|data| serde_json::from_slice::<Handoff>(&data).map_err(|err| err.to_string()));
    let _ = fs::remove_file(&path);
    let state = result
        .inspect_err(|err| eprintln!("Could not restore Paseo update: {err}"))
        .ok()?;
    if let Some(owner) = state.paste_owner {
        crate::composer::adopt_pastes(owner);
    }
    Some(state)
}

impl Workspace {
    pub(crate) fn watch_release(
        &mut self,
        state: Option<Handoff>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = state {
            // GPUI draws once before registering the window. Mount terminals
            // after that draw so their canvas opens on a live window.
            let view = cx.entity();
            window.defer(cx, move |window, cx| {
                view.update(cx, |workspace, cx| {
                    workspace.restore_update(state, window, cx);
                    cx.notify();
                });
            });
        }
        let Ok(executable) = env::current_exe() else {
            return;
        };
        let marker = executable.with_file_name("runtime.sha256");
        let Ok(mut modified) = fs::metadata(&marker).and_then(|meta| meta.modified()) else {
            return;
        };
        let Ok(running) = fs::read_to_string(&marker) else {
            return;
        };
        let last_input = self.reload.last_input.clone();
        cx.intercept_keystrokes(move |_, _, _| last_input.set(Some(Instant::now())))
            .detach();
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let Ok(stamp) = fs::metadata(&marker).and_then(|meta| meta.modified()) else {
                    continue;
                };
                if stamp == modified {
                    continue;
                }
                let Ok(next) = fs::read_to_string(&marker) else {
                    continue;
                };
                if next == running
                    || next.trim().len() != 64
                    || !next.trim().bytes().all(|b| b.is_ascii_hexdigit())
                {
                    modified = stamp;
                    continue;
                }
                let Ok(state) = this.update_in(cx, |view, window, cx| view.handoff(window, cx))
                else {
                    break;
                };
                if let Some(state) = state {
                    if let Err(err) = state.exec(&executable) {
                        eprintln!("Could not relaunch Paseo: {err}");
                        modified = stamp;
                    }
                }
            }
        })
        .detach();
    }

    fn handoff(&self, window: &Window, cx: &App) -> Option<Handoff> {
        if !self.connected
            || !self.reload.directory_ready
            || cx.has_active_drag()
            || self
                .reload
                .last_input
                .get()
                .is_some_and(|t| t.elapsed() < Duration::from_secs(3))
            || self.viewer.is_some()
            || self.path_for_terminal.is_some()
            || self.sidebar_panel.is_some()
            || self.confirm_archive.is_some()
            || self.schedules.read(cx).has_dialog()
        {
            return None;
        }
        let plugins = self.plugins.read(cx).reload_state()?;
        let mut nav = self.nav.clone();
        let mut tabs = HashMap::with_capacity(self.tabs.len());
        let mut focused_input = None;
        for (id, tab) in &self.tabs {
            let mut key = id.clone();
            let saved = match &tab.page {
                Page::Projects => SavedTab::Projects,
                Page::Terminal(term) => {
                    // A new local terminal must finish binding before we can
                    // reattach it without starting a second shell.
                    if id.starts_with("local:") {
                        let (pty, _) = self.pty_tabs.iter().find(|(_, tab)| *tab == id)?;
                        key = format!("pty:{pty}");
                        for name in nav.tabs.iter_mut().chain(&mut nav.visible) {
                            if name == id {
                                name.clone_from(&key);
                            }
                        }
                    }
                    SavedTab::Terminal {
                        cwd: tab.cwd.clone(),
                        offset: term.read(cx).reload_scroll()?,
                    }
                }
                Page::Conversation(view) => {
                    let composer = view.composer.read(cx);
                    if composer.input_focused(window, cx) {
                        focused_input = Some(key.clone());
                    }
                    SavedTab::Conversation {
                        cwd: tab.cwd.clone(),
                        composer: composer.reload_state(cx)?,
                        scroll: view
                            .chat
                            .as_ref()
                            .map(|chat| chat.read(cx).reload_scroll())
                            .unwrap_or_default(),
                        resume: view.resume.clone(),
                    }
                }
            };
            tabs.insert(key, saved);
        }
        let bounds = window.window_bounds();
        let top = self.list_scroll.logical_scroll_top();
        Some(Handoff {
            #[cfg(target_os = "linux")]
            bridge_pid: bridge::CHILD_PID.load(Ordering::Relaxed),
            paste_owner: Some(crate::composer::paste_owner()),
            bounds: bounds.get_bounds(),
            maximized: matches!(bounds, WindowBounds::Maximized(_)),
            fullscreen: matches!(bounds, WindowBounds::Fullscreen(_)),
            nav,
            tabs,
            serial: self.serial,
            focused_input,
            board_chat: self.board_chat.clone(),
            new_workspace: self.new_workspace.clone(),
            cwd: self.cwd.clone(),
            display: self.display_settings(),
            plugins,
            explorer: self.explorer.read(cx).snapshot(),
            collapsed: self.collapsed.clone(),
            list: (top.item_ix, top.offset_in_item),
            projects: self.project_scroll.offset(),
            adhoc: self.adhoc_scroll.0.borrow().base_handle.offset(),
        })
    }

    fn restore_update(&mut self, state: Handoff, window: &mut Window, cx: &mut Context<Self>) {
        self.reload.reconnecting = true;
        self.reload.explorer = state.explorer;
        self.reload.list = Some(ListOffset {
            item_ix: state.list.0,
            offset_in_item: state.list.1,
        });
        self.reload.projects = Some(state.projects);
        self.reload.adhoc = Some(state.adhoc);
        self.restore_display(&state.display, cx);
        self.serial = state.serial;
        self.cwd = state.cwd;
        self.collapsed = state.collapsed;
        self.nav = state.nav;
        self.board_chat = state.board_chat;
        self.new_workspace = state.new_workspace;
        for (id, saved) in state.tabs {
            let tab = match saved {
                SavedTab::Projects => Tab {
                    cwd: String::new(),
                    page: Page::Projects,
                },
                SavedTab::Terminal { cwd, offset } => {
                    self.pty_tabs
                        .insert(id.strip_prefix("pty:").unwrap().to_owned(), id.clone());
                    let tab = self.terminal_tab(&id, cwd, window, cx);
                    if let Page::Terminal(term) = &tab.page {
                        term.update(cx, |term, _| term.restore_scroll(offset));
                    }
                    tab
                }
                SavedTab::Conversation {
                    cwd,
                    composer,
                    scroll,
                    resume,
                } => {
                    let mut tab =
                        self.conversation(&id, &cwd, id.starts_with("local:"), window, cx);
                    if let Page::Conversation(view) = &mut tab.page {
                        view.composer
                            .update(cx, |v, cx| v.restore_reload(&composer, window, cx));
                        if let Some(chat) = &view.chat {
                            chat.update(cx, |chat, _| chat.restore_scroll(&scroll));
                        }
                        view.resume = resume;
                    }
                    tab
                }
            };
            self.tabs.insert(id, tab);
        }
        self.plugins
            .update(cx, |v, cx| v.restore_reload(state.plugins, cx));
        self.focus.focus(window);
        if let Some(tab) = state
            .focused_input
            .as_ref()
            .and_then(|id| self.tabs.get(id))
            && let Page::Conversation(view) = &tab.page
        {
            view.composer.update(cx, |v, cx| v.focus(window, cx));
        } else if let Some(id) = self.nav.active()
            && let Page::Terminal(term) = &self.tabs[id].page
        {
            term.update(cx, |v, cx| v.focus(window, cx));
        }
        self.record_visit(cx);
    }
}
