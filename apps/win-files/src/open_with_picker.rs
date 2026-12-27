//! Built-in Open With chooser.
//!
//! Windows 11 26H2's `OpenWith.exe` dialog can render its "仅一次 / 始终"
//! buttons without any applications when WinShell replaces Explorer.  This
//! picker enumerates the same shell association handlers through
//! `SHAssocEnumHandlers` and invokes the selected handler directly.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use win_sysinfo::open_with::{AppChoice, AppChoiceKind};
use winui_core::{
    BackdropMode, ShellPalette, ShellTheme, SurfaceMode, ThemeVariant, themed_rgb, themed_rgba,
};

/// Parses `win-files.exe --open-with <path>`.
pub fn parse_open_with_arg(args: &[String]) -> Option<PathBuf> {
    let index = args.iter().position(|arg| arg == "--open-with")?;
    let value = args.get(index + 1)?.trim();
    (!value.is_empty()).then(|| PathBuf::from(value))
}

fn load_choice_icon(choice: &AppChoice) -> Option<Arc<Image>> {
    let mut candidates: Vec<String> = Vec::new();
    let source = choice.icon_source.trim().trim_matches('"');
    if !source.is_empty() {
        candidates.push(source.to_string());
        let base = source.split(',').next().unwrap_or(source).trim();
        if !base.is_empty() && base != source {
            candidates.push(base.to_string());
        }
    }
    let handler = choice.handler_id.trim().trim_matches('"');
    if !handler.is_empty() && handler != source {
        candidates.push(handler.to_string());
    }
    for candidate in candidates {
        if candidate.starts_with("@{") || candidate.starts_with("ms-resource:") {
            if let Ok(png) = win_fs::extract_parsing_name_icon_png(&candidate, 32) {
                return Some(Arc::new(Image::from_bytes(ImageFormat::Png, png)));
            }
            continue;
        }
        let path = Path::new(candidate.as_str());
        if path.is_file() {
            if let Ok(png) = win_fs::extract_icon_png(path, false, 32) {
                return Some(Arc::new(Image::from_bytes(ImageFormat::Png, png)));
            }
            if let Ok(png) = win_fs::extract_parsing_name_icon_png(&candidate, 32) {
                return Some(Arc::new(Image::from_bytes(ImageFormat::Png, png)));
            }
        }
    }
    None
}

struct OpenWithPicker {
    focus_handle: FocusHandle,
    palette: ShellPalette,
    path: PathBuf,
    title: String,
    subtitle: String,
    choices: Vec<AppChoice>,
    icons: Vec<Option<Arc<Image>>>,
    selected: Option<usize>,
    error: Option<String>,
    notice: Option<String>,
}

impl OpenWithPicker {
    fn new(
        path: PathBuf,
        choices: Vec<AppChoice>,
        palette: ShellPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let icons = choices.iter().map(load_choice_icon).collect();
        let file_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        let ext = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| format!(".{}", ext))
            .unwrap_or_default();
        let title = if ext.is_empty() {
            "选择一个应用以打开此文件".to_string()
        } else {
            format!("选择一个应用以打开此{ext}文件")
        };
        Self {
            focus_handle,
            palette,
            path,
            title,
            subtitle: file_name,
            choices,
            icons,
            selected: None,
            error: None,
            notice: None,
        }
    }

    fn activate(&mut self, always: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(choice) = self.choices.get(index).cloned() else {
            return;
        };
        match win_sysinfo::open_with::invoke_app_choice(&self.path, &choice, always) {
            Ok(outcome) => {
                if always && !outcome.default_applied {
                    self.error = None;
                    self.notice = Some(
                        "已用所选应用打开此文件一次。Windows 11 不允许应用直接修改默认打开方式，请在“设置 > 应用 > 默认应用”中按文件类型设置默认应用。"
                            .to_string(),
                    );
                    cx.notify();
                } else {
                    window.remove_window();
                    cx.notify();
                }
            }
            Err(code) => {
                self.notice = None;
                self.error = Some(format!("无法使用所选应用打开此文件（0x{code:08X}）"));
                cx.notify();
            }
        }
    }

    fn browse_other_app(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        self.notice = None;
        let owner = win_sysinfo::open_with::local_foreground_owner().unwrap_or(0);
        if let Some(choice) = win_sysinfo::open_with::pick_executable_choice(owner) {
            if let Some(index) = self
                .choices
                .iter()
                .position(|existing| existing.handler_id.eq_ignore_ascii_case(&choice.handler_id))
            {
                self.choices.remove(index);
                self.icons.remove(index);
            }
            let icon = load_choice_icon(&choice);
            self.choices.insert(0, choice);
            self.icons.insert(0, icon);
            self.selected = Some(0);
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event.keystroke.key.as_str() {
            "escape" => {
                window.remove_window();
                cx.stop_propagation();
            }
            "enter" if self.selected.is_some() => {
                self.activate(false, window, cx);
                cx.stop_propagation();
            }
            "up" => {
                if !self.choices.is_empty() {
                    let next = match self.selected {
                        Some(0) | None => 0,
                        Some(index) => index.saturating_sub(1),
                    };
                    self.selected = Some(next);
                    self.error = None;
                    self.notice = None;
                    cx.notify();
                }
                cx.stop_propagation();
            }
            "down" => {
                if !self.choices.is_empty() {
                    let last = self.choices.len() - 1;
                    let next = match self.selected {
                        None => 0,
                        Some(index) => (index + 1).min(last),
                    };
                    self.selected = Some(next);
                    self.error = None;
                    self.notice = None;
                    cx.notify();
                }
                cx.stop_propagation();
            }
            _ => {}
        }
    }
}

