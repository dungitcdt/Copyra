#![windows_subsystem = "windows"]

mod agent;
mod app;
mod clipboard;
mod glint;
mod icon;
mod instance;
mod settings;
mod theme;
mod widgets;
mod window;

use std::path::PathBuf;
use std::sync::{Arc, OnceLock, mpsc};

use app::Message;
use eframe::egui::{IconData, Theme, ViewportBuilder};

/// - `copyra-gui` opens the window
/// - `copyra-gui --agent` watches for Ctrl+V in Explorer
/// - `copyra-gui --ctrl-v on|off` turns that on or off
/// - `copyra-gui --paste ĐÍCH` copies what is on the clipboard right away
fn arguments() -> Message {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_none_or(|a| a != "--paste") {
        return Message::Show;
    }
    let files = clipboard::copied().files;
    match args.next().map(PathBuf::from) {
        Some(dir) if !files.is_empty() => {
            let dir = std::path::absolute(&dir).unwrap_or(dir);
            Message::Paste(files, dir)
        }
        _ => Message::EmptyClipboard,
    }
}

fn main() -> eframe::Result {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("--agent") => {
            agent::run();
            return Ok(());
        }
        Some("--ctrl-v") => {
            let on = args.next().is_some_and(|a| a == "on");
            std::process::exit(agent::set_enabled(on).is_err().into());
        }
        _ => {}
    }
    let Some((message, server)) = instance::claim(arguments()) else {
        return Ok(());
    };
    let (send, messages) = mpsc::channel();
    let context = Arc::new(OnceLock::new());
    let closed = instance::Closed::default();
    if let Some(server) = server {
        server.listen(send, closed.clone(), context.clone());
    }

    let settings = settings::Settings::load();
    let dark = settings.dark;
    let mut app = app::Copyra::new(settings, messages, closed);
    if app.begin(message) {
        return Ok(());
    }
    let icon = IconData {
        rgba: icon::draw(64),
        width: 64,
        height: 64,
    };
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("Copyra")
            .with_icon(icon)
            .with_inner_size([app::WIDTH, app::HEIGHT])
            .with_decorations(false)
            .with_resizable(false)
            .with_maximize_button(false),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "Copyra",
        options,
        Box::new(move |cc| {
            theme::install(&cc.egui_ctx);
            cc.egui_ctx
                .set_theme(if dark { Theme::Dark } else { Theme::Light });
            app.window = window::Window::new(cc);
            let _ = context.set(cc.egui_ctx.clone());
            Ok(Box::new(app))
        }),
    )
}
