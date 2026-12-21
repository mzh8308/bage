//! 网易版词汇表弹窗：直接读写网易云端热词（`/api/v1/hot-words`）。
//! 放在独立子模块里，避免 `vocabulary.rs` 超过仓库的 1500 行源码上限（code_shape_tests.rs）。

use std::sync::mpsc::{self, Receiver, TryRecvError};

use rune::{El, TextEdit, Tx, col, edit_access, el, row, text};
use rune_kit::{ControlSize, TextInput};

use super::super::controls::{
    ButtonKind, METRICS, MODAL, ModalWidth, Paint, button, button_enabled, modal_panel,
    modal_sheet, note,
};
use super::super::lists::remove_button;
use super::super::{Modal, Ui};
use crate::desktop::i18n::{tr, tr_fill};
use crate::transcription::engine::netease::{self, HotAction, HotWord};

const ROW_HEIGHT: f32 = 36.0;
const FADES: (f32, f32) = (0.0, 6.0);
const ROWS_HEIGHT: f32 = 8.0 * ROW_HEIGHT + FADES.0 + FADES.1;
const SIDE_ROOM: f32 = 2.0;
const MAX_WORD_CHARS: usize = 64;

struct HotRow {
    word: HotWord,
    draft: TextEdit,
}

struct Status {
    message: String,
    failed: bool,
}

enum ReplyKind {
    List,
    Added(String),
    Renamed(String),
    Removed,
}

struct PendingReply {
    kind: ReplyKind,
    rx: Receiver<Result<Vec<HotWord>, String>>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Filter {
    #[default]
    All,
    Manual,
    Auto,
}

impl Filter {
    fn matches(self, word: &HotWord) -> bool {
        match self {
            Self::All => true,
            Self::Manual => word.manual,
            Self::Auto => !word.manual,
        }
    }
}

/// 网易云端热词弹窗状态（挂在 `VocabularyEditor` 里）。
#[derive(Default)]
pub(super) struct HotEditor {
    rows: Vec<HotRow>,
    filter: Filter,
    add_input: TextEdit,
    /// 行被并发刷新移除时，编辑回调落在这里而不污染其它行。
    detached: TextEdit,
    loaded: bool,
    attempted: bool,
    loading: bool,
    pending: Option<PendingReply>,
    status: Option<Status>,
}

impl HotEditor {
    fn replace(&mut self, words: Vec<HotWord>) {
        self.rows = words
            .into_iter()
            .map(|word| {
                let draft = TextEdit::new(word.word.clone());
                HotRow { word, draft }
            })
            .collect();
        self.loaded = true;
    }

    fn draft_for(&mut self, id: &str) -> &mut TextEdit {
        match self.rows.iter_mut().find(|row| row.word.id == id) {
            Some(row) => &mut row.draft,
            None => {
                self.detached = TextEdit::default();
                &mut self.detached
            }
        }
    }

