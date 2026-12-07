mod app;
mod branding;
mod bridge;
mod engine;
mod microphone;
mod model;
mod speaker;
mod ui;
mod views;

use app::Automations;
use branding::APP_NAME;
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;
use model::Store;

actions!(automations, [Quit, HideWindow]);

fn system_theme_mode(appearance: WindowAppearance) -> ThemeMode {
    match appearance {
        WindowAppearance::Dark | WindowAppearance::VibrantDark => ThemeMode::Dark,
        _ => ThemeMode::Light,
    }
}

fn main() {
    let store = Store::load();
    let launch_in_menu_bar = store.launch_in_menu_bar;
    let may_launch_in_menu_bar = launch_in_menu_bar
        && (bridge::launch_at_login().enabled
            || std::env::var_os("MB_LAUNCHED_AT_LOGIN").as_deref()
                == Some(std::ffi::OsStr::new("1")));

    let mut app = gpui_kit::application().with_assets(gpui_kit::assets::AllAssets);
    if may_launch_in_menu_bar {
        // Start with the accessory policy before NSApplication runs so a login
        // launch never flashes a Dock icon. Manual launches switch back to
        // regular inside did_finish_launching below.
        app = app.with_windowing(WindowingRequest::Headless);
    }
    app.on_reopen(|_| {
        bridge::open_window();
    });

    app.run(move |cx| {
        // Inspect the initial open-application Apple Event synchronously before
        // opening any window so we know whether macOS started us at login.
        let start_in_menu_bar = launch_in_menu_bar && bridge::launched_at_login();
        if start_in_menu_bar {
            if !may_launch_in_menu_bar {
                bridge::set_activation_policy(false);
            }
        } else if may_launch_in_menu_bar {
            bridge::set_activation_policy(true);
        }

        gpui_kit::init(cx);

        // Follow the Mac's appearance instead of hard-coding a theme.
        Theme::change(system_theme_mode(cx.window_appearance()), None, cx);

        cx.bind_keys([
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-w", HideWindow, None),
        ]);
        cx.on_action(|_: &Quit, cx| {
            microphone::shutdown_sync();
            bridge::begin_quit();
            cx.quit();
        });
        cx.on_action(|_: &HideWindow, _| {
            bridge::hide_window();
        });

        cx.set_menus(vec![Menu {
            name: APP_NAME.into(),
            items: vec![MenuItem::action(format!("Quit {APP_NAME}"), Quit)],
            disabled: false,
        }]);

        let bounds = Bounds::centered(None, size(px(1280.), px(820.)), cx);
        let (window_handle, view) = gpui_kit::open_window(
            WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some(APP_NAME.into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(16.), px(18.))),
                }),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(1120.), px(680.))),
                app_owns_titlebar_drag: true,
                show: !start_in_menu_bar,
                focus: !start_in_menu_bar,
                ..Default::default()
            },
            cx,
            |_, cx| cx.new(|cx| Automations::new(store, cx)),
        )
        .expect("failed to open the app window");

        // Closing the window hides it; the menu bar item brings it back and
        // the event tap / timers keep running in the background.
        window_handle
            .update(cx, |_, window, cx| {
                window.on_window_should_close(cx, |_, _| !bridge::hide_window());
            })
            .expect("failed to install the close behavior");

        // Keep the theme in sync while the app is open, not only at launch.
        let appearance_subscription = window_handle
            .update(cx, |_, window, _| {
                window.observe_window_appearance(|window, cx| {
                    Theme::change(system_theme_mode(window.appearance()), Some(window), cx);
                })
            })
            .expect("failed to install the appearance observer");
        view.update(cx, |view, _| {
            view.set_appearance_subscription(appearance_subscription);
        });

        bridge::install_menu_bar(APP_NAME);

        if !start_in_menu_bar {
            cx.activate(true);
        }
    });
}
