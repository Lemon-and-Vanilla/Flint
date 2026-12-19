//! Flint: a fast, lightweight Windows browser built on Microsoft's WebView2 engine.
#![windows_subsystem = "windows"]

mod app;
mod backup;
mod bar;
mod blocker;
mod bookmarks;
mod bookmarks_ui;
mod crash;
mod ext_popup;
mod ext_ui;
mod extensions;
mod favicons;
mod hello;
mod history;
mod import;
mod internal;
mod omnibox;
mod pages_backend;
mod palette;
mod paint;
mod passwords;
mod passwords_ui;
mod profiles;
mod render;
mod session;
mod settings;
mod shortcuts;
mod single_instance;
mod tab;
mod tabdrag;
mod updater;
mod theme;
mod util;
mod window;
mod winshell;

fn main() {
    let cli = util::Cli::parse();
    util::init_log(&cli.data_dir);
    match cli.task {
        util::Task::Register => return winshell::register(),
        util::Task::Uninstall => return winshell::uninstall(&cli.data_dir),
        util::Task::Browse => {}
    }
    crash::install(&cli.data_dir);
    profiles::init(cli.base_dir.clone(), cli.base_explicit, cli.profile.clone());
    winshell::set_app_id();
    match single_instance::acquire(&cli.data_dir, &cli.urls) {
        single_instance::Status::Primary(_guard) => {
            if let Err(e) = app::run(cli) {
                log!("fatal: {e}");
            }
        }
        single_instance::Status::Forwarded => {}
        single_instance::Status::NotResponding => unsafe {
            use windows::Win32::UI::WindowsAndMessaging::{MB_ICONWARNING, MB_OK, MessageBoxW};
            MessageBoxW(
                None,
                windows::core::w!(
                    "Flint is still closing, or isn't responding.\n\nWait a few seconds and try again. If it stays stuck, close Flint in Task Manager (Ctrl+Shift+Esc), then open it again."
                ),
                windows::core::w!("Flint"),
                MB_OK | MB_ICONWARNING,
            );
        },
    }
}
