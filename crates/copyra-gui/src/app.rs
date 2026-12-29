use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::thread::sleep;
use std::time::{Duration, Instant};

use copyra_core::{
    Conflict, Failure, Job, Options, Pending, Progress, Request, default_dir, human, pending, start,
};
use eframe::egui::{
    Align, CentralPanel, Context, Frame, Layout, Margin, ScrollArea, Theme, Ui, UiBuilder,
    ViewportCommand, vec2,
};

use crate::agent;
use crate::instance::Closed;
use crate::settings::Settings;
use crate::theme::{glyph, icon, palette, regular, semibold};
use crate::widgets::{
    CARD_MARGIN, CONTROL_HEIGHT, button, card, checkbox, icon_button, label, paragraph, primary,
    progress_bar, segmented, stat, text_field,
};

/// What another start of the app, usually from Explorer's menu, asks for.
#[derive(Debug, PartialEq)]
pub enum Message {
    /// Put these on the list of sources.
    Add(Vec<PathBuf>, Option<PathBuf>),
    /// Copy these into the folder right away.
    Paste(Vec<PathBuf>, PathBuf),
    /// Asked to paste, but there was nothing to paste.
    EmptyClipboard,
    /// Only come to the front.
    Show,
}

const CHOICES: [(Conflict, &str); 3] = [
    (Conflict::Skip, "Bỏ qua"),
    (Conflict::Newer, "Ghi đè nếu mới hơn"),
    (Conflict::Overwrite, "Luôn ghi đè"),
];

struct Source {
    path: PathBuf,
    is_dir: bool,
}

struct Running {
    job: Job,
    cancelling: bool,
    samples: VecDeque<(Instant, u64, u64)>,
}

struct Ended {
    progress: Progress,
    failures: Vec<Failure>,
    pending: Option<Pending>,
    show_failures: bool,
}

enum State {
    /// Some of the sources, named here, already exist in the destination.
    Asking(String),
    Waiting(Option<Pending>),
    Running(Box<Running>),
    Ended(Box<Ended>),
    /// Left over from an earlier run of the app.
    Interrupted(Pending),
    Refused(String),
}

struct Item {
    request: Request,
    state: State,
}

/// What a click in the queue asks for, carried out once painting is over.
enum Action {
    Remove(usize),
    Continue(usize),
    Answer(usize, Conflict),
}

#[derive(PartialEq)]
enum View {
    Setup,
    Queue,
}

pub struct Copyra {
    sources: Vec<Source>,
    dest: String,
    error: Option<String>,
    queue: Vec<Item>,
    view: View,
    settings: Settings,
    messages: Receiver<Message>,
    closed: Closed,
    /// Opened only to paste: closes by itself once all went well.
    passing: bool,
    /// Whether Ctrl+V in Explorer goes to Copyra.
    ctrl_v: bool,
    asking_to_close: bool,
    closing: bool,
}

impl Copyra {
    pub fn new(settings: Settings, messages: Receiver<Message>, closed: Closed) -> Self {
        let left_over = default_dir().map_or(Vec::new(), |dir| pending(&dir));
        let queue: Vec<_> = left_over
            .into_iter()
            .map(|p| Item {
                request: p.request.clone(),
                state: State::Interrupted(p),
            })
            .collect();
        Self {
            sources: Vec::new(),
            dest: String::new(),
            error: None,
            view: if queue.is_empty() {
                View::Setup
            } else {
                View::Queue
            },
            queue,
            settings,
            messages,
            closed,
            passing: false,
            ctrl_v: agent::enabled(),
            asking_to_close: false,
            closing: false,
        }
    }

    /// Takes the request the app was started with. Returns `true` if it was a
    /// short copy that is done already, so that no window is needed.
    pub fn begin(&mut self, message: Message) -> bool {
        self.passing = matches!(message, Message::Paste(..));
        self.receive(message);
        let until = Instant::now() + Duration::from_millis(500);
        while self.passing && Instant::now() < until {
            self.advance();
            if self.all_well() {
                return self.leave();
            }
            if self.running().is_none() {
                break;
            }
            sleep(Duration::from_millis(5));
        }
        false
    }

