#![windows_subsystem = "windows"]

mod app;
mod clipboard;
mod icon;
mod instance;
mod settings;
mod theme;
mod widgets;

use std::path::PathBuf;
use std::sync::{Arc, OnceLock, mpsc};

use app::Message;
use eframe::egui::{IconData, Theme, ViewportBuilder};

/// - `copyra-gui [NGUỒN]... [--to ĐÍCH]` fills in the form
/// - `copyra-gui --paste ĐÍCH` copies what is on the clipboard right away
fn arguments() -> Message {
    let full = |p: PathBuf| std::path::absolute(&p).unwrap_or(p);
    let (mut sources, mut dest) = (Vec::new(), None);
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--to" {
            dest = args.next().map(|p| full(p.into()));
        } else if arg == "--paste" {
            let files = clipboard::files();
            return match args.next() {
                Some(dir) if !files.is_empty() => Message::Paste(files, full(dir.into())),
                _ => Message::EmptyClipboard,
            };
        } else {
            sources.push(full(arg.into()));
        }
    }
    if sources.is_empty() && dest.is_none() {
        return Message::Show;
    }
    Message::Add(sources, dest)
}

fn main() -> eframe::Result {
    let Some((message, server)) = instance::claim(arguments()) else {
        return Ok(());
    };
    let (send, messages) = mpsc::channel();
    let _ = send.send(message);
    let context = Arc::new(OnceLock::new());
    if let Some(server) = server {
        server.listen(send, context.clone());
    }

    let settings = settings::Settings::load();
    let icon = IconData {
        rgba: icon::draw(64),
        width: 64,
        height: 64,
    };
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("Copyra")
            .with_icon(icon)
            .with_inner_size([460.0, 420.0])
            .with_min_inner_size([400.0, 370.0]),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "Copyra",
        options,
        Box::new(move |cc| {
            theme::install(&cc.egui_ctx);
            cc.egui_ctx.set_theme(if settings.dark {
                Theme::Dark
            } else {
                Theme::Light
            });
            let _ = context.set(cc.egui_ctx.clone());
            Ok(Box::new(app::Copyra::new(settings, messages)))
        }),
    )
}
