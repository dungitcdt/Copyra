use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::thread::sleep;
use std::time::{Duration, Instant};

use copyra_core::{
    Conflict, Failure, Job, Options, Pending, Progress, Request, default_dir, human, pending, start,
};
use eframe::egui::text::LayoutJob;
use eframe::egui::{
    Align, Align2, CentralPanel, Color32, Context, Frame, Label, Layout, Margin, Rect, ScrollArea,
    Sense, Theme, Ui, UiBuilder, ViewportCommand, vec2,
};

use crate::agent;
use crate::instance::Closed;
use crate::settings::Settings;
use crate::theme::{body, glyph, palette, semibold};
use crate::widgets::{
    arrow, badge, button, card, checkbox, icon_button, label, paragraph, primary, progress_bar,
    segmented, small_icon_button,
};
use crate::window::{Window, free_space};

const MARGIN: f32 = 10.0;
const TITLE_HEIGHT: f32 = 20.0;
const CARD_HEIGHT: f32 = 67.0;
const CARD_GAP: f32 = 6.0;
const ROW_HEIGHT: f32 = 22.0;
pub const WIDTH: f32 = 430.0;
/// Title, a row of cards, the progress bar, and a note with buttons.
pub const HEIGHT: f32 =
    2.0 * MARGIN + TITLE_HEIGHT + CARD_HEIGHT + PROGRESS_HEIGHT + FOOTER_HEIGHT + 25.0;
const PROGRESS_HEIGHT: f32 = 3.0;
const FOOTER_HEIGHT: f32 = 26.0;

/// What another start of the app asks for.
#[derive(Debug, PartialEq)]
pub enum Message {
    /// Copy these into the folder right away.
    Paste(Vec<PathBuf>, PathBuf),
    /// Asked to paste, but there was nothing to paste.
    EmptyClipboard,
    /// Only come to the front.
    Show,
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
    /// Whether the first source is a folder.
    is_dir: bool,
    /// Free space at the destination, and when it was looked up.
    free: Option<(Instant, Option<u64>)>,
}

/// What a click asks for, carried out once painting is over.
enum Action {
    Remove(usize),
    Continue(usize),
    Answer(usize, Conflict),
}

pub struct Copyra {
    queue: Vec<Item>,
    settings: Settings,
    settings_open: bool,
    /// Something to say while there is nothing to copy.
    notice: Option<String>,
    messages: Receiver<Message>,
    closed: Closed,
    /// Opened only to paste: closes by itself once all went well.
    passing: bool,
    /// Whether Ctrl+V in Explorer goes to Copyra.
    ctrl_v: bool,
    asking_to_close: bool,
    closing: bool,
    pub window: Option<Window>,
    height: f32,
}

