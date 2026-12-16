//! Phase 0 spike: a bare-bones WebView2 browser window.
//!
//! It is not the real browser. It exists to answer the feasibility questions in
//! PLAN.md (Google sign-in, DRM video, extensions, ad blocking) and to measure
//! startup time and memory before any real code is written.
//!
//! Usage:
//!   spike [--url URL]                       interactive window with an address bar
//!   spike --bench --url URL                 print startup milestones (ms) and exit
//!   spike --probe drm|pageload --url URL    run a test script in the page, print result, exit
//!   spike --tabs URL,URL,... [--sleep]      open tabs, print memory (optionally after sleeping
//!                                           background tabs), exit
//!   spike memtree PID                       print memory of a process and all its children
//! Common options: --ext DIR (load an unpacked extension), --profile DIR, --settle MS

use std::{cell::RefCell, collections::HashMap, mem::size_of, path::PathBuf, sync::mpsc};

use webview2_com::{
    CoreWebView2EnvironmentOptions, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, DocumentTitleChangedEventHandler,
    ExecuteScriptCompletedHandler, Microsoft::Web::WebView2::Win32::*,
    NavigationCompletedEventHandler, ProfileAddBrowserExtensionCompletedHandler,
    SourceChangedEventHandler, TrySuspendCompletedHandler, WebMessageReceivedEventHandler,
    take_pwstr,
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{
            Com::*, Diagnostics::ToolHelp::*, LibraryLoader::GetModuleHandleW, ProcessStatus::*,
            SystemInformation::GetSystemTimePreciseAsFileTime, Threading::*,
        },
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
    core::{HSTRING, Interface, PCWSTR, PWSTR, w},
};

type AnyResult<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const WM_APP_NAV: u32 = WM_APP + 1;
const WM_APP_MSG: u32 = WM_APP + 2;
const TIMER_SETTLED: usize = 1;
const TIMER_ASLEEP: usize = 2;
const TIMER_TIMEOUT: usize = 99;

#[derive(Clone, PartialEq)]
enum Mode {
    Interactive,
    Bench,
    Probe(String),
    Memory,
}

struct Args {
    urls: Vec<String>,
    exts: Vec<PathBuf>,
    profile: PathBuf,
    mode: Mode,
    sleep_background: bool,
    settle_ms: u32,
}

struct Tab {
    controller: ICoreWebView2Controller,
    webview: ICoreWebView2,
    loaded: bool,
}