    /// Whether everything was copied and there is nothing to tell.
    fn all_well(&self) -> bool {
        self.queue.iter().all(|i| match &i.state {
            State::Ended(e) => {
                let p = &e.progress;
                !p.cancelled && p.failed == 0 && p.skipped_links == 0
            }
            State::Interrupted(_) => true,
            _ => false,
        })
    }

    /// Stops taking requests, unless one has just come in.
    fn leave(&mut self) -> bool {
        let closed = self.closed.clone();
        let mut closed = closed.lock().unwrap();
        match self.messages.try_recv() {
            Ok(message) => {
                self.receive(message);
                false
            }
            Err(_) => {
                *closed = true;
                true
            }
        }
    }

    fn receive(&mut self, message: Message) {
        self.passing &= matches!(message, Message::Paste(..));
        match message {
            Message::Add(paths, dest) => {
                self.add(paths);
                if let Some(dest) = dest {
                    self.dest = dest.to_string_lossy().into_owned();
                }
                self.view = View::Setup;
            }
            Message::Paste(sources, dest) => {
                let there: Vec<_> = sources
                    .iter()
                    .filter_map(|s| Some((s, dest.join(s.file_name()?))))
                    .filter(|(s, to)| *s != to && to.symlink_metadata().is_ok())
                    .map(|(s, _)| format!("\"{}\"", name(s)))
                    .collect();
                self.enqueue(sources, dest);
                if let (Some(first), Some(item)) = (there.first(), self.queue.last_mut()) {
                    item.state = State::Asking(match there.len() {
                        1 => first.clone(),
                        n => format!("{first} và {} mục khác", n - 1),
                    });
                }
            }
            Message::EmptyClipboard => {
                let text = "Clipboard chưa có file nào. Hãy chọn file trong Explorer, bấm Ctrl+C rồi thử lại.";
                self.error = Some(text.into());
                self.view = View::Setup;
            }
            Message::Show => {}
        }
    }

    fn add(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        for path in paths {
            if !self.sources.iter().any(|s| s.path == path) {
                self.sources.push(Source {
                    is_dir: path.is_dir(),
                    path,
                });
            }
        }
        self.error = None;
    }

    fn enqueue(&mut self, sources: Vec<PathBuf>, dest: PathBuf) {
        let options = Options {
            conflict: self.settings.conflict,
            verify: self.settings.verify,
            journal: default_dir(),
            ..Default::default()
        };
        self.queue.push(Item {
            request: Request {
                sources,
                dest,
                options,
            },
            state: State::Waiting(None),
        });
        self.view = View::Queue;
    }

    fn submit(&mut self) {
        let dest = PathBuf::from(self.dest.trim().trim_matches('"'));
        if !dest.is_absolute() {
            self.error = Some("Hãy nhập đường dẫn đích đầy đủ, ví dụ D:\\Sao lưu".into());
            return;
        }
        self.passing = false;
        let sources = self.sources.drain(..).map(|s| s.path).collect();
        self.enqueue(sources, dest);
    }

    fn running(&self) -> Option<&Running> {
        self.queue.iter().find_map(|i| match &i.state {
            State::Running(r) => Some(&**r),
            _ => None,
        })
    }

    fn waiting(&self) -> usize {
        let waits = |i: &&Item| matches!(i.state, State::Waiting(_));
        self.queue.iter().filter(waits).count()
    }

