//! Application state, the event dispatcher, startup, the engine environment,
//! session saving, tab sleeping and shutdown.
//!
//! Threading model: everything runs on the UI thread. All state lives in one
//! `App` value behind a thread-local `RefCell`. Engine callbacks and window
//! messages reach it through `dispatch`, which runs the closure immediately if
//! the state is free, or queues it (and posts a message) if we are already
//! inside an `App` method. Code that pumps messages (menus) runs via `after`,
//! once the state is released.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    path::PathBuf,
    time::Instant,
};

use webview2_com::{CoreWebView2EnvironmentOptions, CreateCoreWebView2EnvironmentCompletedHandler, Microsoft::Web::WebView2::Win32::*};
use windows::{
    Win32::{
        Foundation::*,
        System::{
            Com::{COINIT_APARTMENTTHREADED, CoInitializeEx},
            DataExchange::COPYDATASTRUCT,
            LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW},
        },
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
    core::{HSTRING, PCSTR, PCWSTR, w},
};

use crate::{
    blocker::Blocker,
    bookmarks::Bookmarks,
    favicons::Favicons,
    history::History,
    import::Outcome,
    settings::Settings,
    log,
    render::Gfx,
    session::{self, SessionFile, SessionTab, SessionWindow},
    single_instance,
    tab::Tab,
    theme::Theme,
    util::Cli,
    window::{self, BrowserWindow},
};

pub const WM_APP_DEFERRED: u32 = WM_APP + 1;
/// A worker thread finished importing; lparam is a `Box<(isize, import::Outcome)>`.
pub const WM_APP_IMPORT_DONE: u32 = WM_APP + 2;
pub const WM_APP_HELLO_DONE: u32 = WM_APP + 3;
pub const WM_APP_EXT_DONE: u32 = WM_APP + 4;
const TIMER_SLEEP: usize = 1;
const TIMER_SESSION: usize = 2;
const TIMER_EXIT: usize = 3;
pub const TIMER_SPINNER: usize = 4;
pub const TIMER_BRIDGE: usize = 5;
/// Extension update check: a while after launch, then every few hours.
const TIMER_EXT_UPDATES: usize = 6;
/// Start the engine again a moment after it stopped by itself.
const TIMER_ENGINE_RESTART: usize = 7;
const EXT_UPDATE_DELAY_MS: u32 = 60_000;
const EXT_UPDATE_AGAIN_MS: u32 = 6 * 3600 * 1000;

/// After the last window closes, keep the engine warm this long so reopening is instant.
const EXIT_GRACE_MS: u32 = 8_000;

pub struct ClosedTab {
    pub url: String,
    pub title: String,
    pub window: HWND,
    pub index: usize,
    /// When it was closed, in the order of closed tabs and windows (higher: later).
    pub seq: u64,
}

/// A window closed while others stayed open, for "Reopen closed window".
pub struct ClosedWindow {
    pub window: SessionWindow,
    pub seq: u64,
}