struct App {
    hwnd: HWND,
    edit: HWND,
    env: ICoreWebView2Environment,
    tabs: Vec<Tab>,
    mode: Mode,
    sleep_background: bool,
    settle_ms: u32,
    marks: Vec<(&'static str, f64)>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static PENDING_MESSAGES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn main() {
    if let Err(e) = run() {
        eprintln!("ERROR: {e}");
        std::process::exit(1);
    }
}

fn run() -> AnyResult<()> {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    if raw.first().map(String::as_str) == Some("memtree") {
        let pid: u32 = raw.get(1).ok_or("memtree needs a PID")?.parse()?;
        print_memtree(pid)?;
        return Ok(());
    }
    let args = parse_args(&raw)?;
    let mut marks = Vec::new();

    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        // 1. Native window and address bar: shown before the engine starts.
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as isize as *mut _),
            lpszClassName: w!("BrowserSpike"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("BrowserSpike"),
            w!("Browser spike"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1280,
            860,
            None,
            None,
            Some(instance),
            None,
        )?;
        let edit = CreateWindowExW(
            WS_EX_CLIENTEDGE,
            w!("EDIT"),
            w!(""),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            0,
            0,
            100,
            28,
            Some(hwnd),
            None,
            Some(instance),
            None,
        )?;
        SendMessageW(
            edit,
            WM_SETFONT,
            Some(WPARAM(GetStockObject(DEFAULT_GUI_FONT).0 as usize)),
            Some(LPARAM(1)),
        );
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = UpdateWindow(hwnd);
        marks.push(("window_shown", ms_since_process_start()));

        // 2. Engine environment.
        let env = create_environment(&args)?;
        marks.push(("engine_ready", ms_since_process_start()));

        // 3. One controller (tab) per URL. Only the first is visible.
        let mut tabs = Vec::new();
        for i in 0..args.urls.len() {
            let controller = create_controller(&env, hwnd)?;
            if i == 0 {
                marks.push(("first_tab_ready", ms_since_process_start()));
            }
            let webview = controller.CoreWebView2()?;
            controller.SetIsVisible(i == 0)?;
            attach_events(i, &webview, hwnd, edit)?;
            tabs.push(Tab { controller, webview, loaded: false });
        }

        // 4. Extensions go into the shared profile before anything navigates.
        if !args.exts.is_empty() {
            let profile = tabs[0].webview.cast::<ICoreWebView2_13>()?.Profile()?;
            let profile7 = profile.cast::<ICoreWebView2Profile7>()?;
            for dir in &args.exts {
                add_extension(&profile7, dir);
            }
        }

        for (tab, url) in tabs.iter().zip(&args.urls) {
            tab.webview.Navigate(&HSTRING::from(url.as_str()))?;
        }
        SetWindowTextW(edit, &HSTRING::from(args.urls[0].as_str()))?;

        if args.mode != Mode::Interactive {
            SetTimer(Some(hwnd), TIMER_TIMEOUT, 90_000, None);
        }

        APP.with(|app| {
            *app.borrow_mut() = Some(App {
                hwnd,
                edit,
                env,
                tabs,
                mode: args.mode.clone(),
                sleep_background: args.sleep_background,
                settle_ms: args.settle_ms,
                marks,
            })
        });
        layout(hwnd);

        // 5. Message loop. Enter in the address bar navigates.
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WM_KEYDOWN && msg.wParam.0 == 0x0D && msg.hwnd == edit {
                navigate_from_address_bar();
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

fn parse_args(raw: &[String]) -> AnyResult<Args> {
    let home = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into());
    let mut args = Args {
        urls: Vec::new(),
        exts: Vec::new(),
        profile: PathBuf::from(home).join(".browser-build").join("spike-profile"),
        mode: Mode::Interactive,
        sleep_background: false,
        settle_ms: 10_000,
    };
    let mut it = raw.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().cloned().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--url" => args.urls.push(normalize_url(&value()?)),
            "--tabs" => {
                args.mode = Mode::Memory;
                args.urls.extend(value()?.split(',').map(normalize_url));
            }
            "--ext" => args.exts.push(std::fs::canonicalize(value()?)?),
            "--profile" => args.profile = PathBuf::from(value()?),
            "--bench" => args.mode = Mode::Bench,
            "--probe" => args.mode = Mode::Probe(value()?),
            "--sleep" => args.sleep_background = true,
            "--settle" => args.settle_ms = value()?.parse()?,
            other => return Err(format!("unknown argument: {other}").into()),
        }
    }
    if args.urls.is_empty() {
        args.urls.push("https://www.google.com/".into());
    }
    Ok(args)
}

unsafe fn create_environment(args: &Args) -> AnyResult<ICoreWebView2Environment> {
    let options = CoreWebView2EnvironmentOptions::default();
    unsafe {
        options.set_are_browser_extensions_enabled(true);
    }
    let options: ICoreWebView2EnvironmentOptions = options.into();
    let profile = HSTRING::from(args.profile.as_os_str());
    let (tx, rx) = mpsc::channel();
    CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| unsafe {
            CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &profile, &options, &handler)
                .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |hr, env| {
            hr?;
            tx.send(env.ok_or_else(|| windows::core::Error::from(E_POINTER)))
                .expect("send environment");
            Ok(())
        }),
    )
    .map_err(|e| format!("creating engine environment: {e:?}"))?;
    Ok(rx.recv()??)
}

unsafe fn create_controller(
    env: &ICoreWebView2Environment,
    hwnd: HWND,
) -> AnyResult<ICoreWebView2Controller> {
    let (tx, rx) = mpsc::channel();
    let env = env.clone();
    CreateCoreWebView2ControllerCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| unsafe {
            env.CreateCoreWebView2Controller(hwnd, &handler)
                .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |hr, controller| {
            hr?;
            tx.send(controller.ok_or_else(|| windows::core::Error::from(E_POINTER)))
                .expect("send controller");
            Ok(())
        }),
    )
    .map_err(|e| format!("creating tab: {e:?}"))?;
    Ok(rx.recv()??)
}

unsafe fn add_extension(profile: &ICoreWebView2Profile7, dir: &PathBuf) {
    let path = HSTRING::from(dir.as_os_str());
    let label = dir.display().to_string();
    let result = ProfileAddBrowserExtensionCompletedHandler::wait_for_async_operation(
        Box::new({
            let profile = profile.clone();
            move |handler| unsafe {
                profile
                    .AddBrowserExtension(&path, &handler)
                    .map_err(webview2_com::Error::WindowsError)
            }
        }),
        Box::new(move |hr, ext| {
            match (hr, ext) {
                (Ok(()), Some(ext)) => unsafe {
                    let mut name = PWSTR::null();
                    let mut id = PWSTR::null();
                    let _ = ext.Name(&mut name);
                    let _ = ext.Id(&mut id);
                    println!("EXTENSION loaded name=\"{}\" id={}", take_pwstr(name), take_pwstr(id));
                },
                (Err(e), _) => println!("EXTENSION failed {label}: {e}"),
                (Ok(()), None) => println!("EXTENSION failed {label}: no extension returned"),
            }
            Ok(())
        }),
    );
    if let Err(e) = result {
        println!("EXTENSION failed: {e:?}");
    }
}

