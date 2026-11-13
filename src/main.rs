mod app;

use app::Automations;
use gpui_kit::*;

actions!(ai_automations, [Quit]);

fn main() {
    let app = gpui_kit::application();

    app.run(|cx| {
        gpui_kit::init(cx);

        cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
        cx.on_action(|_: &Quit, cx| cx.quit());

        cx.set_menus(vec![Menu {
            name: "AI Automations".into(),
            items: vec![MenuItem::action("Quit AI Automations", Quit)],
            disabled: false,
        }]);

        let bounds = Bounds::centered(None, size(px(980.), px(680.)), cx);
        gpui_kit::open_window(
            WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some("AI Automations".into()),
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(720.), px(480.))),
                ..Default::default()
            },
            cx,
            |_, cx| cx.new(Automations::new),
        )
        .expect("failed to open the AI Automations window");

        cx.activate(true);
    });
}