impl Copyra {
    pub fn new(settings: Settings, messages: Receiver<Message>, closed: Closed) -> Self {
        let left_over = default_dir().map_or(Vec::new(), |dir| pending(&dir));
        let queue = left_over
            .into_iter()
            .map(|p| Item::new(p.request.clone(), State::Interrupted(p)))
            .collect();
        Self {
            queue,
            settings,
            settings_open: false,
            notice: None,
            messages,
            closed,
            passing: false,
            ctrl_v: agent::enabled(),
            asking_to_close: false,
            closing: false,
            window: None,
            height: HEIGHT,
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
        let well = |i: &Item| i.is_clean() || matches!(i.state, State::Interrupted(_));
        self.queue.iter().all(well)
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
        self.notice = None;
        match message {
            Message::Paste(sources, dest) => {
                self.settings_open = false;
                self.paste(sources, dest);
            }
            Message::EmptyClipboard => {
                let text = "Clipboard chưa có file nào. Hãy chọn file trong Explorer rồi bấm Ctrl+C trước.";
                self.notice = Some(text.into());
            }
            Message::Show => {}
        }
    }

    fn paste(&mut self, sources: Vec<PathBuf>, dest: PathBuf) {
        let there: Vec<_> = sources
            .iter()
            .filter_map(|s| Some((s, dest.join(s.file_name()?))))
            .filter(|(s, to)| *s != to && to.symlink_metadata().is_ok())
            .map(|(s, _)| format!("\"{}\"", name(s)))
            .collect();
        let state = match &there[..] {
            [] => State::Waiting(None),
            [one] => State::Asking(one.clone()),
            [first, others @ ..] => State::Asking(format!("{first} và {} mục khác", others.len())),
        };
        let options = Options {
            verify: self.settings.verify,
            journal: default_dir(),
            ..Default::default()
        };
        let request = Request {
            sources,
            dest,
            options,
        };
        self.queue.push(Item::new(request, state));
    }

    fn running(&self) -> Option<&Running> {
        self.queue.iter().find_map(|i| match &i.state {
            State::Running(r) => Some(&**r),
            _ => None,
        })
    }

    fn waiting(&self) -> usize {
        let waits = |i: &&Item| matches!(i.state, State::Waiting(_) | State::Asking(_));
        self.queue.iter().filter(waits).count()
    }

    /// The item shown in full: first what needs an answer, then what is
    /// happening, then what went wrong.
    fn main_item(&self) -> Option<usize> {
        let rank = |i: &usize| match &self.queue[*i].state {
            State::Asking(_) => 0,
            State::Running(_) => 1,
            State::Waiting(_) => 3,
            _ => 2,
        };
        (0..self.queue.len()).min_by_key(rank)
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
                item.free = None;
                item.state = State::Ended(Box::new(Ended {
                    failures: run.job.failures(),
                    pending: run.job.pending(),
                    progress,
                }));
            }
        }
        // Of what went well, only the latest is worth showing, and only alone.
        while self.queue.len() > 1
            && let Some(i) = self.queue.iter().position(Item::is_clean)
        {
            self.queue.remove(i);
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

    /// Replaces the title bar of Windows: drags the window, and holds its buttons.
    fn title_bar(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let size = vec2(ui.available_width(), TITLE_HEIGHT);
        let (rect, drag) = ui.allocate_exact_size(size, Sense::drag());
        if drag.drag_started() {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
        let row = Layout::right_to_left(Align::Center);
        ui.scope_builder(UiBuilder::new().max_rect(rect).layout(row), |ui| {
            if icon_button(ui, glyph::CLOSE, false, "Đóng").clicked() {
                ui.ctx().send_viewport_cmd(ViewportCommand::Close);
            }
            if icon_button(ui, glyph::MINIMIZE, false, "Thu nhỏ").clicked() {
                ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
            }
            let open = self.settings_open;
            if icon_button(ui, glyph::SETTINGS, open, "Cài đặt").clicked() {
                self.settings_open = !open;
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add_space(4.0);
                label(ui, "COPYRA", semibold(11.0), p.accent);
            });
        });
    }

    fn show_settings(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        card(ui, false, None, |ui| {
            let mut ctrl_v = self.ctrl_v;
            checkbox(
                ui,
                &mut ctrl_v,
                "Dùng Copyra khi bấm Ctrl+V trong Explorer, Glint",
            )
            .on_hover_text("Copyra chạy nền cùng Windows. Ctrl+X vẫn do Explorer hoặc Glint xử lý");
            if ctrl_v != self.ctrl_v {
                self.set_ctrl_v(ctrl_v);
            }
            checkbox(
                ui,
                &mut self.settings.verify,
                "Kiểm tra lại sau khi copy (chậm hơn)",
            )
            .on_hover_text("Đọc lại file từ ổ đĩa và so hash BLAKE3 với file gốc");
            ui.add_space(6.0);
            let themes = [(true, "Nền tối"), (false, "Nền sáng")];
            segmented(ui, &mut self.settings.dark, &themes);
            if let Some(notice) = &self.notice {
                paragraph(ui, notice, p.danger);
            }
        });
    }

    fn set_ctrl_v(&mut self, on: bool) {
        self.notice = agent::set_enabled(on)
            .err()
            .map(|e| format!("Không đổi được cách xử lý Ctrl+V: {e}"));
        self.ctrl_v = agent::enabled();
    }

    /// Nothing to copy: says how to begin.
    fn show_idle(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        card(ui, false, Some(CARD_HEIGHT), |ui| {
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                label(ui, "Ctrl+C, Ctrl+V", body(17.0), p.text);
                let text = "Copy và dán trong Explorer như bình thường";
                label(ui, text, body(9.5), p.muted);
            });
        });
        ui.add_space(PROGRESS_HEIGHT + 6.0);
        let (note, color) = match &self.notice {
            Some(notice) => (notice.clone(), p.danger),
            None if self.ctrl_v => ("Copyra đang chạy nền".into(), p.muted),
            None => ("Copyra chưa được bật cho Ctrl+V".into(), p.muted),
        };
        let mut turn_on = false;
        footer(ui, &note, color, |ui| {
            turn_on = !self.ctrl_v && primary(ui, true, "Bật Ctrl+V").clicked();
        });
        if turn_on {
            self.set_ctrl_v(true);
        }
    }

    fn show_queue(&mut self, ui: &mut Ui, main: usize) {
        let p = palette(ui);
        let mut action = None;
        let view = self.queue[main].view();
        self.queue[main].show_cards(ui, &view, main, &mut action);
        let color = if view.paused { p.muted } else { p.accent };
        ui.add_space(2.0);
        progress_bar(ui, view.fraction, color);

        if self.asking_to_close {
            let note = match self.waiting() {
                0 => "Chưa copy xong. Lần sau mở lại có thể chạy tiếp.".into(),
                n => format!("Chưa copy xong. Thoát thì {n} việc đang chờ sẽ mất."),
            };
            footer(ui, &note, p.text, |ui| self.close_buttons(ui));
        } else {
            let color = if view.bad {
                p.danger
            } else if view.good {
                p.good
            } else {
                p.muted
            };
            let moving = matches!(self.queue[main].state, State::Running(_) | State::Ended(_));
            let note = if moving {
                format!("{}. {}", view.status, view.note)
            } else {
                view.note.clone()
            };
            footer(ui, &note, color, |ui| {
                self.queue[main].buttons(ui, main, &mut action);
            });
        }

        if self.queue.len() > 1 {
            ScrollArea::vertical()
                .auto_shrink(false)
                .min_scrolled_height(0.0)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for i in (0..self.queue.len()).filter(|i| *i != main) {
                        ui.push_id(i, |ui| self.queue[i].show_row(ui, i, &mut action));
                    }
                });
        }
        if let Some(action) = action {
            self.act(action);
        }
    }

    fn close_buttons(&mut self, ui: &mut Ui) {
        if primary(ui, true, "Ở lại").clicked() {
            self.asking_to_close = false;
        }
        if button(ui, "Thoát").clicked() {
            self.closing = true;
            ui.ctx().send_viewport_cmd(ViewportCommand::Close);
        }
    }

    /// Makes room for the list of other items.
    fn fit(&mut self, ctx: &Context) {
        let others = self.queue.len().saturating_sub(1).min(4) as f32;
        let height = HEIGHT + others * ROW_HEIGHT + if others > 0.0 { 6.0 } else { 0.0 };
        if height != self.height {
            self.height = height;
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(WIDTH, height)));
        }
    }
}

