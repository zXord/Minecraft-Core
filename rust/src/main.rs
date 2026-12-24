#![cfg_attr(windows, windows_subsystem = "windows")]

use minecraft_core::desktop::native::{Options, run};

fn main() {
    #[cfg(all(windows, feature = "distribution"))]
    if let [action, mode, location] = std::env::args_os().skip(1).collect::<Vec<_>>().as_slice()
        && action == "--setup-window"
    {
        let code = minecraft_core::desktop::native::setup_window(mode, location.into())
            .unwrap_or_else(|error| {
                eprintln!("{error:#}");
                3
            });
        std::process::exit(code);
    }
    #[cfg(all(windows, feature = "distribution"))]
    if let [action] = std::env::args_os().skip(1).collect::<Vec<_>>().as_slice()
        && matches!(
            action.to_str(),
            Some("--register-shortcut" | "--unregister-shortcuts")
        )
    {
        use minecraft_core::desktop::notifications;
        let result = if action == "--register-shortcut" {
            notifications::register_installed_shortcut()
        } else {
            notifications::unregister_installed_shortcuts()
        };
        if let Err(error) = result {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        return;
    }
    if let Err(error) = Options::from_args(std::env::args_os().skip(1)).and_then(run) {
        let message = format!("{error:#}");
        eprintln!("{message}");
        rfd::MessageDialog::new()
            .set_title(minecraft_core::desktop::native::TITLE)
            .set_level(rfd::MessageLevel::Error)
            .set_description(message)
            .show();
        std::process::exit(1);
    }
}
