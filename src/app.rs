use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme,
    button::{Button, ButtonVariants},
    h_flex, v_flex,
};
use gpui_kit::*;

/// The root view: a home for the automations added over time.
pub struct Automations {
    runs: usize,
}

impl Automations {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        Self { runs: 0 }
    }
}

impl Render for Automations {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_6()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                v_flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_3xl().font_semibold().child("AI Automations"))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("One place for the workflows that do the busywork."),
                    ),
            )
            .child(
                h_flex().gap_3().child(
                    Button::new("try")
                        .primary()
                        .label("Try an automation")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.runs += 1;
                            cx.notify();
                        })),
                ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(match self.runs {
                        0 => "No runs yet.".to_string(),
                        1 => "1 run so far.".to_string(),
                        n => format!("{n} runs so far."),
                    }),
            )
    }
}