/// The last line: a note on the left, buttons from the right.
fn footer(ui: &mut Ui, note: &str, color: Color32, buttons: impl FnOnce(&mut Ui)) {
    let size = vec2(ui.available_width(), FOOTER_HEIGHT);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
        buttons(ui);
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.add_space(2.0);
            let mut job = LayoutJob::simple(note.into(), body(9.5), color, ui.available_width());
            job.wrap.max_rows = 2;
            ui.add(Label::new(job).wrap()).on_hover_text(note);
        });
    });
}

fn name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

/// What the two cards say about an item.
struct View {
    status: &'static str,
    good: bool,
    fraction: f32,
    /// Dims the figures of something that is not moving.
    active: bool,
    paused: bool,
    percent: String,
    time: (&'static str, String),
    speed: String,
    note: String,
    bad: bool,
}

impl Default for View {
    fn default() -> Self {
        Self {
            status: "",
            good: false,
            fraction: 0.0,
            active: false,
            paused: false,
            percent: "0%".into(),
            time: ("Còn lại", "…".into()),
            speed: "0 MB/s".into(),
            note: String::new(),
            bad: false,
        }
    }
}

impl Item {
    fn new(request: Request, state: State) -> Self {
        Self {
            is_dir: request.sources.first().is_some_and(|s| s.is_dir()),
            request,
            state,
            free: None,
        }
    }