    fn blur_all(&mut self) {
        self.add_input.focused = false;
        for row in &mut self.rows {
            row.draft.focused = false;
        }
    }
}

/// 通用页 Vocabulary 行右侧摘要。
pub(super) fn summary(ui: &Ui) -> String {
    let hot = &ui.vocabulary.netease;
    if !hot.loaded {
        return tr("NetEase hot words").to_string();
    }
    match hot.rows.len() {
        0 => tr("None").to_string(),
        1 => tr("1 term").to_string(),
        count => tr_fill("{} terms", &count.to_string()),
    }
}

/// 打开弹窗并向云端拉取最新热词列表。
pub(super) fn open(ui: &mut Ui) {
    ui.open_modal(Modal::Vocabulary);
    ui.vocabulary.netease.status = None;
    ui.vocabulary.netease.blur_all();
    ui.vocabulary.netease.attempted = true;
    if !ui.vocabulary.netease.loading {
        start(ui, HotAction::List, ReplyKind::List);
    }
}

pub(super) fn on_close(ui: &mut Ui) {
    ui.vocabulary.netease.status = None;
    ui.vocabulary.netease.blur_all();
}

/// 轮询后台热词请求；窗口首次空闲且已登录时静默拉一次列表以显示摘要数量。
pub(super) fn poll(ui: &mut Ui) -> bool {
    let mut changed = false;
    let finished = match ui.vocabulary.netease.pending.as_ref() {
        Some(pending) => match pending.rx.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("语音服务已停止".to_string())),
        },
        None => None,
    };
    if let Some(outcome) = finished {
        let kind = ui
            .vocabulary
            .netease
            .pending
            .take()
            .expect("pending reply")
            .kind;
        ui.vocabulary.netease.loading = false;
        match outcome {
            Ok(words) => {
                ui.vocabulary.netease.replace(words);
                ui.vocabulary.netease.status = match kind {
                    ReplyKind::List => None,
                    ReplyKind::Added(word) => {
                        ui.vocabulary.netease.add_input.text.clear();
                        Some(Status {
                            message: tr_fill("Added “{}”.", &word),
                            failed: false,
                        })
                    }
                    ReplyKind::Renamed(word) => Some(Status {
                        message: tr_fill("Renamed to “{}”.", &word),
                        failed: false,
                    }),
                    ReplyKind::Removed => Some(Status {
                        message: tr("Removed hot word.").to_string(),
                        failed: false,
                    }),
                };
            }
            Err(error) => {
                ui.vocabulary.netease.status = Some(Status {
                    message: tr_fill("Couldn't update hot words: {}", &error),
                    failed: true,
                });
            }
        }
        changed = true;
    }

    let hot = &ui.vocabulary.netease;
    if !hot.loaded && !hot.attempted && !hot.loading && netease::account_label().is_some() {
        ui.vocabulary.netease.attempted = true;
        start(ui, HotAction::List, ReplyKind::List);
        changed = true;
    }
    changed
}

fn start(ui: &mut Ui, action: HotAction, kind: ReplyKind) {
    if ui.vocabulary.netease.loading {
        return;
    }
    let (tx, rx) = mpsc::channel();
    let waker = ui.modes.waker.clone();
    ui.vocabulary.netease.loading = true;
    ui.vocabulary.netease.pending = Some(PendingReply { kind, rx });
    let spawned = std::thread::Builder::new()
        .name("netease-hot-words".into())
        .spawn(move || {
            let outcome = netease::hot_words(action);
            let _ = tx.send(outcome);
            if let Some(waker) = &waker {
                waker();
            }
        });
    if let Err(error) = spawned {
        ui.vocabulary.netease.loading = false;
        ui.vocabulary.netease.pending = None;
        ui.vocabulary.netease.status = Some(Status {
            message: tr_fill("Couldn't update hot words: {}", &error.to_string()),
            failed: true,
        });
    }
}

fn fail(ui: &mut Ui, message: String) {
    ui.vocabulary.netease.status = Some(Status {
        message,
        failed: true,
    });
}

fn refresh(ui: &mut Ui) {
    ui.vocabulary.netease.status = None;
    ui.vocabulary.netease.attempted = true;
    start(ui, HotAction::List, ReplyKind::List);
}

fn add_word(ui: &mut Ui) {
    if ui.vocabulary.netease.loading {
        return;
    }
    let word = ui.vocabulary.netease.add_input.text.trim().to_string();
    if word.is_empty() {
        fail(ui, tr("Please enter a hot word.").to_string());
        return;
    }
    if word.chars().count() > MAX_WORD_CHARS {
        fail(ui, tr("Hot words are up to 64 characters.").to_string());
        return;
    }
    start(ui, HotAction::Add(word.clone()), ReplyKind::Added(word));
}