impl Render for OpenWithPicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let dark = p.variant == ThemeVariant::Dark;
        let surface = if dark {
            themed_rgb(0x202020)
        } else {
            themed_rgb(0xf7f7f7)
        };
        let selected_bg = if dark {
            themed_rgba(0xffffff26)
        } else {
            themed_rgba(0x00000018)
        };
        let row_icon_diameter = 32.0;

        let mut list = v_flex()
            .id("open-with-list")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .gap(px(2.));
        if self.choices.is_empty() {
            list = list.child(
                v_flex()
                    .w_full()
                    .py(px(28.))
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_base()
                            .text_color(rgb(p.text))
                            .child("未找到可用于打开此文件的应用"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(p.text_muted))
                            .child("请点击下方“选择其他应用…”手动指定应用程序。"),
                    ),
            );
        }
        for index in 0..self.choices.len() {
            let choice = &self.choices[index];
            let is_selected = self.selected == Some(index);
            let icon = self.icons[index].clone();
            let initial = choice
                .ui_name
                .chars()
                .next()
                .map(|ch| ch.to_uppercase().collect::<String>())
                .unwrap_or_else(|| "?".to_string());
            let accent = p.accent;
            let on_accent = p.on_accent;
            let row_icon = match icon {
                Some(image) => img(image)
                    .w(px(row_icon_diameter))
                    .h(px(row_icon_diameter))
                    .object_fit(ObjectFit::Contain)
                    .into_any_element(),
                None => div()
                    .w(px(row_icon_diameter))
                    .h(px(row_icon_diameter))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .bg(rgb(accent))
                    .text_color(rgb(on_accent))
                    .text_base()
                    .font_bold()
                    .child(initial)
                    .into_any_element(),
            };
            list = list.child(
                h_flex()
                    .id(("open-with-row", index))
                    .w_full()
                    .h(px(54.))
                    .px(px(12.))
                    .gap(px(12.))
                    .items_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(is_selected, |row| row.bg(selected_bg))
                    .when(!is_selected, |row| {
                        row.hover(|style| style.bg(themed_rgba(0xffffff10)))
                    })
                    .child(row_icon)
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_base()
                                    .text_color(rgb(p.text))
                                    .truncate()
                                    .child(choice.ui_name.clone()),
                            )
                            .when(
                                !matches!(choice.kind, AppChoiceKind::Executable),
                                |name_column| {
                                    name_column.child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(p.text_muted))
                                            .truncate()
                                            .child(choice.handler_id.clone()),
                                    )
                                },
                            ),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.selected = Some(index);
                        this.error = None;
                        this.notice = None;
                        cx.notify();
                    })),
            );
        }

        let has_selection = self.selected.is_some();
        let mut root = v_flex()
            .id("open-with-root")
            .size_full()
            .track_focus(&self.focus_handle)
            .bg(surface)
            .text_color(rgb(p.text))
            .px(px(22.))
            .pt(px(14.))
            .pb(px(18.))
            .gap(px(10.))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.handle_key_down(event, window, cx);
            }));

        root = root
            .child(
                v_flex()
                    .w_full()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_xl()
                            .font_bold()
                            .text_color(rgb(p.text))
                            .child(self.title.clone()),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(p.text_muted))
                            .truncate()
                            .child(self.subtitle.clone()),
                    ),
            )
            .child(list)
            .when_some(self.notice.clone(), |view, message| {
                view.child(
                    v_flex()
                        .w_full()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(8.))
                        .bg(p.card)
                        .border_1()
                        .border_color(rgb(p.accent))
                        .child(div().text_sm().text_color(rgb(p.text)).child(message))
                        .child(
                            h_flex()
                                .w_full()
                                .justify_end()
                                .gap(px(8.))
                                .child(
                                    Button::new("open-with-notice-close")
                                        .ghost()
                                        .label("关闭")
                                        .on_click(cx.listener(|_, _: &ClickEvent, window, cx| {
                                            window.remove_window();
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("open-with-settings")
                                        .primary()
                                        .label("打开默认应用设置")
                                        .on_click(cx.listener(
                                            |this, _: &ClickEvent, window, cx| {
                                                match win_sysinfo::open_shell_target(
                                                    "ms-settings:defaultapps",
                                                ) {
                                                    Ok(()) => {
                                                        window.remove_window();
                                                        cx.notify();
                                                    }
                                                    Err(code) => {
                                                        this.notice = None;
                                                        this.error = Some(format!(
                                                            "无法打开 Windows 设置（0x{code:08X}）"
                                                        ));
                                                        cx.notify();
                                                    }
                                                }
                                            },
                                        )),
                                ),
                        ),
                )
            })
            .when_some(self.error.clone(), |view, message| {
                view.child(
                    div()
                        .w_full()
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(6.))
                        .bg(themed_rgba(0x7a1f1f33))
                        .text_sm()
                        .text_color(rgb(p.warning))
                        .child(message),
                )
            })
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(10.))
                    .pt(px(4.))
                    .child(
                        Button::new("open-with-browse")
                            .ghost()
                            .label("选择其他应用…")
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.browse_other_app(window, cx);
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("open-with-cancel")
                            .ghost()
                            .label("取消")
                            .on_click(cx.listener(|_, _: &ClickEvent, window, cx| {
                                window.remove_window();
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("open-with-always")
                            .ghost()
                            .label("始终")
                            .disabled(!has_selection)
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.activate(true, window, cx);
                            })),
                    )
                    .child(
                        Button::new("open-with-once")
                            .primary()
                            .label("仅一次")
                            .disabled(!has_selection)
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.activate(false, window, cx);
                            })),
                    ),
            );
        root
    }
}

