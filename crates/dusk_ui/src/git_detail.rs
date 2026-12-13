//! A commit in the Detail tab (SPEC §2.4, History): message, author, parents, the files it
//! changed, and a unified diff of each against the first parent. `.env*` files show only how
//! many lines changed, never their values. Lockfiles show the packages added, removed and
//! changed (SPEC §2.11, M13), with their raw diff one click away.

use std::collections::HashSet;
use std::sync::Arc;

use dusk_core::IoRuntime;
use dusk_core::compare::{self, UnifiedKind};
use dusk_git::{CommitDetail, Content, Kind, Repo};
use gpui::{
    Context, ScrollHandle, SharedString, Task, UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};

use crate::theme::Ellipsis;
use crate::theme::{MONO_FONT, Theme};

/// Blobs read per side; larger files say so instead of a diff.
const BLOB_LIMIT: u64 = 2 << 20;
/// Lockfiles are read further: their summary is short even when the file is not.
const LOCK_LIMIT: u64 = 32 << 20;
const MAX_FILES: usize = 2000;
const CONTEXT: usize = 3;

#[derive(Clone)]
enum Line {
    File {
        kind: Kind,
        path: String,
        added: usize,
        removed: usize,
    },
    Note(String),
    Diff {
        kind: UnifiedKind,
        old: Option<usize>,
        new: Option<usize>,
        text: String,
    },
    /// A lockfile's package change: `+` added, `−` removed, `~` changed.
    Lock(char, String),
    /// Shows or hides a lockfile's raw diff (`file`: its index in the commit).
    RawToggle {
        file: usize,
        lines: usize,
        shown: bool,
    },
}

fn is_lock(path: &std::path::Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(dusk_projects::lockfile::is_lockfile)
}

struct Loaded {
    detail: CommitDetail,
    lines: Arc<Vec<Line>>,
    /// Where each file's diff starts in `lines`.
    starts: Vec<usize>,
    stats: Vec<(usize, usize)>,
}

pub struct CommitView {
    id: String,
    loaded: Option<Result<Loaded, String>>,
    /// Lockfiles whose raw diff is shown.
    raw: HashSet<usize>,
    scroll: UniformListScrollHandle,
    _task: Task<()>,
}

fn build(detail: CommitDetail, raw: &HashSet<usize>) -> Loaded {
    let mut lines = Vec::new();
    let mut starts = Vec::new();
    let mut stats = Vec::new();
    for (index, f) in detail.files.iter().enumerate() {
        starts.push(lines.len());
        let name = f.path.to_string_lossy().into_owned();
        let path = match &f.from {
            Some(from) => format!("{} → {name}", from.display()),
            None => name.clone(),
        };
        let header = lines.len();
        lines.push(Line::File { kind: f.kind, path, added: 0, removed: 0 });
        let bytes = |c: &Content| match c {
            Content::Bytes(b) => Some(b.clone()),
            Content::Missing => Some(Vec::new()),
            Content::TooLarge(_) => None,
        };
        let (added, removed) = match (bytes(&f.old), bytes(&f.new)) {
            (Some(a), Some(b)) => match (compare::as_text(&a), compare::as_text(&b)) {
                (Some(x), Some(y)) => {
                    let (diff, added, removed) = compare::unified(x, y, CONTEXT);
                    let file = name.rsplit('/').next().unwrap_or(&name);
                    let lock = is_lock(&f.path).then(|| dusk_projects::lockfile::summarize(file, x, y)).flatten();
                    if let Some(lock) = lock {
                        lines.push(Line::Note(format!("Lockfile: {}.", lock.counts())));
                        lines.extend(lock.lines().into_iter().map(|(sign, text)| Line::Lock(sign, text)));
                        let shown = raw.contains(&index);
                        if !diff.is_empty() {
                            lines.push(Line::RawToggle { file: index, lines: diff.len(), shown });
                        }
                        if shown {
                            lines.extend(diff.into_iter().map(|l| Line::Diff {
                                kind: l.kind,
                                old: l.old,
                                new: l.new,
                                text: l.text,
                            }));
                        }
                    } else if compare::is_env_file(file) {
                        lines.push(Line::Note(format!(
                            "Values hidden (.env file): {added} lines added, {removed} removed."
                        )));
                    } else if diff.is_empty() {
                        lines.push(Line::Note(if f.kind == Kind::Renamed {
                            "Renamed without changes.".into()
                        } else {
                            "No line changes (mode or empty file).".into()
                        }));
                    } else {
                        lines.extend(diff.into_iter().map(|l| Line::Diff {
                            kind: l.kind,
                            old: l.old,
                            new: l.new,
                            text: l.text,
                        }));
                    }
                    (added, removed)
                }
                _ => {
                    lines.push(Line::Note(format!(
                        "Binary file: {} → {}.",
                        crate::format::size(a.len() as u64),
                        crate::format::size(b.len() as u64)
                    )));
                    (0, 0)
                }
            },
            _ => {
                lines.push(Line::Note(format!(
                    "Too large to show ({} → {}).",
                    crate::format::size(f.old.size()),
                    crate::format::size(f.new.size())
                )));
                (0, 0)
            }
        };
        if let Line::File { added: a, removed: r, .. } = &mut lines[header] {
            (*a, *r) = (added, removed);
        }
        stats.push((added, removed));
    }
    Loaded { detail, lines: Arc::new(lines), starts, stats }
}