    /// Whether it ended with nothing to tell.
    fn is_clean(&self) -> bool {
        matches!(&self.state, State::Ended(e)
            if !e.progress.cancelled && e.progress.failed == 0 && e.progress.skipped_links == 0)
    }

    fn title(&self) -> String {
        let sources = &self.request.sources;
        let first = sources.first().map(|p| name(p)).unwrap_or_default();
        match sources.len() {
            0 | 1 => first,
            n => format!("{first} +{}", n - 1),
        }
    }

    fn free_space(&mut self) -> String {
        let now = Instant::now();
        let old = |t: Instant| now - t > Duration::from_secs(2);
        if self.free.is_none_or(|(t, _)| old(t)) {
            self.free = Some((now, free_space(&self.request.dest)));
        }
        let free = self.free.and_then(|(_, free)| free);
        free.map_or("…".into(), human::bytes)
    }

    fn view(&mut self) -> View {
        match &mut self.state {
            State::Asking(names) => View {
                status: "Trùng tên",
                note: format!("Ở đích đã có {names}. Các file trùng tên thì sao?"),
                ..Default::default()
            },
            State::Waiting(_) => View {
                status: "Đang chờ",
                ..Default::default()
            },
            State::Interrupted(_) => View {
                status: "Bị ngắt",
                note: "Lần copy này bị ngắt giữa chừng, có thể chạy tiếp.".into(),
                ..Default::default()
            },
            State::Refused(_) => View {
                status: "Không copy được",
                note: "Không copy được".into(),
                bad: true,
                ..Default::default()
            },
            State::Running(run) => run.view(),
            State::Ended(ended) => ended.view(),
        }
    }

    fn show_cards(&mut self, ui: &mut Ui, view: &View, i: usize, action: &mut Option<Action>) {
        let p = palette(ui);
        let running = matches!(self.state, State::Running(_));
        let strong = if view.active { p.text } else { p.dim };
        let free = self.free_space();
        let area = ui.available_rect_before_wrap();
        let width = (area.width() - CARD_GAP) / 2.0;
        let size = vec2(width, CARD_HEIGHT);
        let left = Rect::from_min_size(area.min, size);
        let right = left.translate(vec2(width + CARD_GAP, 0.0));
        ui.allocate_rect(left.union(right), Sense::hover());

        ui.scope_builder(UiBuilder::new().max_rect(left), |ui| {
            card(ui, running && !view.paused, Some(CARD_HEIGHT), |ui| {
                let glyph = if self.is_dir {
                    glyph::FOLDER
                } else {
                    glyph::FILE
                };
                let hint = self.request.sources.first();
                let hint = hint.map(|s| s.display().to_string()).unwrap_or_default();
                let look = (glyph, p.primary, p.on_primary);
                heading(ui, look, &self.title(), &hint, |ui| {
                    if !running && small_icon_button(ui, glyph::CLOSE, "Bỏ việc này").clicked()
                    {
                        *action = Some(Action::Remove(i));
                    }
                });
                figures(ui, &view.percent, strong, view.time.0, &view.time.1);
            });
        });
        ui.scope_builder(UiBuilder::new().max_rect(right), |ui| {
            card(ui, false, Some(CARD_HEIGHT), |ui| match &self.state {
                State::Ended(e) if !e.failures.is_empty() => show_failures(ui, &e.failures),
                State::Refused(error) => {
                    ScrollArea::vertical()
                        .auto_shrink(false)
                        .min_scrolled_height(0.0)
                        .show(ui, |ui| paragraph(ui, error, p.danger));
                }
                _ => {
                    let dest = &self.request.dest;
                    let look = (glyph::FOLDER, p.badge, p.on_badge);
                    heading(ui, look, &name(dest), &dest.display().to_string(), |_| {});
                    figures(ui, &view.speed, strong, "Còn trống", &free);
                }
            });
        });
        arrow(ui, left.right_center() + vec2(CARD_GAP / 2.0, 0.0));
    }