    /// Notices a finished job and starts the next one: only one runs at a
    /// time, as two would compete for the same disks.
    fn advance(&mut self) {
        for item in &mut self.queue {
            if let State::Running(run) = &item.state {
                let progress = run.job.progress();
                if !progress.finished {
                    return;
                }
                item.state = State::Ended(Box::new(Ended {
                    failures: run.job.failures(),
                    pending: run.job.pending(),
                    progress,
                    show_failures: false,
                }));
            }
        }
        for item in &mut self.queue {
            if let State::Waiting(previous) = &mut item.state {
                let started = match previous.take() {
                    Some(p) => p.start(),
                    None => start(item.request.clone()),
                };
                item.state = match started {
                    Ok(job) => State::Running(Box::new(Running {
                        job,
                        cancelling: false,
                        samples: VecDeque::new(),
                    })),
                    Err(e) => State::Refused(e.to_string()),
                };
                if matches!(item.state, State::Running(_)) {
                    return;
                }
            }
        }
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::Remove(i) => match self.queue.remove(i).state {
                State::Interrupted(p) | State::Waiting(Some(p)) => p.discard(),
                State::Ended(e) => {
                    if let Some(p) = e.pending {
                        p.discard();
                    }
                }
                _ => {}
            },
            Action::Answer(i, conflict) => {
                let item = &mut self.queue[i];
                item.request.options.conflict = conflict;
                item.state = State::Waiting(None);
            }
            Action::Continue(i) => {
                let item = &mut self.queue[i];
                let previous = match &item.state {
                    State::Interrupted(p) => Some(p.clone()),
                    State::Ended(e) => e.pending.clone(),
                    _ => None,
                };
                item.state = State::Waiting(previous);
            }
        }
    }

    fn header(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        ui.horizontal(|ui| {
            label(ui, "Copyra", semibold(16.0), p.text);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (glyph, name) = if self.settings.dark {
                    (glyph::SUN, "Chuyển sang nền sáng")
                } else {
                    (glyph::MOON, "Chuyển sang nền tối")
                };
                if icon_button(ui, glyph, 13.0, name).clicked() {
                    self.settings.dark = !self.settings.dark;
                }
                if self.view == View::Setup && !self.queue.is_empty() {
                    let text = match self.running() {
                        Some(run) => {
                            let percent = (run.job.progress().fraction() * 100.0) as u32;
                            format!("Đang copy {percent}%")
                        }
                        None => "Xem hàng đợi".into(),
                    };
                    if button(ui, &text).clicked() {
                        self.view = View::Queue;
                    }
                }
            });
        });
    }

    fn setup(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let hovering = ui.input(|i| !i.raw.hovered_files.is_empty());

        // Everything under the source card has a fixed height; the card takes the rest.
        let below = 208.0 + if self.error.is_some() { 38.0 } else { 0.0 };
        let height = (ui.available_height() - below).max(110.0);
        card(ui, hovering, |ui| {
            ui.set_height(height - 2.0 * f32::from(CARD_MARGIN));
            if self.sources.is_empty() {
                self.drop_zone(ui);
            } else {
                self.source_list(ui);
            }
        });

        ui.add_space(2.0);
        label(ui, "Thư mục đích", semibold(12.0), p.text);
        let size = vec2(ui.available_width(), CONTROL_HEIGHT);
        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
            if button(ui, "Chọn…").clicked()
                && let Some(dir) = rfd::FileDialog::new().pick_folder()
            {
                self.dest = dir.to_string_lossy().into_owned();
                self.error = None;
            }
            text_field(ui, &mut self.dest, "Dán đường dẫn hoặc bấm Chọn");
        });

        ui.add_space(2.0);
        label(ui, "Khi file đã có ở đích", semibold(12.0), p.text);
        segmented(ui, &mut self.settings.conflict, &CHOICES);
        let text = "Kiểm tra lại từng file sau khi copy (chậm hơn)";
        checkbox(ui, &mut self.settings.verify, text)
            .on_hover_text("Đọc lại file từ ổ đĩa và so hash BLAKE3 với file gốc");
        let mut ctrl_v = self.ctrl_v;
        let text = "Dùng Copyra khi bấm Ctrl+V trong Explorer";
        checkbox(ui, &mut ctrl_v, text)
            .on_hover_text("Copyra chạy nền cùng Windows. Ctrl+X vẫn do Explorer xử lý");
        if ctrl_v != self.ctrl_v {
            if let Err(e) = agent::set_enabled(ctrl_v) {
                self.error = Some(format!("Không đổi được cách xử lý Ctrl+V: {e}"));
            }
            self.ctrl_v = agent::enabled();
        }

        if let Some(error) = &self.error {
            paragraph(ui, error, p.danger);
        }
        ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
            let ready = !self.sources.is_empty() && !self.dest.trim().is_empty();
            let text = if self.running().is_some() {
                "Thêm vào hàng đợi"
            } else {
                "Bắt đầu copy"
            };
            if primary(ui, ready, text).clicked() {
                self.submit();
            }
        });
    }

    fn pick(&mut self, ui: &mut Ui) {
        if button(ui, "Thêm file").clicked()
            && let Some(files) = rfd::FileDialog::new().pick_files()
        {
            self.add(files);
        }
        if button(ui, "Thêm thư mục").clicked()
            && let Some(dirs) = rfd::FileDialog::new().pick_folders()
        {
            self.add(dirs);
        }
    }

    fn drop_zone(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        ui.vertical_centered(|ui| {
            ui.add_space(((ui.available_height() - 92.0) / 2.0).max(0.0));
            label(ui, glyph::DOWNLOAD, icon(22.0), p.accent);
            let text = "Kéo thả file hoặc thư mục vào đây";
            label(ui, text, semibold(13.0), p.text);
            ui.add_space(4.0);
            let rect = ui.allocate_space(vec2(173.0, CONTROL_HEIGHT)).1;
            let row = Layout::left_to_right(Align::Center);
            ui.scope_builder(UiBuilder::new().max_rect(rect).layout(row), |ui| {
                self.pick(ui)
            });
        });
    }

    fn source_list(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        ui.horizontal(|ui| {
            self.pick(ui);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "Xóa danh sách").clicked() {
                    self.sources.clear();
                }
            });
        });
        ui.add_space(2.0);
        let mut removed = None;
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for (i, source) in self.sources.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.set_height(32.0);
                    let glyph = if source.is_dir {
                        glyph::FOLDER
                    } else {
                        glyph::FILE
                    };
                    label(ui, glyph, icon(14.0), p.muted);
                    ui.add_space(2.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(8.0);
                        if icon_button(ui, glyph::CLOSE, 9.0, "Bỏ khỏi danh sách").clicked() {
                            removed = Some(i);
                        }
                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            let path = &source.path;
                            label(ui, name(path), regular(12.5), p.text);
                            let parent = path.parent().unwrap_or(Path::new(""));
                            label(ui, parent.to_string_lossy(), regular(11.0), p.muted);
                        });
                    });
                });
            }
        });
        if let Some(i) = removed {
            self.sources.remove(i);
        }
    }

    fn show_queue(&mut self, ui: &mut Ui) {
        let mut action = None;
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            if primary(ui, true, "Copy thêm").clicked() {
                self.view = View::Setup;
            }
            ui.add_space(2.0);
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    for (i, item) in self.queue.iter_mut().enumerate() {
                        ui.push_id(i, |ui| {
                            card(ui, false, |ui| action = item.show(ui, i).or(action.take()));
                        });
                    }
                });
            });
        });
        if let Some(action) = action {
            self.act(action);
            if self.queue.is_empty() {
                self.view = View::Setup;
            }
        }
    }

    fn close_question(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        card(ui, true, |ui| {
            let text = "Vẫn còn việc chưa copy xong. Thoát luôn?";
            label(ui, text, semibold(13.0), p.text);
            let text = match self.waiting() {
                0 => "Lần mở sau có thể chạy tiếp phần còn lại.".into(),
                n => format!(
                    "Lần mở sau có thể chạy tiếp việc đang copy, còn {n} việc đang chờ sẽ mất."
                ),
            };
            paragraph(ui, text, p.muted);
            ui.horizontal(|ui| {
                if button(ui, "Ở lại").clicked() {
                    self.asking_to_close = false;
                }
                if button(ui, "Thoát").clicked() {
                    self.closing = true;
                    ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                }
            });
        });
    }
}