pub struct App {
    pub env: Option<ICoreWebView2Environment>,
    pub windows: Vec<BrowserWindow>,
    pub gfx: Gfx,
    pub theme: Theme,
    pub data_dir: PathBuf,
    history: Option<History>,
    history_failed: bool,
    pub closed_tabs: Vec<ClosedTab>,
    pub closed_windows: Vec<ClosedWindow>,
    next_id: u64,
    pub blocker: Blocker,
    pub msg_hwnd: HWND,
    pub bench: bool,
    pub marks: Vec<(&'static str, f64)>,
    pub spinner_angle: f32,
    spinner_running: bool,
    session_timer: bool,
    exiting: bool,
    /// Times the engine was started again after stopping by itself (to stop a loop).
    engine_restarts: u32,
    last_engine_restart: Option<std::time::Instant>,
    /// An engine restart is waiting or under way.
    engine_recovering: bool,
    pub last_active_window: HWND,
    pub bookmarks: Bookmarks,
    pub settings: Settings,
    pub favicons: Favicons,
    pub importing: bool,
    /// Saved passwords (decrypted on first use).
    pub vault: Option<crate::passwords::Vault>,
    /// Windows Hello was passed recently: saved passwords can be shown until then.
    pub vault_unlocked_until: Option<Instant>,
    pub hello_next: u64,
    pub hello_pending: Vec<(u64, crate::hello::HelloCallback)>,
    pub private_blocker: crate::blocker::PrivateBlocker,
    pub extensions: crate::extensions::Extensions,
    /// The open extension popup, and which one closed last (and when).
    pub ext_popup: Option<crate::ext_popup::ExtPopup>,
    /// The docked extension side panel.
    pub ext_panel: Option<crate::ext_popup::ExtPopup>,
    pub ext_popup_closed: Option<(String, Instant)>,
}

type Deferred = Box<dyn FnOnce(&mut App)>;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static DEFERRED: RefCell<VecDeque<Deferred>> = const { RefCell::new(VecDeque::new()) };
    static AFTER: RefCell<Vec<Box<dyn FnOnce()>>> = const { RefCell::new(Vec::new()) };
    static MSG_HWND: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    static START: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Runs `f` with the app state now if possible, otherwise as soon as it's free.
pub fn dispatch(f: impl FnOnce(&mut App) + 'static) {
    let mut f: Option<Deferred> = Some(Box::new(f));
    APP.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(app) = guard.as_mut() {
                (f.take().unwrap())(app);
            } else {
                f = None; // app gone (shutting down)
            }
        }
    });
    if let Some(f) = f {
        DEFERRED.with(|q| q.borrow_mut().push_back(f));
        unsafe {
            let _ = PostMessageW(Some(MSG_HWND.get()), WM_APP_DEFERRED, WPARAM(0), LPARAM(0));
        }
    } else {
        run_after();
    }
}

/// Synchronous read/write access for messages that need an immediate answer.
/// Returns `None` if the state is busy.
pub fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    let r = APP.with(|cell| cell.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)));
    if r.is_some() {
        run_after();
    }
    r
}

/// Queues UI work (e.g. a popup menu) to run once the app state is released.
pub fn after(f: impl FnOnce() + 'static) {
    AFTER.with(|q| q.borrow_mut().push(Box::new(f)));
}

fn run_after() {
    loop {
        let next = AFTER.with(|q| {
            let mut q = q.borrow_mut();
            if q.is_empty() { None } else { Some(q.remove(0)) }
        });
        match next {
            Some(f) => f(),
            None => break,
        }
    }
}

fn run_deferred() {
    for _ in 0..1000 {
        let Some(f) = DEFERRED.with(|q| q.borrow_mut().pop_front()) else { break };
        dispatch(f);
    }
}

pub fn ms_since_start() -> f64 {
    START.with(|s| s.get()).map(|t| t.elapsed().as_secs_f64() * 1000.0).unwrap_or(0.0)
}