    /// One line for an item other than the main one.
    fn show_row(&mut self, ui: &mut Ui, i: usize, action: &mut Option<Action>) {
        let p = palette(ui);
        let view = self.view();
        let status = match &self.state {
            State::Running(_) => view.percent,
            _ => view.status.to_owned(),
        };
        let size = vec2(ui.available_width(), ROW_HEIGHT);
        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
            if matches!(self.state, State::Running(_)) {
                ui.add_space(22.0);
            } else if small_icon_button(ui, glyph::CLOSE, "Bỏ việc này").clicked() {
                *action = Some(Action::Remove(i));
            }
            label(ui, status, body(9.5), p.muted);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add_space(8.0);
                label(ui, self.title(), body(10.0), p.text);
            });
        });
    }

    fn buttons(&mut self, ui: &mut Ui, i: usize, action: &mut Option<Action>) {
        let dest = self.request.dest.clone();
        // Explorer needs no waiting, and its exit code means nothing.
        let open = || {
            let _ = std::process::Command::new("explorer").arg(&dest).spawn();
        };
        match &mut self.state {
            State::Asking(_) => {
                let (newer, all) = ("Chép nếu mới hơn", "Ghi đè");

                if primary(ui, true, "Bỏ qua").clicked() {
                    *action = Some(Action::Answer(i, Conflict::Skip));
                }
                if button(ui, newer).clicked() {
                    *action = Some(Action::Answer(i, Conflict::Newer));
                }
                if button(ui, all).clicked() {
                    *action = Some(Action::Answer(i, Conflict::Overwrite));
                }
            }
            State::Running(run) if run.cancelling => {
                primary(ui, false, "Đang dừng…");
            }
            State::Running(run) => {
                let paused = run.job.progress().paused;
                let text = if paused {
                    "Tiếp tục"
                } else {
                    "Tạm dừng"
                };
                if primary(ui, true, text).clicked() {
                    run.job.set_paused(!paused);
                    run.samples.clear();
                }
                if button(ui, "Dừng").clicked() {
                    run.job.cancel();
                    run.cancelling = true;
                }
            }
            State::Ended(e) if e.pending.is_none() => {
                if primary(ui, true, "Mở thư mục").clicked() {
                    open();
                }
            }
            State::Waiting(_) => {
                primary(ui, false, "Đang chờ");
            }
            state => {
                let text = match state {
                    State::Refused(_) => "Thử lại",
                    State::Ended(e) if !e.progress.cancelled => "Thử lại",
                    _ => "Chạy tiếp",
                };

                if primary(ui, true, text).clicked() {
                    *action = Some(Action::Continue(i));
                }
                if button(ui, "Mở thư mục").clicked() {
                    open();
                }
            }
        }
    }
}

/// The first line of a card: a round badge, a name, and something on the right.
fn heading(
    ui: &mut Ui,
    (glyph, fill, color): (&str, Color32, Color32),
    title: &str,
    hint: &str,
    right: impl FnOnce(&mut Ui),
) {
    let p = palette(ui);
    let size = vec2(ui.available_width(), 18.0);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
        right(ui);
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            badge(ui, glyph, fill, color);
            label(ui, title, body(11.0), p.text).on_hover_text(hint);
        });
    });
}

/// A large figure on the left, and a small one with its name on the right.
fn figures(ui: &mut Ui, big: &str, color: Color32, name: &str, value: &str) {
    let p = palette(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 23.0), Sense::hover());
    let paint = ui.painter();
    let (left, right) = (rect.left_bottom(), rect.right_bottom());
    paint.text(
        left + vec2(0.0, 2.0),
        Align2::LEFT_BOTTOM,
        big,
        body(17.0),
        color,
    );
    paint.text(
        right - vec2(0.0, 12.0),
        Align2::RIGHT_BOTTOM,
        name,
        body(9.5),
        p.muted,
    );
    paint.text(right, Align2::RIGHT_BOTTOM, value, body(10.0), p.text);
}

fn show_failures(ui: &mut Ui, failures: &[Failure]) {
    let p = palette(ui);
    ScrollArea::vertical()
        .auto_shrink(false)
        .min_scrolled_height(0.0)
        .show_rows(ui, 24.0, failures.len(), |ui, rows| {
            for f in &failures[rows] {
                ui.vertical(|ui| {
                    ui.set_height(24.0);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    label(ui, &f.path, body(9.5), p.text).on_hover_text(&f.path);
                    label(ui, &f.message, body(9.5), p.danger).on_hover_text(&f.message);
                });
            }
        });
}