fn rename_word(ui: &mut Ui, id: &str) {
    if ui.vocabulary.netease.loading {
        return;
    }
    let Some(entry) = ui
        .vocabulary
        .netease
        .rows
        .iter()
        .find(|row| row.word.id == id)
    else {
        return;
    };
    if !entry.word.manual || !entry.word.editable {
        return;
    }
    let new_word = entry.draft.text.trim().to_string();
    if new_word.is_empty() {
        fail(ui, tr("Please enter a hot word.").to_string());
        return;
    }
    if new_word.chars().count() > MAX_WORD_CHARS {
        fail(ui, tr("Hot words are up to 64 characters.").to_string());
        return;
    }
    if new_word == entry.word.word {
        return;
    }
    start(
        ui,
        HotAction::Rename(id.to_string(), new_word.clone()),
        ReplyKind::Renamed(new_word),
    );
}

fn set_filter(ui: &mut Ui, filter: Filter) {
    ui.vocabulary.netease.filter = filter;
}

fn remove_word(ui: &mut Ui, id: &str) {
    if ui.vocabulary.netease.loading {
        return;
    }
    start(ui, HotAction::Remove(id.to_string()), ReplyKind::Removed);
}

fn word_row(p: Paint, entry: &HotRow, busy: bool) -> El {
    let editable = entry.word.manual && entry.word.editable;
    let id = entry.word.id.clone();
    let tag = if entry.word.manual {
        tr("Manual")
    } else {
        tr("Auto")
    };
    let mut line = row()
        .key(format!("hot-{id}"))
        .h(ROW_HEIGHT)
        .gap(8.0)
        .center_y();

    if editable {
        let edit_id = id.clone();
        let submit_id = id.clone();
        let save_id = id.clone();
        let remove_id = id.clone();
        let changed = {
            let trimmed = entry.draft.text.trim();
            !trimmed.is_empty() && trimmed != entry.word.word
        };
        line = line
            .child(
                TextInput::new(&entry.draft)
                    .label(tr("NetEase hot words"))
                    .placeholder(tr("New hot word"))
                    .width(None)
                    .on_edit(edit_access(move |ui: &mut Ui| {
                        ui.vocabulary.netease.draft_for(&edit_id)
                    }))
                    .on_submit(move |ui: &mut Ui, _: &mut Tx| rename_word(ui, &submit_id))
                    .build(p.k)
                    .key("word")
                    .grow(1.0)
                    .shrink()
                    .min_w(120.0),
            )
            .child(
                text(tag)
                    .key("source")
                    .font(p.meta())
                    .color(p.faint())
                    .shrink(),
            );
        if changed {
            line = line.child(button_enabled(
                p,
                "save",
                tr("Save"),
                ButtonKind::Secondary,
                !busy,
                move |ui: &mut Ui, _| rename_word(ui, &save_id),
            ));
        }
        line = line.child(remove_button(
            p,
            ControlSize::Regular,
            move |ui: &mut Ui| remove_word(ui, &remove_id),
        ));
    } else {
        let remove_id = id;
        line = line
            .child(
                text(&entry.word.word)
                    .key("word")
                    .font(p.row_title())
                    .color(p.text())
                    .grow(1.0)
                    .shrink(),
            )
            .child(
                text(tag)
                    .key("source")
                    .font(p.meta())
                    .color(p.faint())
                    .shrink(),
            )
            .child(remove_button(
                p,
                ControlSize::Regular,
                move |ui: &mut Ui| remove_word(ui, &remove_id),
            ));
    }
    line
}