pub fn run(cli: Cli) -> windows::core::Result<()> {
    START.with(|s| s.set(Some(Instant::now())));
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        allow_dark_menus();
    }
    let instance: HINSTANCE = unsafe { GetModuleHandleW(None)?.into() };
    window::register_classes(instance)?;
    let key = single_instance::instance_key(&cli.data_dir);
    let msg_hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            &HSTRING::from(single_instance::MESSAGE_CLASS),
            &HSTRING::from(key.as_str()),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(instance),
            None,
        )?
    };
    MSG_HWND.with(|h| h.set(msg_hwnd));

    // A backup picked in Settings > Restore goes into place before anything is read.
    crate::backup::apply_pending(&cli.data_dir);
    let settings = Settings::load(&cli.data_dir);
    let theme = settings.theme();
    crate::internal::set_page_accent(&theme);
    set_menu_mode(theme.scheme);
    let gfx = Gfx::new()?;
    let blocker = Blocker::new(&cli.data_dir);
    log!("startup: data={} blocker={:?}", cli.data_dir.display(), blocker.state);

    let app = App {
        env: None,
        windows: Vec::new(),
        gfx,
        theme,
        data_dir: cli.data_dir.clone(),
        history: None,
        history_failed: false,
        closed_tabs: Vec::new(),
        closed_windows: Vec::new(),
        next_id: 1,
        blocker,
        msg_hwnd,
        bench: cli.bench,
        marks: Vec::new(),
        spinner_angle: 0.0,
        spinner_running: false,
        session_timer: false,
        exiting: false,
        engine_restarts: 0,
        last_engine_restart: None,
        engine_recovering: false,
        last_active_window: HWND::default(),
        bookmarks: Bookmarks::load(&cli.data_dir),
        settings,
        favicons: Favicons::new(&cli.data_dir),
        importing: false,
        vault: None,
        vault_unlocked_until: None,
        hello_next: 0,
        hello_pending: Vec::new(),
        private_blocker: Default::default(),
        extensions: crate::extensions::Extensions::load(&cli.data_dir),
        ext_popup: None,
        ext_panel: None,
        ext_popup_closed: None,
    };
    APP.with(|cell| *cell.borrow_mut() = Some(app));

    // Windows appear immediately (restored tabs drawn from the session file);
    // the engine starts in parallel and fills them in.
    dispatch(move |app| {
        // The engine starts in other processes, so kick it off first; the window is
        // created while it boots.
        app.start_engine();
        let restore = app.settings.restore_session;
        app.restore_or_open(cli.urls, restore);
        app.marks.push(("window_shown", ms_since_start()));
        app.show_crash_notice();
        crate::winshell::refresh_registration();
        // One profile looks for updates: they're for the program, not the profile.
        if crate::profiles::is_default() {
            crate::updater::start(&app.data_dir);
        }
        // For testing crash reports: FLINT_TEST_CRASH=1 makes Flint crash on purpose.
        if std::env::var_os("FLINT_TEST_CRASH").is_some() {
            panic!("crash requested for testing (FLINT_TEST_CRASH)");
        }
        unsafe { SetTimer(Some(app.msg_hwnd), TIMER_SLEEP, 15_000, None) };
        if !app.bench {
            let delay = std::env::var("FLINT_EXT_UPDATE_DELAY_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(EXT_UPDATE_DELAY_MS);
            unsafe { SetTimer(Some(app.msg_hwnd), TIMER_EXT_UPDATES, delay, None) };
        }
    });

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    APP.with(|cell| {
        if let Some(app) = cell.borrow_mut().take() {
            // A normal exit installs a waiting update (once Flint has fully closed).
            let update = (msg.wParam.0 == 0 && !app.bench).then(|| app.data_dir.clone());
            drop(app);
            if let Some(dir) = update {
                crate::updater::install_on_exit(&dir);
            }
        }
    });
    Ok(())
}

/// Lets Win32 popup menus follow dark mode (undocumented uxtheme ordinals, used by
/// Explorer, Notepad, Terminal and others; harmless if missing).
unsafe fn allow_dark_menus() {
    set_menu_mode(0);
}

/// Menus follow Windows (scheme 0), or are forced light (1) or dark (2).
fn set_menu_mode(scheme: i32) {
    unsafe {
        if let Ok(uxtheme) = LoadLibraryW(w!("uxtheme.dll")) {
            // 135: SetPreferredAppMode(AllowDark = 1, ForceDark = 2, ForceLight = 3)
            if let Some(f) = GetProcAddress(uxtheme, PCSTR(135usize as *const u8)) {
                let set_mode: extern "system" fn(i32) -> i32 = std::mem::transmute(f);
                set_mode(match scheme {
                    1 => 3,
                    2 => 2,
                    _ => 1,
                });
            }
            // 136: FlushMenuThemes
            if let Some(f) = GetProcAddress(uxtheme, PCSTR(136usize as *const u8)) {
                let flush: extern "system" fn() = std::mem::transmute(f);
                flush();
            }
        }
    }
}

