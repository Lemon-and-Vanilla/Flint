//! Flint's own pages (flint://settings, flint://history, flint://bookmarks,
//! flint://passwords): served from HTML built into the program, and talking to Flint
//! through the engine's web-message channel. Flint answers only when the top-level
//! document of the tab is one of these pages.

use serde_json::{Value, json};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use windows::{
    Win32::UI::Shell::SHCreateMemStream,
    core::HSTRING,
};

use crate::{app::App, log};

pub const SCHEME: &str = "flint";

const COMMON_CSS: &str = include_str!("../pages/common.css");
const COMMON_JS: &str = include_str!("../pages/common.js");

/// Flint's accent color, which its own pages use too: (accent, text on it).
static PAGE_ACCENT: std::sync::RwLock<Option<(String, String)>> = std::sync::RwLock::new(None);

pub fn set_page_accent(theme: &crate::theme::Theme) {
    if let Ok(mut a) = PAGE_ACCENT.write() {
        *a = Some((theme.accent.hex(), theme.on_accent.hex()));
    }
}

fn accent_css() -> String {
    let Some((accent, text)) = PAGE_ACCENT.read().ok().and_then(|a| a.clone()) else { return String::new() };
    format!(":root{{--accent:{accent} !important;--accent-text:{text} !important}}")
}

/// The page name of an internal URL: "flint://history/?q=x" -> "history".
pub fn page_of(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("flint://")?;
    let name = rest.split(['/', '?', '#']).next()?;
    Some(name)
}

pub fn is_internal(url: &str) -> bool {
    url.starts_with("flint://")
}

/// Title shown in the tab before the page has loaded.
pub fn title_of(url: &str) -> Option<&'static str> {
    Some(match page_of(url)? {
        "settings" => "Settings",
        "history" => "History",
        "bookmarks" => "Bookmarks",
        "passwords" => "Passwords",
        "extensions" => "Extensions",
        "welcome" => "Welcome to Flint",
        "newtab" => "New tab",
        _ => return None,
    })
}

fn page_html(name: &str) -> Option<&'static str> {
    Some(match name {
        "settings" => include_str!("../pages/settings.html"),
        "history" => include_str!("../pages/history.html"),
        "bookmarks" => include_str!("../pages/bookmarks.html"),
        "passwords" => include_str!("../pages/passwords.html"),
        "extensions" => include_str!("../pages/extensions.html"),
        "welcome" => include_str!("../pages/welcome.html"),
        "newtab" => include_str!("../pages/newtab.html"),
        _ => return None,
    })
}

/// The response for an internal URL: (status, content type, body). Pages get the
/// shared style and script inlined; flint://favicon/<host> serves saved site icons.
pub fn document(url: &str, data_dir: &std::path::Path) -> (u16, &'static str, Vec<u8>) {
    if page_of(url) == Some("favicon") {
        let host = url.trim_start_matches("flint://favicon/").split(['?', '#']).next().unwrap_or("");
        let host = crate::util::url_decode(host);
        let file = crate::favicons::file_for(&data_dir.join("favicons"), &host);
        let alt = host.strip_prefix("www.").map(|h| crate::favicons::file_for(&data_dir.join("favicons"), h));
        return match std::fs::read(&file).or_else(|e| alt.map_or(Err(e), std::fs::read)) {
            Ok(bytes) => (200, "image/png", bytes),
            Err(_) => (404, "text/plain", Vec::new()),
        };
    }
    let (status, html) = page_html_for(url);
    (status, "text/html; charset=utf-8", html.into_bytes())
}