fn name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

impl Item {
    fn title(&self) -> String {
        let sources = &self.request.sources;
        let first = sources.first().map(|p| name(p)).unwrap_or_default();
        match sources.len() {
            0 | 1 => first,
            n => format!("{first} và {} mục khác", n - 1),
        }
    }

    fn show(&mut self, ui: &mut Ui, i: usize) -> Option<Action> {
        let p = palette(ui);
        let mut action = None;
        let title = self.title();
        let dest = &self.request.dest;
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                match &mut self.state {
                    State::Running(run) => run.buttons(ui),
                    state => {
                        if icon_button(ui, glyph::CLOSE, 9.0, "Bỏ khỏi hàng đợi").clicked()
                        {
                            action = Some(Action::Remove(i));
                        }
                        let again = match state {
                            State::Interrupted(_) => Some("Chạy tiếp"),
                            State::Ended(e) if e.pending.is_some() => Some("Làm tiếp"),
                            State::Refused(_) => Some("Thử lại"),
                            _ => None,
                        };
                        if let Some(text) = again
                            && button(ui, text).clicked()
                        {
                            action = Some(Action::Continue(i));
                        }
                        if matches!(state, State::Ended(_)) && button(ui, "Mở").clicked() {
                            // Explorer needs no waiting, and its exit code means nothing.
                            let _ = std::process::Command::new("explorer").arg(dest).spawn();
                        }
                    }
                }
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    label(ui, title, semibold(13.0), p.text);
                    label(
                        ui,
                        format!("Vào {}", dest.display()),
                        regular(11.0),
                        p.muted,
                    );
                });
            });
        });
        match &mut self.state {
            State::Asking(names) => {
                paragraph(
                    ui,
                    format!("Ở đích đã có {names}. File trùng tên thì:"),
                    p.text,
                );
                ui.horizontal(|ui| {
                    for (conflict, text) in CHOICES {
                        if button(ui, text).clicked() {
                            action = Some(Action::Answer(i, conflict));
                        }
                    }
                });
            }
            State::Waiting(_) => {
                label(ui, "Đang chờ", regular(12.0), p.muted);
            }
            State::Interrupted(_) => {
                let text = "Lần copy này bị ngắt giữa chừng.";
                paragraph(ui, text, p.text);
            }
            State::Refused(error) => {
                paragraph(ui, error.as_str(), p.danger);
            }
            State::Running(run) => run.show(ui),
            State::Ended(ended) => ended.show(ui),
        }
        action
    }
}