impl Running {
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

    fn view(&mut self) -> View {
        let progress = &self.job.progress();
        let (speed, work_speed) = if progress.paused {
            (0.0, 0.0)
        } else {
            self.speed(progress)
        };
        let (done, total) = progress.work();
        // Until the scan ends the total is unknown, and so is the percentage.
        let known = progress.scan_done;
        let remaining = if known && work_speed >= 1.0 {
            let left = total.saturating_sub(done) as f64 / work_speed;
            human::duration(Duration::from_secs_f64(left.min(1e9)))
        } else {
            "…".into()
        };
        let fraction = if known { progress.fraction() } else { 0.0 };
        // Once all is copied, only reading back is left.
        let settled = progress.copied_bytes + progress.skipped_bytes + progress.failed_bytes;
        let checking = known && progress.verify && settled >= progress.total_bytes;
        let speed = if checking { work_speed } else { speed };
        let mut note = format!(
            "{} trong {}, {} file",
            human::bytes(progress.copied_bytes),
            human::bytes(progress.total_bytes),
            human::count(progress.total_files)
        );
        if progress.failed > 0 {
            note += &format!(", {} lỗi", human::count(progress.failed));
        }
        if progress.retrying > 0 {
            let n = human::count(progress.retrying);
            note += &format!(". {n} file đang bận, sẽ thử lại");
        }
        View {
            status: match (self.cancelling, progress.paused) {
                (true, _) => "Đang dừng",
                (_, true) => "Tạm dừng",
                _ if !known => "Đang quét",
                _ if checking => "Đang kiểm tra",
                _ => "Đang copy",
            },
            fraction,
            active: !progress.paused,
            paused: progress.paused,
            percent: if known {
                format!("{}%", (fraction * 100.0) as u32)
            } else {
                "…".into()
            },
            time: ("Còn lại", remaining),
            speed: format!("{}/s", human::bytes(speed as u64)),
            note,
            bad: progress.failed > 0,
            ..Default::default()
        }
    }
}

impl Ended {
    fn view(&self) -> View {
        let r = &self.progress;
        let rate = r.copied_bytes as f64 / r.elapsed.as_secs_f64().max(0.001);
        let mut note = format!(
            "{} file, {}",
            human::count(r.copied_files),
            human::bytes(r.copied_bytes)
        );
        if r.verify && !r.cancelled {
            note += ", đã kiểm tra hash";
        }
        for (n, what) in [
            (r.skipped_files, "file bỏ qua vì đã có"),
            (r.skipped_links, "liên kết không copy"),
        ] {
            if n > 0 {
                note += &format!(", {} {what}", human::count(n));
            }
        }
        if r.failed > 0 {
            note += &format!(", {} lỗi", human::count(r.failed));
        }
        View {
            status: match (r.cancelled, r.failed) {
                (true, _) => "Đã dừng",
                (_, 0) => "Đã xong",
                _ => "Xong, có lỗi",
            },
            good: !r.cancelled && r.failed == 0,
            fraction: r.fraction(),
            active: true,
            paused: r.cancelled,
            percent: format!("{}%", (r.fraction() * 100.0) as u32),
            time: ("Thời gian", human::duration(r.elapsed)),
            speed: format!("{}/s", human::bytes(rate as u64)),
            note,
            bad: r.failed > 0,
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
        self.fit(ctx);
        let busy = self.running().is_some();
        if busy {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            if busy && !self.closing {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.asking_to_close = true;
                self.settings_open = false;
            } else if !self.leave() {
                self.closing = false;
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                ctx.request_repaint();
            }
        } else if self.passing && !self.settings_open && self.all_well() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        self.asking_to_close &= busy;
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let before = self.settings.clone();
        let p = palette(ui);
        if let Some(window) = &mut self.window {
            window.set_border(p.border);
        }
        let frame = Frame::new()
            .fill(p.window)
            .inner_margin(Margin::same(MARGIN as i8));
        CentralPanel::default().frame(frame).show(ui, |ui| {
            self.title_bar(ui);
            ui.add_space(2.0);
            match self.main_item() {
                _ if self.settings_open => self.show_settings(ui),
                Some(main) => self.show_queue(ui, main),
                None => self.show_idle(ui),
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