fn page_html_for(url: &str) -> (u16, String) {
    let html = page_of(url).and_then(page_html);
    match html {
        Some(h) => (
            200,
            h.replace("<!--COMMON-->", &format!("<style>{COMMON_CSS}{}</style><script>{COMMON_JS}</script>", accent_css())),
        ),
        None => (
            404,
            format!(
                "<!doctype html><meta charset=utf-8><title>Not found</title><style>{COMMON_CSS}</style>\
                 <main><h1>Page not found</h1><p>Flint has no page called <b>{}</b>.</p>\
                 <p><a href='flint://settings'>Settings</a> · <a href='flint://history'>History</a> · \
                 <a href='flint://bookmarks'>Bookmarks</a> · <a href='flint://passwords'>Passwords</a></p></main>",
                html_escape(url)
            ),
        ),
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// Answers a request for a flint:// URL (WebResourceRequested runs synchronously).
pub fn serve(
    env: &ICoreWebView2Environment,
    sender: Option<&ICoreWebView2>,
    args: &ICoreWebView2WebResourceRequestedEventArgs,
    data_dir: &std::path::Path,
) -> windows::core::Result<()> {
    unsafe {
        let request = args.Request()?;
        let mut uri = windows::core::PWSTR::null();
        request.Uri(&mut uri)?;
        let uri = webview2_com::take_pwstr(uri);
        // Opening a Flint page is fine from anywhere, but only Flint's own pages may
        // load things from flint:// (site icons would otherwise tell any website
        // which sites you visit).
        let mut context = COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL;
        let _ = args.ResourceContext(&mut context);
        let mut src = windows::core::PWSTR::null();
        let shown = sender.and_then(|w| w.Source(&mut src).ok().map(|_| webview2_com::take_pwstr(src))).unwrap_or_default();
        let (status, content_type, body) = if context == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT || is_internal(&shown) {
            document(&uri, data_dir)
        } else {
            (404, "text/plain", Vec::new())
        };
        let stream = SHCreateMemStream(Some(&body)).ok_or_else(windows::core::Error::from_thread)?;
        let reason = if status == 200 { "OK" } else { "Not Found" };
        let response = env.CreateWebResourceResponse(
            &stream,
            status as i32,
            &HSTRING::from(reason),
            &HSTRING::from(format!("Content-Type: {content_type}\r\nCache-Control: no-store")),
        )?;
        args.SetResponse(&response)?;
    }
    Ok(())
}

impl App {
    /// A message from a page. `source` is the URL of the tab's top-level document.
    pub fn on_web_message(&mut self, tab_id: u64, source: String, json: String) {
        let Ok(msg) = serde_json::from_str::<Value>(&json) else { return };
        if is_internal(&source) {
            let Some(page) = page_of(&source).map(str::to_string) else { return };
            let id = msg.get("id").cloned().unwrap_or(Value::Null);
            let cmd = msg.get("cmd").and_then(Value::as_str).unwrap_or("").to_string();
            let args = msg.get("args").cloned().unwrap_or(Value::Null);
            let reply = match page.as_str() {
                "settings" => self.settings_page(tab_id, &cmd, &args, id.clone()),
                // The welcome page uses the settings page's quick commands only.
                "welcome" if matches!(cmd.as_str(), "get" | "set" | "import" | "make_default") => {
                    self.settings_page(tab_id, &cmd, &args, id.clone())
                }
                "history" => self.history_page(&cmd, &args),
                "bookmarks" => self.bookmarks_page(tab_id, &cmd, &args),
                "passwords" => self.passwords_page(tab_id, &cmd, &args, id.clone()),
                "extensions" => self.extensions_page(tab_id, &cmd, &args),
                "newtab" => self.newtab_page(tab_id, &cmd, &args),
                _ => None,
            };
            if let Some(data) = reply {
                self.reply_page(tab_id, &page, id, data);
            }
        } else if msg.get("flint").and_then(Value::as_str) == Some("pw") {
            self.on_password_message(tab_id, &source, &msg);
        }
    }

    /// Sends a reply to request `id` of internal page `page`, if the tab still shows it.
    pub fn reply_page(&mut self, tab_id: u64, page: &str, id: Value, data: Value) {
        let Some(tab) = self.tab_mut(tab_id) else { return };
        let Some(view) = &tab.view else { return };
        let mut src = windows::core::PWSTR::null();
        let current = unsafe { view.webview.Source(&mut src) }.map(|_| webview2_com::take_pwstr(src)).unwrap_or_default();
        if page_of(&current) != Some(page) {
            log!("internal: reply dropped, tab left flint://{page}");
            return;
        }
        let text = json!({ "id": id, "data": data }).to_string();
        unsafe {
            let _ = view.webview.PostWebMessageAsJson(&HSTRING::from(text));
        }
    }

    /// Tells every open copy of an internal page that its data changed (e.g. the
    /// bookmarks page after a bookmark was added with the star).
    pub fn notify_pages(&mut self, page: &str) {
        let text = HSTRING::from(json!({ "event": "changed" }).to_string());
        for w in &self.windows {
            for t in &w.tabs {
                if page_of(&t.url) != Some(page) {
                    continue;
                }
                if let Some(v) = &t.view {
                    unsafe {
                        let _ = v.webview.PostWebMessageAsJson(&text);
                    }
                }
            }
        }
    }
}

/// Registers the flint:// scheme with the engine (must be set before it starts).
pub fn scheme_registration() -> ICoreWebView2CustomSchemeRegistration {
    let reg = webview2_com::CoreWebView2CustomSchemeRegistration::new(SCHEME.to_string());
    unsafe {
        reg.set_treat_as_secure(true);
        reg.set_has_authority_component(true);
    }
    reg.into()
}

/// Route flint:// requests of a view to `serve`.
pub fn attach(webview: &ICoreWebView2, env: ICoreWebView2Environment, data_dir: std::path::PathBuf) -> windows::core::Result<()> {
    let mut token = 0i64;
    unsafe {
        webview.AddWebResourceRequestedFilter(&HSTRING::from("flint://*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
        webview.add_WebResourceRequested(
            &webview2_com::WebResourceRequestedEventHandler::create(Box::new(move |sender, args| {
                if let Some(args) = args {
                    if let Err(e) = serve(&env, sender.as_ref(), &args, &data_dir) {
                        log!("internal: serve failed: {e}");
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
    }
    Ok(())
}
