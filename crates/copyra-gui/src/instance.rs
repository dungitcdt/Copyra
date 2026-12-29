//! Keeps the app to one window: later starts hand their request to the first.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::mem::ManuallyDrop;
use std::os::windows::io::{FromRawHandle, RawHandle};
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::sleep;
use std::time::Duration;

use copyra_core::default_dir;
use eframe::egui::Context;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows::Win32::System::Pipes::*;
use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
use windows::core::HSTRING;

use crate::app::Message;

/// One name per user, as the notes folder is.
fn pipe_name() -> String {
    let dir = default_dir().unwrap_or_default();
    let dir = dir.to_string_lossy().to_lowercase();
    format!(r"\\.\pipe\copyra-{}", dir.replace(['\\', '/', ':'], "-"))
}

pub struct Server(HANDLE);

/// Set once the app takes no more requests because it is about to exit.
pub type Closed = Arc<Mutex<bool>>;

// SAFETY: a pipe handle may be used from any thread.
unsafe impl Send for Server {}

/// Hands `message` to the app that is already open, or returns it with a
/// server if this is the first.
pub fn claim(message: Message) -> Option<(Message, Option<Server>)> {
    let name = pipe_name();
    // Explorer may start the app once per selected file, all at the same time.
    for _ in 0..200 {
        // SAFETY: plain values, and a string that outlives the call. The
        // default security lets only this user and administrators write.
        let pipe = unsafe {
            CreateNamedPipeW(
                &HSTRING::from(&name),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                64,
                64 * 1024,
                0,
                None,
            )
        };
        if !pipe.is_invalid() {
            return Some((message, Some(Server(pipe))));
        }
        if let Ok(mut pipe) = OpenOptions::new().read(true).write(true).open(&name) {
            // Lets the open window come to the front.
            // SAFETY: takes a plain value; -1 means any process.
            let _ = unsafe { AllowSetForegroundWindow(u32::MAX) };
            // No answer means that the app is closing: then try again.
            let sent = pipe.write_all(encode(&message).as_bytes());
            if sent.is_ok() && pipe.read_exact(&mut [0]).is_ok() {
                return None;
            }
        }
        sleep(Duration::from_millis(25));
    }
    // The other one does not answer; a second window beats nothing at all.
    Some((message, None))
}

impl Server {
    /// Passes on requests for as long as the app runs.
    pub fn listen(self, send: Sender<Message>, closed: Closed, context: Arc<OnceLock<Context>>) {
        std::thread::spawn(move || {
            let pipe = self;
            // SAFETY: the handle is open and owned by this thread, and never
            // closed here: it lasts as long as the process.
            let mut file =
                ManuallyDrop::new(unsafe { File::from_raw_handle(pipe.0.0 as RawHandle) });
            loop {
                // Fails if a client was quicker than this call, which is fine.
                // SAFETY: see above; not overlapped.
                let _ = unsafe { ConnectNamedPipe(pipe.0, None) };
                let message = receive(&mut *file);
                let nothing = message.is_none();
                if let Some(message) = message {
                    // Holding the lock, so that the app cannot close between
                    // taking the message and answering.
                    let closed = closed.lock().unwrap();
                    if !*closed && send.send(message).is_ok() && file.write_all(&[1]).is_ok() {
                        // Waits until the answer was read.
                        let _ = file.sync_all();
                    }
                    drop(closed);
                    if let Some(context) = context.get() {
                        context.request_repaint();
                    }
                }
                // SAFETY: see above.
                let _ = unsafe { DisconnectNamedPipe(pipe.0) };
                if nothing {
                    // Never spin if connecting keeps failing.
                    sleep(Duration::from_millis(10));
                }
            }
        });
    }
}

fn receive(pipe: &mut impl Read) -> Option<Message> {
    let (mut bytes, mut part) = (Vec::new(), [0; 4096]);
    // Paths are absolute, so none of them can look like the last line.
    while !bytes.ends_with(b"\nend\n") {
        match pipe.read(&mut part) {
            Ok(n) if n > 0 => bytes.extend(&part[..n]),
            _ => return None,
        }
    }
    decode(std::str::from_utf8(&bytes).ok()?)
}

/// One line per path: names cannot contain line breaks. The last line shows
/// that nothing is missing.
fn encode(message: &Message) -> String {
    let (kind, dest, paths) = match message {
        Message::Show => ("show", None, &[][..]),
        Message::Add(paths, dest) => ("add", dest.as_ref(), &paths[..]),
        Message::Paste(paths, dest) => ("paste", Some(dest), &paths[..]),
        Message::EmptyClipboard => ("empty", None, &[][..]),
    };
    let dest = dest.map(|d| d.to_string_lossy()).unwrap_or_default();
    let mut text = format!("{kind}\n{dest}\n");
    for p in paths {
        text += &format!("{}\n", p.to_string_lossy());
    }
    text + "end\n"
}

fn decode(text: &str) -> Option<Message> {
    let mut lines = text.strip_suffix("end\n")?.lines();
    let (kind, dest) = (lines.next()?, lines.next()?);
    let paths: Vec<PathBuf> = lines.map(PathBuf::from).collect();
    Some(match kind {
        "show" => Message::Show,
        "empty" => Message::EmptyClipboard,
        "add" => Message::Add(paths, (!dest.is_empty()).then(|| dest.into())),
        "paste" => Message::Paste(paths, dest.into()),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_survive_the_trip() {
        for m in [
            Message::Show,
            Message::EmptyClipboard,
            Message::Add(vec![r"C:\tệp 1".into(), "D:\\".into()], None),
            Message::Add(vec![], Some("E:\\".into())),
            Message::Paste(vec![r"C:\a".into()], r"D:\b".into()),
        ] {
            let text = encode(&m);
            assert_eq!(decode(&text[..text.len() - 1]), None);
            assert_eq!(receive(&mut text.as_bytes()), Some(m));
        }
    }
}