pub(super) fn modal(ui: &Ui, p: Paint) -> [El; 2] {
    let hot = &ui.vocabulary.netease;
    let busy = hot.loading;

    let heading = col()
        .key("heading")
        .px(METRICS.row_px)
        .mt(4.0 - MODAL.gap)
        .gap(4.0)
        .child(
            text(tr(
                "Cloud hot words synced with your NetEase account. Manage both manual and auto-detected words.",
            ))
            .key("description")
            .font(p.description())
            .color(p.muted())
            .wrap(),
        );

    let add_bar = row()
        .key("add-bar")
        .px(METRICS.row_px)
        .gap(8.0)
        .center_y()
        .child(
            TextInput::new(&hot.add_input)
                .label(tr("New hot word"))
                .placeholder(tr("New hot word"))
                .width(None)
                .on_edit(edit_access(|ui: &mut Ui| {
                    &mut ui.vocabulary.netease.add_input
                }))
                .on_submit(|ui: &mut Ui, _: &mut Tx| add_word(ui))
                .build(p.k)
                .key("new-hot-word")
                .grow(1.0)
                .shrink(),
        )
        .child(button_enabled(
            p,
            "add-hot-word",
            tr("Add"),
            ButtonKind::Primary,
            !busy,
            |ui: &mut Ui, _| add_word(ui),
        ));

    let total_count = hot.rows.len();
    let manual_count = hot.rows.iter().filter(|row| row.word.manual).count();
    let auto_count = total_count.saturating_sub(manual_count);
    let tab = |key: &str, label: String, target: Filter| {
        let kind = if hot.filter == target {
            ButtonKind::Primary
        } else {
            ButtonKind::Secondary
        };
        button(p, key, &label, kind, move |ui: &mut Ui, _| {
            set_filter(ui, target)
        })
    };
    let filter_bar = row()
        .key("hot-word-filter")
        .px(METRICS.row_px)
        .gap(8.0)
        .center_y()
        .child(tab(
            "filter-all",
            format!("{} ({total_count})", tr("All")),
            Filter::All,
        ))
        .child(tab(
            "filter-manual",
            format!("{} ({manual_count})", tr("Manual")),
            Filter::Manual,
        ))
        .child(tab(
            "filter-auto",
            format!("{} ({auto_count})", tr("Auto")),
            Filter::Auto,
        ));

    let visible: Vec<&HotRow> = hot
        .rows
        .iter()
        .filter(|entry| hot.filter.matches(&entry.word))
        .collect();

    let list_section = if hot.loading && !hot.loaded {
        col()
            .key("hot-loading")
            .px(METRICS.row_px)
            .py(16.0)
            .child(
                text(tr("Loading hot words…"))
                    .font(p.description())
                    .color(p.muted()),
            )
    } else if visible.is_empty() {
        col()
            .key("hot-empty")
            .px(METRICS.row_px)
            .py(16.0)
            .child(
                text(tr("No hot words yet."))
                    .font(p.description())
                    .color(p.muted()),
            )
    } else {
        let rows = col()
            .key("hot-words")
            .pl(SIDE_ROOM)
            .pr(METRICS.row_px)
            .children(visible.iter().map(|entry| word_row(p, entry, busy)));
        let height = visible.len() as f32 * ROW_HEIGHT + FADES.0 + FADES.1;
        col()
            .key("hot-word-column")
            .shrink()
            .min_h(0.0)
            .pl(METRICS.row_px - SIDE_ROOM)
            .child(
                col()
                    .key("hot-word-list")
                    .h(height.min(ROWS_HEIGHT))
                    .shrink()
                    .min_h(0.0)
                    .child(super::super::faded_body(
                        p.k,
                        "hot-word-scroll",
                        rows,
                        FADES,
                    )),
            )
    };

    let mut body = vec![heading, add_bar, filter_bar, list_section];
    if let Some(status) = &hot.status {
        body.push(note(
            "hot-status",
            &status.message,
            if status.failed { p.danger() } else { p.muted() },
        ));
    }

    let footer = vec![
        button_enabled(
            p,
            "refresh-hot-words",
            tr("Refresh"),
            ButtonKind::Secondary,
            !busy,
            |ui: &mut Ui, _| refresh(ui),
        ),
        el().key("spacer").grow(1.0),
        button(
            p,
            "close-vocabulary",
            tr("Done"),
            ButtonKind::Secondary,
            |ui: &mut Ui, _| super::close(ui),
        )
        .default_button(),
    ];

    let panel = modal_panel(
        p,
        "vocabulary",
        tr("NetEase hot words"),
        ModalWidth::Wide,
        body,
        footer,
    );
    modal_sheet(p, "vocabulary", panel, super::close)
}
