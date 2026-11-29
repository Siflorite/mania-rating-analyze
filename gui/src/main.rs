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
    AnalyzeResult, DELTA_BIN_LABELS, PLUS_2_5_BIN_START, PLUS_2_5_THRESHOLD, analyze_directories,
    detect_malody_dir, detect_osu_dir, validate_malody_dir, validate_osu_dir,
};

struct AnalyzeApp {
    osu_dir: Option<PathBuf>,
    osu_error: Option<String>,
    malody_dir: Option<PathBuf>,
    malody_error: Option<String>,
    analyzing: bool,
    status_message: Option<String>,
    error_message: Option<String>,
    result: Option<AnalyzeResult>,
}

impl AnalyzeApp {
    fn new(_window: &mut Window, _cx: &mut Context<Self>) -> Self {
        let osu_dir = detect_osu_dir();
        let malody_dir = detect_malody_dir();
        Self {
            osu_dir,
            osu_error: None,
            malody_dir,
            malody_error: None,
            analyzing: false,
            status_message: None,
            error_message: None,
            result: None,
        }
    }

    fn pick_osu_dir(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择 osu! 安装目录（需包含 osu!.db 和 scores.db）".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let validation = validate_osu_dir(&path);
            let _ = this.update(cx, |this, cx| {
                match validation {
                    Ok(()) => {
                        this.osu_dir = Some(path);
                        this.osu_error = None;
                    }
                    Err(e) => {
                        this.osu_error = Some(format!("{e:#}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_malody_dir(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择 Malody V 安装目录（需包含 replay 和 chart 文件夹）".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let validation = validate_malody_dir(&path);
            let _ = this.update(cx, |this, cx| {
                match validation {
                    Ok(()) => {
                        this.malody_dir = Some(path);
                        this.malody_error = None;
                    }
                    Err(e) => {
                        this.malody_error = Some(format!("{e:#}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_analyze(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.analyzing {
            return;
        }
        let osu = self.osu_dir.clone();
        let malody = self.malody_dir.clone();
        if osu.is_none() && malody.is_none() {
            self.error_message = Some("请至少选择一个有效的 osu! 或 Malody V 目录。".into());
            cx.notify();
            return;
        }

        self.analyzing = true;
        self.error_message = None;
        self.status_message = Some("正在读取谱面与成绩并计算 6K 定数，请稍候...".into());
        cx.notify();

        let task = cx
            .background_executor()
            .spawn(async move { analyze_directories(osu.as_deref(), malody.as_deref()) });

        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |this, cx| {
                this.analyzing = false;
                match outcome {
                    Ok(res) => {
                        this.status_message = Some(format!(
                            "统计完成：osu! {} 条、Malody V {} 条，按筛选规则合并后共 {} 张 6K 谱面。",
                            res.osu_play_count, res.malody_play_count, res.merged_filtered_maps
                        ));
                        this.result = Some(res);
                    }
                    Err(e) => {
                        this.status_message = None;
                        this.error_message = Some(format!("分析失败：{e:#}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_dir_row(
        &self,
        title: &'static str,
        path: Option<&PathBuf>,
        error: Option<&str>,
        pick_id: &'static str,
        clear_id: &'static str,
        on_pick: impl Fn(&mut Self, &ClickEvent, &mut Window, &mut Context<Self>) + 'static,
        on_clear: impl Fn(&mut Self, &ClickEvent, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let border = theme.tokens.border;
        let muted_bg = theme.tokens.muted;
        let fg = theme.tokens.foreground;
        let muted_fg = theme.tokens.muted_foreground;
        let destructive = theme.danger;

        let path_text = path
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "未检测到（可点击“选择目录”手动指定）".to_owned());
        let has_path = path.is_some();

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
                            .w(px(110.))
                            .text_sm()
                            .font_semibold()
                            .text_color(fg)
                            .child(title),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px_3()
                            .py_1p5()
                            .rounded_md()
                            .border_1()
                            .border_color(if error.is_some() { destructive } else { *border })
                            .bg(muted_bg)
                            .text_sm()
                            .text_color(if has_path { fg } else { muted_fg })
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(path_text),
                    )
                    .child(
                        Button::new(pick_id)
                            .outline()
                            .small()
                            .label("选择目录")
                            .disabled(self.analyzing)
                            .on_click(cx.listener(on_pick)),
                    )
                    .when(has_path, |this| {
                        this.child(
                            Button::new(clear_id)
                                .ghost()
                                .small()
                                .label("清除")
                                .disabled(self.analyzing)
                                .on_click(cx.listener(on_clear)),
                        )
                    }),
            )
            .when_some(error.map(str::to_owned), |this, err| {
                this.child(
                    div()
                        .pl(px(118.))
                        .text_xs()
                        .text_color(destructive)
                        .child(err),
                )
            })
    }

    fn render_table(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = &cx.theme().tokens;
        let border = tokens.border;
        let fg = tokens.foreground;
        let muted_fg = tokens.muted_foreground;
        let primary = tokens.primary;
        let secondary_bg = tokens.secondary;

        let Some(result) = &self.result else {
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
                .child("点击 Analyze 按钮开始按筛选规则（osu!：rating_acc ≥ 96% 且 LN ≤ 25%；Malody V：无 LN 化且 rating_acc ≥ 96%）统计 6K 成绩")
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
                .child("没有符合筛选条件的 6K 成绩记录")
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
                .min_w(px(58.))
                .flex_1()
                .text_center()
                .font_semibold()
                .child(*label);
            if i >= PLUS_2_5_BIN_START {
                head = head.text_color(primary);
            }
            header_row = header_row.child(head);
        }

        let mut body = TableBody::new();
        for row in &result.rows {
            let qualifies = row.plus_2_5_count >= PLUS_2_5_THRESHOLD;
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
                    .min_w(px(58.))
                    .flex_1()
                    .text_center()
                    .text_color(color)
                    .child(count.to_string());
                if count > 0 && i >= PLUS_2_5_BIN_START {
                    cell = cell.font_semibold();
                }
                tr = tr.child(cell);
            }
            body = body.child(tr);
        }

        div()
            .flex_1()
            .min_h_0()
            .rounded_lg()
            .border_1()
            .border_color(border)
            .overflow_hidden()
            .child(
                div().size_full().overflow_y_scrollbar().child(
                    Table::new()
                        .small()
                        .accessibility_label("6K Level floor delta distribution")
                        .child(TableHeader::new().child(header_row))
                        .child(body),
                ),
            )
            .into_any_element()
    }
}

impl Render for AnalyzeApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
            .map_or(0, |r| r.highest_level_plus_2_5_ge_10);

        let can_analyze =
            !self.analyzing && (self.osu_dir.is_some() || self.malody_dir.is_some());

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(bg)
            .text_color(fg)
            .p_5()
            .gap_4()
            // Header
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_lg()
                            .font_bold()
                            .child("6K Mania Rating Analyze"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted_fg)
                            .child("合并 osu! stable 与 Malody V 的 6K 成绩（按 hash + 谱面后缀取最佳；osu! 筛选 rating_acc ≥ 96% 且 LN ≤ 25%，Malody V 无 LN 化后筛选 rating_acc ≥ 96%）"),
                    ),
            )
            // Directory configuration card
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_4()
                    .rounded_lg()
                    .border_1()
                    .border_color(border)
                    .child(self.render_dir_row(
                        "osu! 目录",
                        self.osu_dir.as_ref(),
                        self.osu_error.as_deref(),
                        "pick-osu-dir",
                        "clear-osu-dir",
                        |this, _, window, cx| this.pick_osu_dir(window, cx),
                        |this, _, _, cx| {
                            this.osu_dir = None;
                            this.osu_error = None;
                            cx.notify();
                        },
                        cx,
                    ))
                    .child(self.render_dir_row(
                        "Malody V 目录",
                        self.malody_dir.as_ref(),
                        self.malody_error.as_deref(),
                        "pick-malody-dir",
                        "clear-malody-dir",
                        |this, _, window, cx| this.pick_malody_dir(window, cx),
                        |this, _, _, cx| {
                            this.malody_dir = None;
                            this.malody_error = None;
                            cx.notify();
                        },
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
                            .label(if self.analyzing { "Analyzing..." } else { "Analyze" })
                            .loading(self.analyzing)
                            .disabled(!can_analyze)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.run_analyze(window, cx);
                            })),
                    )
                    .when_some(self.error_message.clone(), |this, err| {
                        this.child(div().text_sm().text_color(destructive).child(err))
                    })
                    .when_some(
                        self.error_message
                            .is_none()
                            .then(|| self.status_message.clone())
                            .flatten(),
                        |this, msg| this.child(div().text_sm().text_color(muted_fg).child(msg)),
                    ),
            )
            // Delta distribution table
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
                        Label::new(format!(
                            "+2.5 数量 ≥ {} 的最高等级：{}",
                            PLUS_2_5_THRESHOLD, highest_level
                        ))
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
            let bounds = Bounds::centered(None, size(px(960.), px(700.)), cx);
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