impl Running {
    fn buttons(&mut self, ui: &mut Ui) {
        if self.cancelling {
            return;
        }
        if button(ui, "Dừng").clicked() {
            self.job.cancel();
            self.cancelling = true;
        }
        let paused = self.job.progress().paused;
        let text = if paused {
            "Tiếp tục"
        } else {
            "Tạm dừng"
        };
        if button(ui, text).clicked() {
            self.job.set_paused(!paused);
            self.samples.clear();
        }
    }

    /// Bytes copied and work done per second over the last few seconds.
    fn speed(&mut self, p: &Progress) -> (f64, f64) {
        let now = Instant::now();
        let (work, _) = p.work();
        self.samples.push_back((now, p.copied_bytes, work));
        while self.samples.len() > 2 && now - self.samples[0].0 > Duration::from_secs(3) {
            self.samples.pop_front();
        }
        let (then, bytes, before) = self.samples[0];
        let per_second =
            |a: u64, b: u64| a.saturating_sub(b) as f64 / (now - then).as_secs_f64().max(0.05);
        (per_second(p.copied_bytes, bytes), per_second(work, before))
    }

    fn show(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let progress = &self.job.progress();
        let (speed, work_speed) = if progress.paused {
            (0.0, 0.0)
        } else {
            self.speed(progress)
        };
        let (done, total) = progress.work();
        let remaining = if self.cancelling {
            "Đang dừng…".into()
        } else if progress.paused {
            "Đang tạm dừng".into()
        } else if !progress.scan_done {
            "Đang quét…".into()
        } else if work_speed < 1.0 {
            "Đang tính…".into()
        } else {
            let left = total.saturating_sub(done) as f64 / work_speed;
            human::duration(Duration::from_secs_f64(left.min(1e9)))
        };
        // Until the scan ends the total is unknown, and so is the percentage.
        let known = progress.scan_done;
        let fraction = if known { progress.fraction() } else { 0.0 };
        let color = if progress.paused { p.muted } else { p.accent };
        progress_bar(ui, fraction, color);
        ui.columns(4, |c| {
            let percent = if known {
                format!("{}%", (fraction * 100.0) as u32)
            } else {
                "…".into()
            };
            stat(&mut c[0], "Tiến độ", &percent);
            let speed = format!("{}/s", human::bytes(speed as u64));
            stat(&mut c[1], "Tốc độ", &speed);
            stat(&mut c[2], "Còn lại", &remaining);
            let files = progress.copied_files + progress.skipped_files;
            stat(&mut c[3], "File", &human::count(files));
        });
        let bytes = human::bytes(progress.copied_bytes);
        let total = human::bytes(progress.total_bytes);
        let files = human::count(progress.total_files);
        let mut line = format!("{bytes} trong {total}, tổng {files} file");
        if progress.retrying > 0 {
            let n = human::count(progress.retrying);
            line += &format!(". {n} file đang bận, sẽ thử lại");
        }
        label(ui, line, regular(11.0), p.muted);
        if progress.failed > 0 {
            let text = format!("{} lỗi", human::count(progress.failed));
            label(ui, text, regular(12.0), p.danger);
        }
    }
}