pub extern "system" fn msg_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_APP_DEFERRED => {
            run_deferred();
            LRESULT(0)
        }
        WM_APP_HELLO_DONE => {
            let (req, code) = (wp.0 as u64, lp.0 as i32);
            dispatch(move |app| app.on_hello_done(req, code));
            LRESULT(0)
        }
        WM_APP_EXT_DONE => {
            dispatch(|app| app.on_extensions_unpacked());
            LRESULT(0)
        }
        WM_APP_IMPORT_DONE => {
            let boxed = unsafe { Box::from_raw(lp.0 as *mut (isize, Outcome)) };
            let (reply_to, outcome) = *boxed;
            dispatch(move |app| app.on_import_done(reply_to, outcome));
            LRESULT(0)
        }
        WM_TIMER => {
            let id = wp.0;
            dispatch(move |app| app.on_timer(id));
            LRESULT(0)
        }
        WM_COPYDATA => {
            let data = unsafe { &*(lp.0 as *const COPYDATASTRUCT) };
            match single_instance::parse_payload(data) {
                Some(urls) => {
                    dispatch(move |app| app.on_forwarded_launch(urls));
                    LRESULT(1)
                }
                None => LRESULT(0),
            }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

impl App {
    pub fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    pub fn history(&mut self) -> Option<&History> {
        if self.history.is_none() && !self.history_failed {
            match History::open(&self.data_dir.join("history.db")) {
                Ok(h) => self.history = Some(h),
                Err(e) => {
                    log!("history: open failed: {e}");
                    self.history_failed = true;
                }
            }
        }
        self.history.as_ref()
    }

    pub fn window_index(&self, hwnd: HWND) -> Option<usize> {
        self.windows.iter().position(|w| w.hwnd == hwnd)
    }

    pub fn find_tab(&self, id: u64) -> Option<(usize, usize)> {
        for (wi, w) in self.windows.iter().enumerate() {
            if let Some(ti) = w.tabs.iter().position(|t| t.id == id) {
                return Some((wi, ti));
            }
        }
        None
    }

    pub fn tab_mut(&mut self, id: u64) -> Option<&mut Tab> {
        let (wi, ti) = self.find_tab(id)?;
        Some(&mut self.windows[wi].tabs[ti])
    }

    /// Opens windows from the saved session (if `restore`), then adds `urls` as tabs.
    fn restore_or_open(&mut self, urls: Vec<String>, restore: bool) {
        let saved = if restore { session::load(&self.data_dir) } else { None };
        let urls: Vec<String> = urls.iter().map(|u| crate::util::input_to_url(u)).collect();
        match saved {
            Some(s) => {
                for w in s.windows {
                    self.open_saved_window(w);
                }
                if self.windows.is_empty() {
                    self.open_new_window(urls);
                } else if !urls.is_empty() {
                    let wi = self.windows.len() - 1;
                    for (i, u) in urls.iter().enumerate() {
                        self.add_tab(wi, u, None, i == 0);
                    }
                }
            }
            // The very first start (no settings, no session): the welcome page.
            None if urls.is_empty() && self.settings.first_run => {
                self.open_new_window(vec!["flint://welcome".into()]);
            }
            None => self.open_new_window(urls),
        }
    }

    pub fn open_new_window(&mut self, urls: Vec<String>) {
        let tabs: Vec<Tab> = if urls.is_empty() {
            vec![Tab::new(self.new_id(), "about:blank")]
        } else {
            urls.iter().map(|u| Tab::new(self.new_id(), u)).collect()
        };
        self.open_window(tabs, 0, None);
    }

    /// Opens a private window: nothing it does is saved (history, session, cookies,
    /// site icons, passwords).
    pub fn open_private_window(&mut self) {
        let tabs = vec![Tab::new(self.new_id(), "about:blank")];
        self.open_window_ex(tabs, 0, None, true);
    }

    fn open_window(&mut self, tabs: Vec<Tab>, active: usize, placement: Option<([i32; 4], bool)>) {
        self.open_window_ex(tabs, active, placement, false);
    }

    pub(crate) fn open_window_ex(&mut self, tabs: Vec<Tab>, active: usize, placement: Option<([i32; 4], bool)>, private: bool) {
        match BrowserWindow::create(self, tabs, active, placement) {
            Ok(mut w) => {
                w.private = private;
                if private {
                    w.update_title();
                }
                let hwnd = w.hwnd;
                self.windows.push(w);
                let wi = self.windows.len() - 1;
                self.layout(wi);
                crate::winshell::set_window_identity(hwnd);
                window::show(hwnd, placement);
                self.reveal_active_tab(wi);
                self.last_active_window = hwnd;
                if self.env.is_some() {
                    let ti = self.windows[wi].active;
                    self.ensure_view(wi, ti);
                }
                if crate::util::is_blank(&self.windows[wi].tabs[active].url) {
                    self.focus_omnibox(wi, true);
                }
            }
            Err(e) => log!("open window failed: {e}"),
        }
    }

    fn start_engine(&mut self) {
        let options = CoreWebView2EnvironmentOptions::default();
        unsafe {
            options.set_are_browser_extensions_enabled(true);
            options.set_enable_tracking_prevention(true);
            options.set_scheme_registrations(vec![Some(crate::internal::scheme_registration())]);
        }
        let options: ICoreWebView2EnvironmentOptions = options.into();
        let engine_dir = HSTRING::from(self.data_dir.join("Engine").as_os_str());
        let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(|result, env| {
            dispatch(move |app| app.on_env_created(result, env));
            Ok(())
        }));
        let r = unsafe { CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &engine_dir, &options, &handler) };
        if let Err(e) = r {
            self.engine_failed(&format!("{e}"));
        }
    }

    fn on_env_created(&mut self, result: windows::core::Result<()>, env: Option<ICoreWebView2Environment>) {
        match (result, env) {
            (Ok(()), Some(env)) => {
                self.marks.push(("engine_ready", ms_since_start()));
                self.env = Some(env);
                for wi in 0..self.windows.len() {
                    let ti = self.windows[wi].active;
                    self.ensure_view(wi, ti);
                }
                if std::mem::take(&mut self.engine_recovering) {
                    log!("engine restarted");
                    self.show_bar_everywhere(|| {
                        crate::bar::Bar::message(
                            crate::render::glyph::INFO,
                            "The page engine stopped, so Flint restarted it and reloaded your tabs.",
                        )
                    });
                }
            }
            (Err(e), _) => self.engine_failed(&format!("{e}")),
            (Ok(()), None) => self.engine_failed("no environment returned"),
        }
    }

    /// The engine stopped by itself: start it again in a moment (at most 3 times).
    pub fn restart_engine_soon(&mut self) {
        if self.engine_recovering || self.exiting {
            return;
        }
        // Its views are gone, and so is the private profile with them.
        self.blocker.close_bridge();
        self.private_blocker = crate::blocker::PrivateBlocker::NotStarted;
        self.extensions.private_added.clear();
        // Extension pop-ups and the side panel were views on the dead engine.
        self.close_ext_popup();
        self.close_ext_panel();
        // Count only crashes close together: one a day shouldn't use up the restarts.
        let now = std::time::Instant::now();
        if self.last_engine_restart.is_some_and(|t| now.duration_since(t).as_secs() > 600) {
            self.engine_restarts = 0;
        }
        self.last_engine_restart = Some(now);
        if self.engine_restarts >= 3 {
            log!("engine keeps stopping; not restarting it again");
            self.show_bar_everywhere(|| {
                crate::bar::Bar::message(crate::render::glyph::INFO, "The page engine keeps stopping. Close and reopen Flint to recover.")
            });
            return;
        }
        self.engine_restarts += 1;
        self.engine_recovering = true;
        unsafe { SetTimer(Some(self.msg_hwnd), TIMER_ENGINE_RESTART, 1_500, None) };
    }

    fn engine_failed(&mut self, why: &str) {
        if self.engine_recovering {
            // Flint is already open: say so in the window rather than quitting.
            self.engine_recovering = false;
            log!("engine failed to restart: {why}");
            self.show_bar_everywhere(|| {
                crate::bar::Bar::message(crate::render::glyph::INFO, "The page engine stopped and couldn't restart. Close and reopen Flint.")
            });
            return;
        }
        log!("engine failed to start: {why}");
        let text = HSTRING::from(format!(
            "Flint couldn't start the Microsoft Edge WebView2 engine.\n\n{why}\n\nMake sure the WebView2 Runtime is installed."
        ));
        after(move || unsafe {
            MessageBoxW(None, &text, w!("Flint"), MB_ICONERROR | MB_OK);
            PostQuitMessage(1);
        });
    }

    fn on_forwarded_launch(&mut self, urls: Vec<String>) {
        if self.exiting || self.windows.is_empty() {
            self.exiting = false;
            unsafe {
                let _ = KillTimer(Some(self.msg_hwnd), TIMER_EXIT);
            }
            self.restore_or_open(urls, self.settings.restore_session);
            return;
        }
        if urls.is_empty() {
            self.open_new_window(Vec::new());
            return;
        }
        // Links from other apps open in a normal window, never a private one
        // (they'd leave no history, which would be surprising).
        let wi = self
            .window_index(self.last_active_window)
            .filter(|&i| !self.windows[i].private)
            .or_else(|| self.windows.iter().rposition(|w| !w.private));
        let Some(wi) = wi else {
            self.open_new_window(urls.iter().map(|u| crate::util::input_to_url(u)).collect());
            return;
        };
        for (i, u) in urls.iter().enumerate() {
            let url = crate::util::input_to_url(u);
            self.add_tab(wi, &url, None, i == 0);
        }
        window::bring_to_front(self.windows[wi].hwnd);
    }

    pub fn on_window_closed(&mut self, wi: usize) {
        if self.windows.len() == 1 {
            // Last window: remember it for next launch.
            self.save_session_now();
        }
        self.close_ext_popup_of(self.windows[wi].hwnd);
        // Closing one window of several: keep it for Ctrl+Shift+T. (The last window is
        // kept by the session instead; private windows are never kept.)
        let worth_keeping = self.windows[wi].tabs.iter().any(|t| !crate::util::is_blank(&t.url));
        if self.windows.len() > 1 && !self.windows[wi].private && worth_keeping {
            let window = self.session_window(wi);
            let seq = self.new_id();
            self.closed_windows.push(ClosedWindow { window, seq });
            if self.closed_windows.len() > 10 {
                self.closed_windows.remove(0);
            }
        }
        let mut w = self.windows.remove(wi);
        // It may have been a dragged-out tab showing where it would land.
        for o in self.windows.iter_mut() {
            if o.drop_mark.take().is_some() {
                o.invalidate();
            }
        }
        self.blocker.release_bridge_for(w.hwnd);
        for tab in &mut w.tabs {
            tab.close_view();
        }
        w.destroy();
        if w.private && !self.windows.iter().any(|w| w.private) {
            // The engine throws the private profile away once its last view closes.
            self.private_blocker = crate::blocker::PrivateBlocker::NotStarted;
            self.extensions.private_added.clear();
        }
        if self.windows.is_empty() {
            if self.bench {
                unsafe { PostQuitMessage(0) };
            } else {
                self.exiting = true;
                // A restore waiting for the next start: exit fully, so the next launch
                // is a real start that applies it (not a reopen of this warm copy).
                let grace = if crate::backup::pending(&self.data_dir) { 0 } else { EXIT_GRACE_MS };
                unsafe { SetTimer(Some(self.msg_hwnd), TIMER_EXIT, grace.max(1), None) };
            }
        } else {
            self.mark_session_dirty();
        }
    }

    pub fn quit(&mut self) {
        crate::passwords_ui::clear_copied_password();
        self.save_session_now();
        while !self.windows.is_empty() {
            let wi = self.windows.len() - 1;
            let mut w = self.windows.remove(wi);
            self.blocker.release_bridge_for(w.hwnd);
            for tab in &mut w.tabs {
                tab.close_view();
            }
            w.destroy();
        }
        unsafe { PostQuitMessage(0) };
    }

    fn on_timer(&mut self, id: usize) {
        match id {
            TIMER_SLEEP => self.sleep_background_tabs(),
            TIMER_SESSION => {
                unsafe {
                    let _ = KillTimer(Some(self.msg_hwnd), TIMER_SESSION);
                }
                self.session_timer = false;
                self.save_session_now();
            }
            TIMER_EXIT => {
                unsafe {
                    let _ = KillTimer(Some(self.msg_hwnd), TIMER_EXIT);
                }
                if self.windows.is_empty() {
                    crate::passwords_ui::clear_copied_password();
                    self.blocker.close_bridge();
                    self.env = None;
                    unsafe { PostQuitMessage(0) };
                }
            }
            TIMER_ENGINE_RESTART => {
                unsafe {
                    let _ = KillTimer(Some(self.msg_hwnd), TIMER_ENGINE_RESTART);
                }
                log!("engine: starting again");
                self.start_engine();
            }
            TIMER_SPINNER => self.tick_spinner(),
            TIMER_BRIDGE => self.poll_bridge(),
            TIMER_EXT_UPDATES => {
                // Look again every few hours, so a Flint left open for days still
                // updates its extensions (the check itself runs at most once a day).
                unsafe { SetTimer(Some(self.msg_hwnd), TIMER_EXT_UPDATES, EXT_UPDATE_AGAIN_MS, None) };
                self.check_extension_updates();
            }
            _ => {}
        }
    }

    pub fn mark_session_dirty(&mut self) {
        if !self.session_timer && !self.bench {
            self.session_timer = true;
            unsafe { SetTimer(Some(self.msg_hwnd), TIMER_SESSION, 1_500, None) };
        }
    }

    pub fn save_session_now(&mut self) {
        if self.bench || self.windows.is_empty() {
            return;
        }
        let windows = self
            .windows
            .iter()
            .enumerate()
            .filter(|(_, w)| !w.private)
            .map(|(wi, _)| self.session_window(wi))
            .collect::<Vec<_>>();
        if windows.is_empty() {
            // Only private windows are open: keep the last normal session for next time.
            return;
        }
        session::save(&self.data_dir, &SessionFile { version: 1, windows });
    }

    /// Window `wi` as saved in the session: position, tabs and the active one.
    fn session_window(&self, wi: usize) -> SessionWindow {
        let w = &self.windows[wi];
        let (rect, maximized) = window::placement(w.hwnd, w.fullscreen.as_ref().map(|f| f.placement));
        SessionWindow {
            rect,
            maximized,
            active: w.active,
            tabs: w.tabs.iter().map(|t| SessionTab { url: t.url.clone(), title: t.title.clone(), pinned: t.pinned }).collect(),
        }
    }

    /// Opens a saved window again (a closed one, or one from the session).
    pub fn open_saved_window(&mut self, w: SessionWindow) {
        let tabs: Vec<Tab> = w
            .tabs
            .iter()
            .map(|t| {
                let id = self.new_id();
                let mut tab = Tab::new(id, &t.url);
                tab.title = t.title.clone();
                tab.pinned = t.pinned;
                tab
            })
            .collect();
        if tabs.is_empty() {
            return;
        }
        let active = w.active.min(tabs.len() - 1);
        self.open_window(tabs, active, Some((w.rect, w.maximized)));
    }

    /// Whether Ctrl+Shift+T has anything to bring back.
    pub fn can_reopen(&self) -> bool {
        !self.closed_tabs.is_empty() || !self.closed_windows.is_empty()
    }

    /// Lowers memory for hidden tabs, freezes them after a while, unloads them after longer.
    fn sleep_background_tabs(&mut self) {
        let now = Instant::now();
        let mut changed = false;
        // FLINT_TEST_SLEEP_SECS shortens the timers for testing (freeze after N s, unload after 6N s).
        let test = std::env::var("FLINT_TEST_SLEEP_SECS").ok().and_then(|v| v.parse::<u64>().ok());
        let minutes = |m: u32| if m == 0 { u64::MAX } else { m as u64 * 60 };
        let (suspend_after, discard_after) = test.map_or(
            (minutes(self.settings.suspend_minutes), minutes(self.settings.discard_minutes)),
            |n| (n, n * 6),
        );
        for w in &mut self.windows {
            let active = w.active;
            for (i, tab) in w.tabs.iter_mut().enumerate() {
                if i == active || tab.view.is_none() || tab.audible {
                    continue;
                }
                let Some(since) = tab.hidden_since else { continue };
                let idle = now.duration_since(since).as_secs();
                if idle >= discard_after && !tab.pinned {
                    log!("sleep: unloading tab {}", tab.id);
                    tab.close_view();
                    changed = true;
                } else if idle >= suspend_after && !tab.suspended && !tab.pinned {
                    // Pinned tabs never sleep (mail and chat keep updating).
                    tab.try_suspend();
                }
            }
        }
        if changed {
            self.invalidate_all();
        }
    }

    pub fn set_loading_spinner(&mut self) {
        let any = self.windows.iter().any(|w| w.tabs.iter().any(|t| t.loading));
        if any && !self.spinner_running {
            self.spinner_running = true;
            unsafe { SetTimer(Some(self.msg_hwnd), TIMER_SPINNER, 33, None) };
        } else if !any && self.spinner_running {
            self.spinner_running = false;
            unsafe {
                let _ = KillTimer(Some(self.msg_hwnd), TIMER_SPINNER);
            }
        }
    }

    fn tick_spinner(&mut self) {
        self.spinner_angle = (self.spinner_angle + 12.0) % 360.0;
        for wi in 0..self.windows.len() {
            if self.windows[wi].tabs.iter().any(|t| t.loading) {
                self.windows[wi].invalidate_tab_row();
            }
        }
        // Stops the timer once nothing is loading (also after the loading tab's
        // window or the tab itself was closed).
        self.set_loading_spinner();
    }

    pub fn invalidate_all(&self) {
        for w in &self.windows {
            w.invalidate();
        }
    }

    /// Rebuilds the colors (Windows' light/dark or accent changed, or Settings did)
    /// and redraws every window.
    pub fn on_theme_changed(&mut self) {
        self.theme = self.settings.theme();
        crate::internal::set_page_accent(&self.theme);
        set_menu_mode(self.theme.scheme);
        for wi in 0..self.windows.len() {
            self.windows[wi].apply_theme(&self.theme);
            for tab in &self.windows[wi].tabs {
                tab.apply_theme(&self.theme);
            }
        }
        self.relayout_all();
        self.notify_pages("settings");
    }

    pub fn bench_mark_page_loaded(&mut self) {
        if !self.bench || self.marks.iter().any(|(k, _)| *k == "page_loaded") {
            return;
        }
        self.marks.push(("page_loaded", ms_since_start()));
        let fields: Vec<String> = self.marks.iter().map(|(k, v)| format!("\"{k}\":{v:.1}")).collect();
        log!("BENCH {{{}}}", fields.join(","));
        self.quit();
    }
}