/// Runs the standalone Open With picker window and exits when it closes.
pub fn run(target: PathBuf) {
    let mut theme = ShellTheme::detect_for(BackdropMode::MicaAlt);
    if theme.policy.mode == SurfaceMode::Solid && theme.variant == ThemeVariant::Dark {
        theme.palette.sidebar = themed_rgb(0x191919);
        theme.palette.surface = themed_rgb(0x191919);
        theme.palette.card = themed_rgb(0x2d2f34);
        theme.palette.card_strong = themed_rgb(0x333333);
        theme.palette.border = themed_rgb(0x3a3a3a);
        theme.palette.text = 0xffffff;
    }
    let policy = theme.policy;
    let palette = theme.palette;
    let dark_titlebar = theme.variant != ThemeVariant::Light;
    let (win_left, win_top, win_w, win_h) =
        win_sysinfo::shell_windows::centered_window_bounds_logical_for_foreground(460.0, 620.0);
    let choices = win_sysinfo::open_with::list_app_choices(&target);
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            winui_core::apply_theme_with(cx, &theme);
            let bounds = Bounds {
                origin: point(px(win_left), px(win_top)),
                size: size(px(win_w), px(win_h)),
            };
            let window_background = policy.window_background();
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_background,
                    titlebar: Some(TitlebarOptions {
                        title: Some("打开方式".into()),
                        appears_transparent: true,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    winui_core::apply_native_titlebar_theme(dark_titlebar);
                    let target_for_picker = target.clone();
                    let choices_for_picker = choices.clone();
                    cx.new(move |cx| {
                        OpenWithPicker::new(
                            target_for_picker,
                            choices_for_picker,
                            palette,
                            window,
                            cx,
                        )
                    })
                },
            )
            .detach_and_log_err(cx);
        });
}

#[cfg(test)]
mod tests {
    use super::parse_open_with_arg;
    use std::path::PathBuf;

    #[test]
    fn parses_open_with_argument_after_flag() {
        let args = vec![
            "win-files.exe".to_string(),
            "--open-with".to_string(),
            r"D:\docs\file.winshellprobe".to_string(),
        ];
        assert_eq!(
            parse_open_with_arg(&args),
            Some(PathBuf::from(r"D:\docs\file.winshellprobe"))
        );
        assert_eq!(parse_open_with_arg(&["win-files.exe".to_string()]), None);
        assert_eq!(
            parse_open_with_arg(&["win-files.exe".to_string(), "--open-with".to_string()]),
            None
        );
    }
}
