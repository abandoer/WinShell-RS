use gpui_kit::base::StyledExt;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

const MATERIALS: &[(&str, &str, WindowBackgroundAppearance)] = &[
    (
        "mica-alt",
        "Mica Alt (DWMSBT_TABBEDWINDOW)",
        WindowBackgroundAppearance::MicaAltBackdrop,
    ),
    (
        "mica",
        "Mica (DWMSBT_MAINWINDOW)",
        WindowBackgroundAppearance::MicaBackdrop,
    ),
    (
        "blurred",
        "Acrylic / Blurred",
        WindowBackgroundAppearance::Blurred,
    ),
    (
        "transparent",
        "Transparent",
        WindowBackgroundAppearance::Transparent,
    ),
    ("opaque", "Opaque", WindowBackgroundAppearance::Opaque),
];

struct MaterialPreview {
    label: &'static str,
}

impl Render for MaterialPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let surface = rgba(0xffffff14);
        let surface_strong = rgba(0xffffff1f);
        let border = rgba(0xffffff26);
        let text: u32 = 0xf3f3f3;
        let muted: u32 = 0xa8a8a8;

        div()
            .size_full()
            .flex()
            .flex_col()
            // No solid background: the DWM material must show through the window surface.
            .text_color(rgb(text))
            .p_4()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .bg(surface)
                    .border_1()
                    .border_color(border)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(div().text_lg().font_semibold().child("win-shell-rs · GPUI Kit material spike"))
                            .child(div().text_sm().text_color(rgb(muted)).child(self.label)),
                    )
                    .child(
                        div()
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(rgba(0x60cdff33))
                            .text_sm()
                            .child("Phase 0"),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .gap_4()
                    .min_h_0()
                    .child(
                        // Sidebar card: semi-transparent surface, semi-transparent cards in main area.
                        div()
                            .w(px(220.))
                            .h_full()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .p_3()
                            .rounded_lg()
                            .bg(surface)
                            .border_1()
                            .border_color(border)
                            .child(div().text_sm().text_color(rgb(muted)).child("NAVIGATION"))
                            .children(["Mica Alt", "Mica", "Acrylic", "Transparent"].into_iter().enumerate().map(|(i, name)| {
                                div()
                                    .px_3()
                                    .py_2()
                                    .rounded_md()
                                    .when(i == 0, |d| d.bg(rgba(0xffffff1f)))
                                    .child(name)
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .p_3()
                                    .rounded_lg()
                                    .bg(surface)
                                    .border_1()
                                    .border_color(border)
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(div().text_base().font_semibold().child("DWM material integration"))
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(rgb(muted))
                                            .child("This panel uses a translucent Fluent surface; the material behind it comes from DWM."),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_row()
                                    .gap_3()
                                    .children(["Tasks", "Performance", "Folders"].into_iter().map(|name| {
                                        div()
                                            .flex_1()
                                            .p_3()
                                            .rounded_lg()
                                            .bg(surface_strong)
                                            .border_1()
                                            .border_color(border)
                                            .flex()
                                            .flex_col()
                                            .justify_between()
                                            .child(div().text_sm().text_color(rgb(muted)).child(name))
                                            .child(div().text_2xl().font_semibold().child("42%"))
                                    })),
                            ),
                    ),
            )
    }
}

fn main() {
    let (arg, label) = match std::env::args().nth(1).as_deref() {
        Some(a) if a.eq_ignore_ascii_case("mica") => {
            (WindowBackgroundAppearance::MicaBackdrop, MATERIALS[1].1)
        }
        Some(a) if a.eq_ignore_ascii_case("blurred") || a.eq_ignore_ascii_case("acrylic") => {
            (WindowBackgroundAppearance::Blurred, MATERIALS[2].1)
        }
        Some(a) if a.eq_ignore_ascii_case("transparent") => {
            (WindowBackgroundAppearance::Transparent, MATERIALS[3].1)
        }
        Some(a) if a.eq_ignore_ascii_case("opaque") => {
            (WindowBackgroundAppearance::Opaque, MATERIALS[4].1)
        }
        _ => (WindowBackgroundAppearance::MicaAltBackdrop, MATERIALS[0].1),
    };

    let window_background = arg;

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            // GPUI Kit's Root plugin paints `theme.tokens.background` over the whole
            // window surface, which would hide the DWM material. Make that surface
            // transparent so the Mica/acrylic backdrop shows through.
            gpui_kit::component::Theme::global_mut(cx).tokens.background =
                gpui_kit::hsla(0.0, 0.0, 0.0, 0.0).into();
            let bounds = Bounds::centered(None, size(px(900.), px(560.)), cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_background,
                    titlebar: Some(TitlebarOptions {
                        title: Some("win-shell-rs · GPUI material spike".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                move |_, cx| cx.new(|_| MaterialPreview { label }),
            )
            .detach_and_log_err(cx);
        });
}
