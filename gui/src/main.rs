#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    label::Label,
    scroll::ScrollableElement as _,
    table::{Table, TableBody, TableCell, TableHead, TableHeader, TableRow},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mania_rating_analyze::{
    AnalyzeResult, DELTA_BIN_LABELS, DataSource, PLUS_2_5_BIN_START, TOP10_MEAN_THRESHOLD,
    analyze_sources, detect_malody_dir, detect_osu_dir, export_malody_snapshot,
    export_osu_snapshot, load_snapshot, validate_malody_dir, validate_osu_dir,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lang {
    Zh,
    En,
}

impl Lang {
    fn toggle(self) -> Self {
        match self {
            Self::Zh => Self::En,
            Self::En => Self::Zh,
        }
    }

    fn t<'a>(self, zh: &'a str, en: &'a str) -> &'a str {
        match self {
            Self::Zh => zh,
            Self::En => en,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SourceKind {
    Osu,
    Malody,
}

impl SourceKind {
    fn key(self) -> &'static str {
        match self {
            Self::Osu => "osu",
            Self::Malody => "malody",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Osu => "osu!",
            Self::Malody => "Malody V",
        }
    }

    fn default_json_name(self) -> &'static str {
        match self {
            Self::Osu => "osu_6k_scores.json",
            Self::Malody => "malody_6k_scores.json",
        }
    }
}

#[derive(Clone, Debug)]
enum SourceError {
    InvalidOsuDir(PathBuf),
    InvalidMalodyDir(PathBuf),
    InvalidJson(String),
}

impl SourceError {
    fn message(&self, lang: Lang) -> String {
        match self {
            Self::InvalidOsuDir(p) => match lang {
                Lang::Zh => format!("该路径下缺少 osu!.db 或 scores.db 文件：{}", p.display()),
                Lang::En => format!("Missing osu!.db or scores.db in: {}", p.display()),
            },
            Self::InvalidMalodyDir(p) => match lang {
                Lang::Zh => format!("该路径下缺少 replay 或 chart 文件夹：{}", p.display()),
                Lang::En => format!("Missing replay or chart folder in: {}", p.display()),
            },
            Self::InvalidJson(detail) => match lang {
                Lang::Zh => format!("JSON 快照无效：{detail}"),
                Lang::En => format!("Invalid JSON snapshot: {detail}"),
            },
        }
    }
}

#[derive(Clone, Debug)]
enum AppError {
    NoSourceSelected,
    AnalyzeFailed(String),
    ExportFailed(SourceKind, String),
}

impl AppError {
    fn message(&self, lang: Lang) -> String {
        match self {
            Self::NoSourceSelected => lang
                .t(
                    "请至少选择一个有效的 osu! 或 Malody V 数据源（目录或 JSON）。",
                    "Please select at least one valid osu! or Malody V source (folder or JSON).",
                )
                .to_owned(),
            Self::AnalyzeFailed(detail) => match lang {
                Lang::Zh => format!("分析失败：{detail}"),
                Lang::En => format!("Analysis failed: {detail}"),
            },
            Self::ExportFailed(kind, detail) => match lang {
                Lang::Zh => format!("导出 {} JSON 失败：{detail}", kind.label()),
                Lang::En => format!("Failed to export {} JSON: {detail}", kind.label()),
            },
        }
    }
}

#[derive(Clone, Debug)]
enum ExportBanner {
    Exporting(SourceKind),
    Exported {
        kind: SourceKind,
        count: usize,
        path: PathBuf,
    },
}

impl ExportBanner {
    fn message(&self, lang: Lang) -> String {
        match self {
            Self::Exporting(kind) => match lang {
                Lang::Zh => format!("正在提取并导出 {} 6K 成绩 JSON，请稍候...", kind.label()),
                Lang::En => format!("Extracting & exporting {} 6K JSON snapshot...", kind.label()),
            },
            Self::Exported { kind, count, path } => match lang {
                Lang::Zh => format!(
                    "已导出 {} JSON（{} 条记录）：{}",
                    kind.label(),
                    count,
                    path.display()
                ),
                Lang::En => format!(
                    "Exported {} JSON ({} plays): {}",
                    kind.label(),
                    count,
                    path.display()
                ),
            },
        }
    }
}

struct AnalyzeApp {
    lang: Lang,
    osu_source: Option<DataSource>,
    osu_error: Option<SourceError>,
    malody_source: Option<DataSource>,
    malody_error: Option<SourceError>,
    analyzing: bool,
    exporting: Option<SourceKind>,
    export_banner: Option<ExportBanner>,
    error_message: Option<AppError>,
    result: Option<AnalyzeResult>,
}

impl AnalyzeApp {
    fn new(_window: &mut Window, _cx: &mut Context<Self>) -> Self {
        let osu_source = detect_osu_dir().map(DataSource::Directory);
        let malody_source = detect_malody_dir().map(DataSource::Directory);
        Self {
            lang: Lang::Zh,
            osu_source,
            osu_error: None,
            malody_source,
            malody_error: None,
            analyzing: false,
            exporting: None,
            export_banner: None,
            error_message: None,
            result: None,
        }
    }

    fn is_busy(&self) -> bool {
        self.analyzing || self.exporting.is_some()
    }

    fn toggle_lang(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.lang = self.lang.toggle();
        cx.notify();
    }

    fn pick_dir(&mut self, kind: SourceKind, _window: &mut Window, cx: &mut Context<Self>) {
        let prompt = match kind {
            SourceKind::Osu => self.lang.t(
                "选择 osu! 安装目录（需包含 osu!.db 和 scores.db）",
                "Select osu! installation directory (requires osu!.db and scores.db)",
            ),
            SourceKind::Malody => self.lang.t(
                "选择 Malody V 安装目录（需包含 replay 和 chart 文件夹）",
                "Select Malody V installation directory (requires replay and chart folders)",
            ),
        };
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let valid = match kind {
                SourceKind::Osu => validate_osu_dir(&path).is_ok(),
                SourceKind::Malody => validate_malody_dir(&path).is_ok(),
            };
            let _ = this.update(cx, |this, cx| {
                match kind {
                    SourceKind::Osu => {
                        if valid {
                            this.osu_source = Some(DataSource::Directory(path));
                            this.osu_error = None;
                        } else {
                            this.osu_error = Some(SourceError::InvalidOsuDir(path));
                        }
                    }
                    SourceKind::Malody => {
                        if valid {
                            this.malody_source = Some(DataSource::Directory(path));
                            this.malody_error = None;
                        } else {
                            this.malody_error = Some(SourceError::InvalidMalodyDir(path));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_json(&mut self, kind: SourceKind, _window: &mut Window, cx: &mut Context<Self>) {
        let prompt = match kind {
            SourceKind::Osu => self.lang.t(
                "选择导出的 osu! 6K 成绩 JSON 文件",
                "Select exported osu! 6K scores JSON file",
            ),
            SourceKind::Malody => self.lang.t(
                "选择导出的 Malody V 6K 成绩 JSON 文件",
                "Select exported Malody V 6K scores JSON file",
            ),
        };
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let check = load_snapshot(&path, Some(kind.key()));
            let _ = this.update(cx, |this, cx| {
                match (kind, check) {
                    (SourceKind::Osu, Ok(_)) => {
                        this.osu_source = Some(DataSource::JsonFile(path));
                        this.osu_error = None;
                    }
                    (SourceKind::Osu, Err(e)) => {
                        this.osu_error = Some(SourceError::InvalidJson(format!("{e:#}")));
                    }
                    (SourceKind::Malody, Ok(_)) => {
                        this.malody_source = Some(DataSource::JsonFile(path));
                        this.malody_error = None;
                    }
                    (SourceKind::Malody, Err(e)) => {
                        this.malody_error = Some(SourceError::InvalidJson(format!("{e:#}")));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn export_json(&mut self, kind: SourceKind, _window: &mut Window, cx: &mut Context<Self>) {
        if self.is_busy() {
            return;
        }
        let source_dir = match kind {
            SourceKind::Osu => self
                .osu_source
                .as_ref()
                .and_then(DataSource::as_directory)
                .map(PathBuf::from),
            SourceKind::Malody => self
                .malody_source
                .as_ref()
                .and_then(DataSource::as_directory)
                .map(PathBuf::from),
        };
        let Some(dir) = source_dir else {
            return;
        };
        let default_dir = std::env::current_dir().unwrap_or_else(|_| dir.clone());
        let receiver = cx.prompt_for_new_path(&default_dir, Some(kind.default_json_name()));

        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(mut out_path))) = receiver.await else {
                return;
            };
            if out_path.extension().is_none() {
                out_path.set_extension("json");
            }
            let bg = match this.update(cx, |this, cx| {
                this.exporting = Some(kind);
                this.error_message = None;
                this.export_banner = Some(ExportBanner::Exporting(kind));
                cx.notify();
                let out_clone = out_path.clone();
                let dir_clone = dir.clone();
                cx.background_executor().spawn(async move {
                    match kind {
                        SourceKind::Osu => export_osu_snapshot(&dir_clone, &out_clone),
                        SourceKind::Malody => export_malody_snapshot(&dir_clone, &out_clone),
                    }
                })
            }) {
                Ok(task) => task,
                Err(_) => return,
            };

            let outcome = bg.await;
            let _ = this.update(cx, |this, cx| {
                this.exporting = None;
                match outcome {
                    Ok(count) => {
                        this.export_banner = Some(ExportBanner::Exported {
                            kind,
                            count,
                            path: out_path,
                        });
                    }
                    Err(e) => {
                        this.export_banner = None;
                        this.error_message = Some(AppError::ExportFailed(kind, format!("{e:#}")));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_analyze(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.is_busy() {
            return;
        }
        let osu = self.osu_source.clone();
        let malody = self.malody_source.clone();
        if osu.is_none() && malody.is_none() {
            self.error_message = Some(AppError::NoSourceSelected);
            cx.notify();
            return;
        }

        self.analyzing = true;
        self.error_message = None;
        self.export_banner = None;
        cx.notify();

        let task = cx
            .background_executor()
            .spawn(async move { analyze_sources(osu.as_ref(), malody.as_ref()) });

        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |this, cx| {
                this.analyzing = false;
                match outcome {
                    Ok(res) => {
                        this.result = Some(res);
                    }
                    Err(e) => {
                        this.error_message = Some(AppError::AnalyzeFailed(format!("{e:#}")));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn status_text(&self) -> Option<String> {
        if self.analyzing {
            return Some(
                self.lang
                    .t(
                        "正在读取谱面与成绩并计算 6K 定数，请稍候...",
                        "Loading charts & scores and computing 6K ratings...",
                    )
                    .to_owned(),
            );
        }
        if let Some(banner) = &self.export_banner {
            return Some(banner.message(self.lang));
        }
        let res = self.result.as_ref()?;
        Some(match self.lang {
            Lang::Zh => format!(
                "统计完成：osu! {} 条、Malody V {} 条，按筛选规则合并后共 {} 张 6K 谱面。",
                res.osu_play_count, res.malody_play_count, res.merged_filtered_maps
            ),
            Lang::En => format!(
                "Done: {} osu! plays, {} Malody V plays, {} filtered merged 6K charts.",
                res.osu_play_count, res.malody_play_count, res.merged_filtered_maps
            ),
        })
    }

    fn render_source_row(
        &self,
        kind: SourceKind,
        title: &'static str,
        source: Option<&DataSource>,
        error: Option<&SourceError>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.lang;
        let busy = self.is_busy();
        let is_exporting_this = self.exporting == Some(kind);
        let theme = cx.theme();
        let border = theme.tokens.border;
        let muted_bg = theme.tokens.muted;
        let secondary_bg = theme.tokens.secondary;
        let fg = theme.tokens.foreground;
        let muted_fg = theme.tokens.muted_foreground;
        let primary = theme.tokens.primary;
        let destructive = theme.danger;

        let has_source = source.is_some();
        let can_export = source.is_some_and(|s| s.as_directory().is_some()) && !busy;
        let tag_label = source.map(|s| if s.is_json() { "JSON" } else { "DIR" });
        let path_text = source
            .map(|s| s.path().display().to_string())
            .unwrap_or_else(|| {
                lang.t(
                    "未设置（可选择目录或导入 JSON）",
                    "Not set (select folder or import JSON)",
                )
                .to_owned()
            });

        let (pick_dir_id, pick_json_id, export_id, clear_id) = match kind {
            SourceKind::Osu => (
                "pick-osu-dir",
                "pick-osu-json",
                "export-osu-json",
                "clear-osu-src",
            ),
            SourceKind::Malody => (
                "pick-malody-dir",
                "pick-malody-json",
                "export-malody-json",
                "clear-malody-src",
            ),
        };

        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(138.))
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .text_sm()
                            .font_semibold()
                            .text_color(fg)
                            .child(title),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .py_1p5()
                            .rounded_md()
                            .border_1()
                            .border_color(if error.is_some() {
                                destructive
                            } else {
                                *border
                            })
                            .bg(muted_bg)
                            .overflow_hidden()
                            .when_some(tag_label, |this, tag| {
                                this.child(
                                    div()
                                        .flex_shrink_0()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded_sm()
                                        .bg(secondary_bg)
                                        .text_xs()
                                        .font_semibold()
                                        .text_color(if tag == "JSON" { primary } else { fg })
                                        .child(tag),
                                )
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .text_color(if has_source { fg } else { muted_fg })
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .child(path_text),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1p5()
                            .child(
                                Button::new(pick_dir_id)
                                    .outline()
                                    .small()
                                    .label(lang.t("选择目录", "Folder"))
                                    .disabled(busy)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.pick_dir(kind, window, cx);
                                    })),
                            )
                            .child(
                                Button::new(pick_json_id)
                                    .outline()
                                    .small()
                                    .label(lang.t("导入 JSON", "Load JSON"))
                                    .disabled(busy)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.pick_json(kind, window, cx);
                                    })),
                            )
                            .child(
                                Button::new(export_id)
                                    .outline()
                                    .small()
                                    .label(if is_exporting_this {
                                        lang.t("导出中...", "Exporting...")
                                    } else {
                                        lang.t("导出 JSON", "Export JSON")
                                    })
                                    .loading(is_exporting_this)
                                    .disabled(!can_export)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.export_json(kind, window, cx);
                                    })),
                            )
                            .when(has_source, |this| {
                                this.child(
                                    Button::new(clear_id)
                                        .ghost()
                                        .small()
                                        .label(lang.t("清除", "Clear"))
                                        .disabled(busy)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            match kind {
                                                SourceKind::Osu => {
                                                    this.osu_source = None;
                                                    this.osu_error = None;
                                                }
                                                SourceKind::Malody => {
                                                    this.malody_source = None;
                                                    this.malody_error = None;
                                                }
                                            }
                                            cx.notify();
                                        })),
                                )
                            }),
                    ),
            )
            .when_some(error.map(|e| e.message(lang)), |this, err| {
                this.child(
                    div()
                        .pl(px(146.))
                        .text_xs()
                        .text_color(destructive)
                        .child(err),
                )
            })
    }

    fn render_table(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.lang;
        let tokens = &cx.theme().tokens;
        let border = tokens.border;
        let fg = tokens.foreground;
        let muted_fg = tokens.muted_foreground;
        let primary = tokens.primary;
        let secondary_bg = tokens.secondary;
        let table_head_bg = tokens.table_head;

        let Some(result) = &self.result else {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .px_6()
                .rounded_lg()
                .border_1()
                .border_color(border)
                .overflow_hidden()
                .child(
                    div()
                        .w_full()
                        .text_sm()
                        .text_center()
                        .text_color(muted_fg)
                        .child(lang.t(
                            "点击 Analyze 开始统计 6K 成绩（支持实际目录、导出 JSON 或单数据源）",
                            "Click Analyze to compute filtered 6K stats (supports folders, exported JSON, or a single source)",
                        )),
                )
                .into_any_element();
        };

        if result.rows.is_empty() {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .rounded_lg()
                .border_1()
                .border_color(border)
                .text_sm()
                .text_color(muted_fg)
                .child(lang.t(
                    "没有符合筛选条件的 6K 成绩记录",
                    "No 6K scores matched the filter criteria",
                ))
                .into_any_element();
        }

        let mut header_row = TableRow::new().child(
            TableHead::new()
                .w(px(110.))
                .min_w(px(110.))
                .text_center()
                .font_semibold()
                .child("Level floor"),
        );
        for (i, label) in DELTA_BIN_LABELS.iter().enumerate() {
            let mut head = TableHead::new()
                .min_w(px(54.))
                .flex_1()
                .text_center()
                .font_semibold()
                .child(*label);
            if i >= PLUS_2_5_BIN_START {
                head = head.text_color(primary);
            }
            header_row = header_row.child(head);
        }
        header_row = header_row.child(
            TableHead::new()
                .w(px(108.))
                .min_w(px(108.))
                .text_center()
                .font_semibold()
                .text_color(primary)
                .child("Top10 mean"),
        );

        let mut body = TableBody::new();
        for row in &result.rows {
            let qualifies = row
                .top10_mean_delta
                .is_some_and(|m| m >= TOP10_MEAN_THRESHOLD);
            let mut tr = TableRow::new();
            if qualifies {
                tr = tr.bg(secondary_bg);
            }
            tr = tr.child(
                TableCell::new()
                    .w(px(110.))
                    .min_w(px(110.))
                    .text_center()
                    .font_semibold()
                    .text_color(if qualifies { primary } else { fg })
                    .child(row.level_floor.to_string()),
            );
            for (i, &count) in row.delta_counts.iter().enumerate() {
                let color = if count == 0 {
                    muted_fg
                } else if i >= PLUS_2_5_BIN_START && qualifies {
                    primary
                } else {
                    fg
                };
                let mut cell = TableCell::new()
                    .min_w(px(54.))
                    .flex_1()
                    .text_center()
                    .text_color(color)
                    .child(count.to_string());
                if count > 0 && i >= PLUS_2_5_BIN_START {
                    cell = cell.font_semibold();
                }
                tr = tr.child(cell);
            }
            let top10_cell = match row.top10_mean_delta {
                Some(mean) => TableCell::new()
                    .w(px(108.))
                    .min_w(px(108.))
                    .text_center()
                    .font_semibold()
                    .text_color(if qualifies { primary } else { fg })
                    .child(format!("{mean:+.3}")),
                None => TableCell::new()
                    .w(px(108.))
                    .min_w(px(108.))
                    .text_center()
                    .text_color(muted_fg)
                    .child("N/A"),
            };
            tr = tr.child(top10_cell);
            body = body.child(tr);
        }

        // Freeze the header row at the top while scrolling only the table body (Excel-style).
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .rounded_lg()
            .border_1()
            .border_color(border)
            .overflow_hidden()
            .child(
                div()
                    .w_full()
                    .flex_shrink_0()
                    .bg(table_head_bg)
                    .border_b_1()
                    .border_color(border)
                    .child(
                        Table::new()
                            .small()
                            .accessibility_label("6K Level floor delta distribution header")
                            .child(TableHeader::new().child(header_row)),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scrollbar()
                    .child(
                        Table::new()
                            .small()
                            .accessibility_label("6K Level floor delta distribution rows")
                            .child(body),
                    ),
            )
            .into_any_element()
    }
}

impl Render for AnalyzeApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.lang;
        let theme = cx.theme();
        let bg = theme.tokens.background;
        let border = theme.tokens.border;
        let fg = theme.tokens.foreground;
        let muted_fg = theme.tokens.muted_foreground;
        let destructive = theme.danger;
        let primary = theme.tokens.primary;
        let secondary_bg = theme.tokens.secondary;

        let highest_level = self
            .result
            .as_ref()
            .map_or(0, |r| r.highest_level_top10_ge_2_5);

        let can_analyze =
            !self.is_busy() && (self.osu_source.is_some() || self.malody_source.is_some());

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(bg)
            .text_color(fg)
            .p_5()
            .gap_4()
            // Header with top-right language toggle
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_lg()
                                    .font_bold()
                                    .child(lang.t("6K Mania Rating 分析", "6K Mania Rating Analyze")),
                            )
                            .child(
                                div().flex_shrink_0().child(
                                    Button::new("lang-toggle-btn")
                                        .outline()
                                        .min_w(px(88.))
                                        .label(lang.t("English", "中文"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.toggle_lang(window, cx);
                                        })),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_xs()
                            .text_color(muted_fg)
                            .child(lang.t(
                                "合并 osu! stable 与 Malody V 的 6K 成绩（支持实际目录或导出 JSON，单数据源也可统计；osu! 筛选 rating_acc ≥ 96% 且 LN ≤ 25%，Malody V 无 LN 化后筛选 rating_acc ≥ 96%）",
                                "Merges 6K scores from osu! stable and Malody V using folders or exported JSON snapshots (single source supported); osu! filters rating_acc ≥ 96% & LN ≤ 25%, Malody V evaluates without LNs and filters rating_acc ≥ 96%",
                            )),
                    ),
            )
            // Source configuration card
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_4()
                    .rounded_lg()
                    .border_1()
                    .border_color(border)
                    .child(self.render_source_row(
                        SourceKind::Osu,
                        lang.t("osu! 数据源", "osu! Source"),
                        self.osu_source.as_ref(),
                        self.osu_error.as_ref(),
                        cx,
                    ))
                    .child(self.render_source_row(
                        SourceKind::Malody,
                        lang.t("Malody V 数据源", "Malody V Source"),
                        self.malody_source.as_ref(),
                        self.malody_error.as_ref(),
                        cx,
                    )),
            )
            // Analyze action bar
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .child(
                        Button::new("analyze-btn")
                            .primary()
                            .label(if self.analyzing {
                                lang.t("分析中...", "Analyzing...")
                            } else {
                                "Analyze"
                            })
                            .loading(self.analyzing)
                            .disabled(!can_analyze)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.run_analyze(window, cx);
                            })),
                    )
                    .when_some(
                        self.error_message.as_ref().map(|e| e.message(lang)),
                        |this, err| {
                            this.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .text_color(destructive)
                                    .child(err),
                            )
                        },
                    )
                    .when_some(
                        self.error_message
                            .is_none()
                            .then(|| self.status_text())
                            .flatten(),
                        |this, msg| {
                            this.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .text_color(muted_fg)
                                    .child(msg),
                            )
                        },
                    ),
            )
            // Delta distribution table (with frozen header row)
            .child(self.render_table(cx))
            // Bottom summary label
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px_4()
                    .py_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(border)
                    .bg(secondary_bg)
                    .child(
                        Label::new(match lang {
                            Lang::Zh => format!(
                                "Top10 mean ≥ +{:.1} 的最高等级：{}",
                                TOP10_MEAN_THRESHOLD, highest_level
                            ),
                            Lang::En => format!(
                                "Highest level with Top10 mean ≥ +{:.1}: {}",
                                TOP10_MEAN_THRESHOLD, highest_level
                            ),
                        })
                        .text_base()
                        .font_bold()
                        .text_color(if highest_level > 0 { primary } else { fg }),
                    ),
            )
    }
}

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            let bounds = Bounds::centered(None, size(px(1040.), px(720.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("6K Mania Rating Analyze".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| AnalyzeApp::new(window, cx))
            })
            .expect("failed to open window");
        });
}
