mod app;
mod branding;
mod bridge;
mod engine;
mod model;
mod speaker;
mod ui;
mod views;

use app::Automations;
use branding::APP_NAME;
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;

actions!(automations, [Quit]);

fn main() {
    let app = gpui_kit::application().with_assets(gpui_kit::assets::AllAssets);

    app.run(|cx| {
        gpui_kit::init(cx);

        // Follow the Mac's appearance instead of hard-coding a theme.
        let mode = match cx.window_appearance() {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => ThemeMode::Dark,
            _ => ThemeMode::Light,
        };
        Theme::change(mode, None, cx);

        cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
        cx.on_action(|_: &Quit, cx| {
            bridge::begin_quit();
            cx.quit();
        });

        cx.set_menus(vec![Menu {
            name: APP_NAME.into(),
            items: vec![MenuItem::action(format!("Quit {APP_NAME}"), Quit)],
            disabled: false,
        }]);

        let bounds = Bounds::centered(None, size(px(1280.), px(820.)), cx);
        let (window_handle, _view) = gpui_kit::open_window(
            WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some(APP_NAME.into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(16.), px(18.))),
                }),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(1120.), px(680.))),
                app_owns_titlebar_drag: true,
                ..Default::default()
            },
            cx,
            |_, cx| cx.new(Automations::new),
        )
        .expect("failed to open the app window");

        // Closing the window hides it; the menu bar item brings it back and
        // the event tap / timers keep running in the background.
        window_handle
            .update(cx, |_, window, cx| {
                window.on_window_should_close(cx, |_, _| !bridge::hide_window());
            })
            .expect("failed to install the close behavior");
        bridge::install_menu_bar(APP_NAME);

        cx.activate(true);
    });
}