impl CommitView {
    pub fn new(repo: Repo, id: String, cx: &mut Context<Self>) -> Self {
        let commit = id.clone();
        let job = IoRuntime::spawn_blocking(move || {
            let limit = |p: &std::path::Path| if is_lock(p) { LOCK_LIMIT } else { BLOB_LIMIT };
            dusk_git::commit_detail(&repo, &commit, &limit, MAX_FILES).map(|d| build(d, &HashSet::new()))
        });
        let task = cx.spawn(async move |this, cx| {
            let result = job.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update(cx, |this, cx| {
                this.loaded = Some(result);
                cx.notify();
            });
        });
        Self { id, loaded: None, raw: HashSet::new(), scroll: UniformListScrollHandle::new(), _task: task }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// The diff list's scroll position, for the Detail tab's scroll keys.
    pub fn scroll_handle(&self) -> ScrollHandle {
        self.scroll.0.borrow().base_handle.clone()
    }

    /// Shows or hides lockfile `file`'s raw diff (rebuilt off the UI thread).
    fn toggle_raw(&mut self, file: usize, cx: &mut Context<Self>) {
        let Some(Ok(l)) = &self.loaded else { return };
        if !self.raw.remove(&file) {
            self.raw.insert(file);
        }
        let (detail, raw) = (l.detail.clone(), self.raw.clone());
        let job = IoRuntime::spawn_blocking(move || build(detail, &raw));
        self._task = cx.spawn(async move |this, cx| {
            let Ok(built) = job.await else { return };
            let _ = this.update(cx, |this, cx| {
                this.loaded = Some(Ok(built));
                cx.notify();
            });
        });
    }

    fn jump_to(&mut self, file: usize, cx: &mut Context<Self>) {
        if let Some(Ok(l)) = &self.loaded
            && let Some(at) = l.starts.get(file)
        {
            self.scroll.scroll_to_item_strict(*at, gpui::ScrollStrategy::Top);
            cx.notify();
        }
    }
}

impl Render for CommitView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let loaded = match &self.loaded {
            None => {
                return div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(theme.text_tertiary)
                    .child("Reading commit…")
                    .into_any_element();
            }
            Some(Err(e)) => {
                return div()
                    .p_3()
                    .text_size(px(12.))
                    .text_color(theme.danger)
                    .child(format!("Can't read the commit: {e}"))
                    .into_any_element();
            }
            Some(Ok(l)) => l,
        };
        let d = &loaded.detail;
        let c = &d.commit;
        let when = |t: i64| {
            let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(t.max(0) as u64);
            format!("{} ({})", crate::format::modified(time, crate::format::now()), crate::docker::ago(t))
        };
        let body = d.message.split_once('\n').map(|(_, rest)| rest.trim().to_string()).unwrap_or_default();
        let (added, removed) = loaded.stats.iter().fold((0, 0), |(a, r), (x, y)| (a + x, r + y));
        let fact = |label: &str, value: String| {
            div()
                .flex()
                .gap_3()
                .text_size(px(12.))
                .child(div().w(px(80.)).flex_shrink_0().text_color(theme.text_secondary).child(label.to_string()))
                .child(div().flex_1().min_w_0().child(value))
        };
        let mut facts = vec![
            fact("Commit", c.id.clone()),
            fact("Author", format!("{} <{}>", c.author, d.author_email)),
            fact("Date", when(c.time)),
        ];
        if d.committer != c.author {
            facts.push(fact("Committer", format!("{}, {}", d.committer, when(d.committer_time))));
        }
        facts.push(fact(
            if d.parents.len() > 1 { "Parents" } else { "Parent" },
            if d.parents.is_empty() { "none (first commit)".into() } else { d.parents.join(", ") },
        ));
        if d.parents.len() > 1 {
            facts.push(fact("Note", "A merge: files are compared with the first parent.".into()));
        }
        let files = d.files.len();
        let header = div()
            .flex_shrink_0()
            .px_3()
            .py_2()
            .flex()
            .flex_col()
            .gap_1()
            .border_b_1()
            .border_color(theme.separator)
            .child(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child(c.summary.clone()))
            .when(!body.is_empty(), |el| {
                el.child(
                    div()
                        .id("commit-body")
                        .max_h(px(120.))
                        .overflow_y_scroll()
                        .text_size(px(12.))
                        .text_color(theme.text_secondary)
                        .whitespace_normal()
                        .child(body),
                )
            })
            .child(div().h(px(4.)))
            .children(facts)
            .child(div().pt_1().text_size(px(11.)).text_color(theme.text_tertiary).child(format!(
                "{files} file{} changed · +{added} −{removed}{}",
                if files == 1 { "" } else { "s" },
                if files >= MAX_FILES { format!(" · first {MAX_FILES} shown") } else { String::new() }
            )));
        let file_list = div()
            .id("commit-files")
            .flex_shrink_0()
            .max_h(px(150.))
            .overflow_y_scroll()
            .border_b_1()
            .border_color(theme.separator)
            .py_1()
            .children(d.files.iter().enumerate().map(|(i, f)| {
                let (a, r) = loaded.stats[i];
                div()
                    .id(SharedString::from(format!("commit-file-{i}")))
                    .px_3()
                    .h(px(20.))
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(px(12.))
                    .cursor_pointer()
                    .hover(|h| h.bg(theme.hover_bg))
                    .child(
                        div()
                            .w(px(14.))
                            .font_family(MONO_FONT)
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(crate::pane::git_kind_color(f.kind, &theme))
                            .child(f.kind.glyph().to_string()),
                    )
                    .child(div().flex_1().min_w_0().overflow_hidden().ellipsis().child(f.path.display().to_string()))
                    .child(div().text_size(px(11.)).text_color(theme.success).child(format!("+{a}")))
                    .child(div().text_size(px(11.)).text_color(theme.danger).child(format!("−{r}")))
                    .on_click(cx.listener(move |this, _, _, cx| this.jump_to(i, cx)))
            }));
        let lines = loaded.lines.clone();
        let view = cx.entity().downgrade();
        let list = uniform_list("commit-diff", lines.len(), move |range, _, _| {
            range
                .filter_map(|ix| {
                    let line = lines.get(ix)?;
                    let row =
                        div().h(px(17.)).w_full().flex().items_center().font_family(MONO_FONT).text_size(px(11.5));
                    Some(match line {
                        Line::File { kind, path, added, removed, .. } => row
                            .h(px(17.))
                            .px_3()
                            .gap_2()
                            .bg(theme.key_bg)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(
                                div()
                                    .text_color(crate::pane::git_kind_color(*kind, &theme))
                                    .child(kind.glyph().to_string()),
                            )
                            .child(div().flex_1().min_w_0().overflow_hidden().ellipsis().child(path.clone()))
                            .child(div().text_color(theme.success).child(format!("+{added}")))
                            .child(div().text_color(theme.danger).child(format!("−{removed}")))
                            .into_any_element(),
                        Line::Note(text) => {
                            row.px_3().text_color(theme.text_tertiary).italic().child(text.clone()).into_any_element()
                        }
                        Line::Lock(sign, text) => {
                            let color = match sign {
                                '+' => theme.success,
                                '−' => theme.danger,
                                _ => theme.warning_text,
                            };
                            row.px_3()
                                .gap_2()
                                .child(div().w(px(10.)).flex_shrink_0().text_color(color).child(sign.to_string()))
                                .child(div().flex_1().min_w_0().overflow_hidden().ellipsis().child(text.clone()))
                                .into_any_element()
                        }
                        Line::RawToggle { file, lines, shown } => {
                            let (file, view) = (*file, view.clone());
                            let label = if *shown {
                                "Hide raw diff".to_string()
                            } else {
                                format!("Show raw diff ({lines} lines)")
                            };
                            row.id(("raw-toggle", ix))
                                .px_3()
                                .text_color(theme.accent)
                                .cursor_pointer()
                                .hover(|h| h.bg(theme.hover_bg))
                                .child(label)
                                .on_click(move |_, _, cx| {
                                    let _ = view.update(cx, |v, cx| v.toggle_raw(file, cx));
                                })
                                .into_any_element()
                        }
                        Line::Diff { kind, old, new, text } => {
                            let (tint, sign, color) = match kind {
                                UnifiedKind::Added => (Some(theme.success.opacity(0.14)), "+", theme.text),
                                UnifiedKind::Removed => (Some(theme.danger.opacity(0.14)), "−", theme.text),
                                UnifiedKind::Hunk => (None, "", theme.accent),
                                UnifiedKind::Context => (None, " ", theme.text_secondary),
                            };
                            let num = |n: &Option<usize>| {
                                div()
                                    .w(px(38.))
                                    .flex_shrink_0()
                                    .pr_1()
                                    .flex()
                                    .justify_end()
                                    .text_color(theme.text_tertiary)
                                    .child(n.map(|n| n.to_string()).unwrap_or_default())
                            };
                            row.when_some(tint, |d, t| d.bg(t))
                                .child(num(old))
                                .child(num(new))
                                .child(div().w(px(14.)).flex_shrink_0().text_color(color).child(sign))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_color(color)
                                        .child(text.clone()),
                                )
                                .into_any_element()
                        }
                    })
                })
                .collect()
        })
        .track_scroll(self.scroll.clone())
        .flex_1();
        div().size_full().flex().flex_col().child(header).child(file_list).child(list).into_any_element()
    }
}