impl Ended {
    fn show(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let r = &self.progress;
        let (title, color) = if r.cancelled {
            ("Đã dừng giữa chừng", p.danger)
        } else if r.failed > 0 {
            ("Copy xong, nhưng có lỗi", p.danger)
        } else {
            ("Đã copy xong", p.accent)
        };
        label(ui, title, semibold(12.0), color);
        let rate = r.copied_bytes as f64 / r.elapsed.as_secs_f64().max(0.001);
        let mut line = format!(
            "{} file, {} trong {} ({}/s)",
            human::count(r.copied_files),
            human::bytes(r.copied_bytes),
            human::duration(r.elapsed),
            human::bytes(rate as u64)
        );
        if r.verify && !r.cancelled {
            line += ", đã kiểm tra hash";
        }
        for (n, what) in [
            (r.skipped_files, "file bỏ qua vì đã có"),
            (r.skipped_links, "liên kết không copy"),
        ] {
            if n > 0 {
                line += &format!(", {} {what}", human::count(n));
            }
        }
        paragraph(ui, line, p.muted);
        if self.failures.is_empty() {
            return;
        }
        let text = if self.show_failures {
            "Ẩn lỗi".into()
        } else {
            format!("Xem {} lỗi", human::count(self.failures.len() as u64))
        };
        if button(ui, &text).clicked() {
            self.show_failures = !self.show_failures;
        }
        if self.show_failures {
            ScrollArea::vertical()
                .max_height(150.0)
                .auto_shrink([false, true])
                .show_rows(ui, 30.0, self.failures.len(), |ui, rows| {
                    for f in &self.failures[rows] {
                        ui.vertical(|ui| {
                            ui.set_height(30.0);
                            ui.spacing_mut().item_spacing.y = 0.0;
                            label(ui, &f.path, regular(12.0), p.text).on_hover_text(&f.path);
                            label(ui, &f.message, regular(11.0), p.danger)
                                .on_hover_text(&f.message);
                        });
                    }
                });
        }
    }
}

impl eframe::App for Copyra {
    fn logic(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        while let Ok(message) = self.messages.try_recv() {
            self.receive(message);
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
        self.advance();
        let busy = self.running().is_some();
        if busy {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            if busy && !self.closing {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.asking_to_close = true;
            } else if !self.leave() {
                self.closing = false;
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                ctx.request_repaint();
            }
        } else if self.passing && self.view == View::Queue && self.all_well() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        self.asking_to_close &= busy;
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let dropped = ui.input(|i| i.raw.dropped_files.clone());
        if !dropped.is_empty() {
            self.add(dropped.into_iter().map(|f| f.path().to_owned()));
            self.view = View::Setup;
        }
        let before = self.settings.clone();
        let p = palette(ui);
        let frame = Frame::new().fill(p.window).inner_margin(Margin::same(12));
        CentralPanel::default().frame(frame).show(ui, |ui| {
            self.header(ui);
            if self.asking_to_close {
                self.close_question(ui);
            }
            match self.view {
                View::Setup => self.setup(ui),
                View::Queue => self.show_queue(ui),
            }
        });
        if self.settings != before {
            self.settings.save();
            if self.settings.dark != before.dark {
                let theme = if self.settings.dark {
                    Theme::Dark
                } else {
                    Theme::Light
                };
                ui.ctx().set_theme(theme);
            }
        }
    }
}