unsafe fn attach_events(index: usize, webview: &ICoreWebView2, hwnd: HWND, edit: HWND) -> AnyResult<()> {
    let mut token = 0i64;
    unsafe {
        webview.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                let mut ok = windows::core::BOOL(0);
                if let Some(args) = args {
                    let _ = args.IsSuccess(&mut ok);
                }
                let _ = PostMessageW(Some(hwnd), WM_APP_NAV, WPARAM(index), LPARAM(ok.0 as isize));
                Ok(())
            })),
            &mut token,
        )?;
        webview.add_WebMessageReceived(
            &WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let mut text = PWSTR::null();
                    if args.TryGetWebMessageAsString(&mut text).is_ok() {
                        let text = take_pwstr(text);
                        PENDING_MESSAGES.with(|q| q.borrow_mut().push(text));
                        let _ = PostMessageW(Some(hwnd), WM_APP_MSG, WPARAM(index), LPARAM(0));
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        if index == 0 {
            webview.add_DocumentTitleChanged(
                &DocumentTitleChangedEventHandler::create(Box::new(move |wv, _| {
                    if let Some(wv) = wv {
                        let mut title = PWSTR::null();
                        wv.DocumentTitle(&mut title)?;
                        let title = take_pwstr(title);
                        let _ = SetWindowTextW(hwnd, &HSTRING::from(format!("{title} - Browser spike")));
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            webview.add_SourceChanged(
                &SourceChangedEventHandler::create(Box::new(move |wv, _| {
                    if let Some(wv) = wv {
                        let mut src = PWSTR::null();
                        wv.Source(&mut src)?;
                        let _ = SetWindowTextW(edit, &HSTRING::from(take_pwstr(src)));
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        }
    }
    Ok(())
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_SIZE => {
            layout(hwnd);
            LRESULT(0)
        }
        WM_APP_NAV => {
            on_navigation_completed(wparam.0, lparam.0 != 0);
            LRESULT(0)
        }
        WM_APP_MSG => {
            let messages = PENDING_MESSAGES.with(|q| std::mem::take(&mut *q.borrow_mut()));
            for m in messages {
                println!("PROBE {m}");
            }
            close_window();
            LRESULT(0)
        }
        WM_TIMER => {
            on_timer(wparam.0);
            LRESULT(0)
        }
        WM_DESTROY => {
            APP.with(|app| {
                if let Some(app) = app.borrow_mut().take() {
                    for tab in &app.tabs {
                        let _ = unsafe { tab.controller.Close() };
                    }
                }
            });
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn layout(hwnd: HWND) {
    APP.with(|app| {
        let Ok(app) = app.try_borrow() else { return };
        let Some(app) = app.as_ref() else { return };
        unsafe {
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let bar = (34 * GetDpiForWindow(hwnd) / 96) as i32;
            let pad = bar / 8;
            let _ = MoveWindow(app.edit, pad, pad, rc.right - 2 * pad, bar - 2 * pad, true);
            let page = RECT { left: 0, top: bar, right: rc.right, bottom: rc.bottom };
            for tab in &app.tabs {
                let _ = tab.controller.SetBounds(page);
            }
        }
    });
}

fn navigate_from_address_bar() {
    APP.with(|app| {
        let app = app.borrow();
        let Some(app) = app.as_ref() else { return };
        unsafe {
            let mut buf = [0u16; 4096];
            let len = GetWindowTextW(app.edit, &mut buf) as usize;
            let url = normalize_url(&String::from_utf16_lossy(&buf[..len]));
            let _ = app.tabs[0].webview.Navigate(&HSTRING::from(url));
            let _ = app.tabs[0]
                .controller
                .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
        }
    });
}

fn on_navigation_completed(index: usize, success: bool) {
    APP.with(|app| {
        let mut app = app.borrow_mut();
        let Some(app) = app.as_mut() else { return };
        let first_load = !app.tabs[index].loaded;
        app.tabs[index].loaded = true;
        if !first_load {
            return;
        }
        if !success {
            println!("NAV tab={index} failed");
        }
        match app.mode.clone() {
            Mode::Bench if index == 0 => {
                app.marks.push(("page_loaded", ms_since_process_start()));
                let fields: Vec<String> =
                    app.marks.iter().map(|(k, v)| format!("\"{k}\":{v:.1}")).collect();
                println!("BENCH {{{}}}", fields.join(","));
                post_close(app.hwnd);
            }
            Mode::Probe(name) if index == 0 => {
                let script = HSTRING::from(probe_script(&name));
                unsafe {
                    let _ = app.tabs[0].webview.ExecuteScript(
                        &script,
                        &ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(()))),
                    );
                }
            }
            Mode::Memory if app.tabs.iter().all(|t| t.loaded) => unsafe {
                SetTimer(Some(app.hwnd), TIMER_SETTLED, app.settle_ms, None);
            },
            _ => {}
        }
    });
}

fn on_timer(id: usize) {
    APP.with(|app| {
        let app = app.borrow();
        let Some(app) = app.as_ref() else { return };
        unsafe {
            let _ = KillTimer(Some(app.hwnd), id);
        }
        match id {
            TIMER_SETTLED => {
                print_engine_memory(&app.env, "awake", app.tabs.len());
                if app.sleep_background {
                    for tab in &app.tabs[1..] {
                        unsafe {
                            if let Ok(wv19) = tab.webview.cast::<ICoreWebView2_19>() {
                                let _ = wv19.SetMemoryUsageTargetLevel(
                                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
                                );
                            }
                            if let Ok(wv3) = tab.webview.cast::<ICoreWebView2_3>() {
                                let _ = wv3.TrySuspend(&TrySuspendCompletedHandler::create(
                                    Box::new(|_, _| Ok(())),
                                ));
                            }
                        }
                    }
                    unsafe { SetTimer(Some(app.hwnd), TIMER_ASLEEP, app.settle_ms, None) };
                } else {
                    post_close(app.hwnd);
                }
            }
            TIMER_ASLEEP => {
                print_engine_memory(&app.env, "background_asleep", app.tabs.len());
                post_close(app.hwnd);
            }
            TIMER_TIMEOUT => {
                let loaded = app.tabs.iter().filter(|t| t.loaded).count();
                println!("TIMEOUT loaded={loaded}/{}", app.tabs.len());
                post_close(app.hwnd);
            }
            _ => {}
        }
    });
}

fn post_close(hwnd: HWND) {
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

fn close_window() {
    let hwnd = APP.with(|app| app.borrow().as_ref().map(|a| a.hwnd));
    if let Some(hwnd) = hwnd {
        post_close(hwnd);
    }
}

fn probe_script(name: &str) -> String {
    match name {
        "drm" => r#"(async () => {
            const cfg = [{ initDataTypes: ['cenc'],
              audioCapabilities: [{ contentType: 'audio/mp4; codecs="mp4a.40.2"' }],
              videoCapabilities: [{ contentType: 'video/mp4; codecs="avc1.42E01E"' }] }];
            const o = { ua: navigator.userAgent,
              brands: navigator.userAgentData ? navigator.userAgentData.brands.map(b => b.brand + ' ' + b.version) : [],
              extensionContentScript: document.documentElement.dataset.spikeExt === '1' };
            for (const k of ['com.widevine.alpha', 'com.microsoft.playready.recommendation', 'com.microsoft.playready', 'org.w3.clearkey']) {
              try { await navigator.requestMediaKeySystemAccess(k, cfg); o[k] = 'supported'; }
              catch (e) { o[k] = 'NO (' + e.name + ')'; }
            }
            chrome.webview.postMessage(JSON.stringify(o));
          })();"#
            .into(),
        _ => r#"setTimeout(() => {
            const r = performance.getEntriesByType('resource');
            const n = performance.getEntriesByType('navigation')[0] || {};
            chrome.webview.postMessage(JSON.stringify({
              site: location.host,
              extensionActive: document.documentElement.dataset.spikeExt === '1',
              requests: r.length,
              domContentLoadedMs: Math.round(n.domContentLoadedEventEnd || 0),
              loadMs: Math.round(n.loadEventEnd || 0),
              jsHeapMB: performance.memory ? Math.round(performance.memory.usedJSHeapSize / 1048576) : null
            }));
          }, 5000);"#
            .into(),
    }
}

// ---------- measurement helpers ----------

fn filetime_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64
}

/// Milliseconds since this process was created (includes OS process start-up).
fn ms_since_process_start() -> f64 {
    unsafe {
        let (mut created, mut exited, mut kernel, mut user) =
            (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let _ = GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user);
        let now = GetSystemTimePreciseAsFileTime();
        (filetime_to_u64(now).saturating_sub(filetime_to_u64(created))) as f64 / 10_000.0
    }
}

/// (private working set, working set) in bytes. Private working set is what
/// Task Manager shows in its "Memory" column.
fn process_memory(pid: u32) -> Option<(usize, usize)> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut counters = PROCESS_MEMORY_COUNTERS_EX2 {
            cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,
            ..Default::default()
        };
        let ok = GetProcessMemoryInfo(
            handle,
            &mut counters as *mut _ as *mut PROCESS_MEMORY_COUNTERS,
            counters.cb,
        );
        let _ = CloseHandle(handle);
        ok.ok()?;
        Some((counters.PrivateWorkingSetSize, counters.WorkingSetSize))
    }
}

fn mb(bytes: usize) -> f64 {
    bytes as f64 / 1_048_576.0
}

fn print_engine_memory(env: &ICoreWebView2Environment, phase: &str, tabs: usize) {
    let mut by_kind: HashMap<&'static str, (usize, usize)> = HashMap::new();
    let mut total = 0usize;
    let mut add = |kind: &'static str, pid: u32| {
        if let Some((private, _)) = process_memory(pid) {
            total += private;
            let e = by_kind.entry(kind).or_default();
            e.0 += 1;
            e.1 += private;
        }
    };
    add("shell", std::process::id());
    unsafe {
        if let Ok(env8) = env.cast::<ICoreWebView2Environment8>() {
            if let Ok(infos) = env8.GetProcessInfos() {
                let mut count = 0u32;
                let _ = infos.Count(&mut count);
                for i in 0..count {
                    let Ok(info) = infos.GetValueAtIndex(i) else { continue };
                    let (mut pid, mut kind) = (0i32, COREWEBVIEW2_PROCESS_KIND::default());
                    let _ = info.ProcessId(&mut pid);
                    let _ = info.Kind(&mut kind);
                    add(process_kind_name(kind), pid as u32);
                }
            }
        }
    }
    let mut parts: Vec<String> = by_kind
        .iter()
        .map(|(k, (n, b))| format!("{k}:{n}x={:.0}MB", mb(*b)))
        .collect();
    parts.sort();
    println!(
        "MEM phase={phase} tabs={tabs} total_private_mb={:.0} [{}]",
        mb(total),
        parts.join(" ")
    );
}

fn process_kind_name(kind: COREWEBVIEW2_PROCESS_KIND) -> &'static str {
    match kind {
        COREWEBVIEW2_PROCESS_KIND_BROWSER => "browser",
        COREWEBVIEW2_PROCESS_KIND_RENDERER => "renderer",
        COREWEBVIEW2_PROCESS_KIND_UTILITY => "utility",
        COREWEBVIEW2_PROCESS_KIND_GPU => "gpu",
        _ => "other",
    }
}

/// Sums memory for a process and all of its descendants (used to measure other browsers).
fn print_memtree(root: u32) -> AnyResult<()> {
    let mut procs: Vec<(u32, u32, String)> = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?;
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                procs.push((
                    entry.th32ProcessID,
                    entry.th32ParentProcessID,
                    String::from_utf16_lossy(&entry.szExeFile[..len]),
                ));
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    let mut tree = vec![root];
    let mut i = 0;
    while i < tree.len() {
        let parent = tree[i];
        for (pid, ppid, _) in &procs {
            if *ppid == parent && *pid != parent && !tree.contains(pid) {
                tree.push(*pid);
            }
        }
        i += 1;
    }
    let mut total = 0usize;
    let mut names: HashMap<String, usize> = HashMap::new();
    for pid in &tree {
        if let Some((private, _)) = process_memory(*pid) {
            total += private;
            if let Some((_, _, name)) = procs.iter().find(|p| p.0 == *pid) {
                *names.entry(name.clone()).or_default() += 1;
            }
        }
    }
    let mut parts: Vec<String> = names.iter().map(|(n, c)| format!("{n}:{c}x")).collect();
    parts.sort();
    println!(
        "MEMTREE root={root} processes={} total_private_mb={:.0} [{}]",
        tree.len(),
        mb(total),
        parts.join(" ")
    );
    Ok(())
}

fn normalize_url(input: &str) -> String {
    let s = input.trim();
    if s.contains("://") || s.starts_with("about:") || s.starts_with("edge:") {
        s.to_string()
    } else if !s.contains(' ') && (s.contains('.') || s.starts_with("localhost")) {
        format!("https://{s}")
    } else {
        let q: String = s
            .bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
                b' ' => "+".into(),
                _ => format!("%{b:02X}"),
            })
            .collect();
        format!("https://www.google.com/search?q={q}")
    }
}
