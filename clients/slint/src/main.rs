#![cfg_attr(
    all(windows, not(feature = "tray-test")),
    windows_subsystem = "windows"
)]
#[cfg(all(windows, not(target_arch = "x86_64")))]
compile_error!("Rble requires Windows x64.");
#[cfg(not(any(target_os = "macos", windows, feature = "preview")))]
compile_error!("Desktop releases target macOS 26 and Windows 10 22H2 x64 or newer.");
mod checks;
mod controller;
mod media;
mod mentions;
mod messages;
mod movie;
mod platform;
mod players;
mod preferences;
mod presentation;
#[cfg(feature = "preview")]
mod preview;
mod tray;
mod view;
slint::include_modules!();

use controller::{Controller, with_app};
use rble_desktop::{Command, Configuration, Desktop};
use slint::{ComponentHandle, Image, Timer};
use std::{path::PathBuf, time::Duration};
use tray::RbleTray;

#[cfg(windows)]
fn check_version() -> Result<(), &'static str> {
    use windows_sys::Win32::System::SystemInformation::{GetVersionExW, OSVERSIONINFOW};
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: OSVERSIONINFOW is initialized and the manifest opts into Windows 10.
    if unsafe { GetVersionExW(&mut info) } == 0 || info.dwBuildNumber < 19045 {
        return Err("Windows 10 22H2 x64 or newer is required");
    }
    Ok(())
}

#[cfg(windows)]
fn in_game() -> bool {
    use windows_sys::Win32::UI::Shell::{
        QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
    };
    let mut status = 0;
    // SAFETY: a single writable enum. No code is injected into other apps.
    let result = unsafe { SHQueryUserNotificationState(&mut status) };
    result >= 0
        && matches!(
            status,
            QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE
        )
}
fn launch_link(link: slint::SharedString) {
    if !platform::open_link(&link) {
        with_app(|app| app.update_error("无法打开链接，请检查是否已安装对应的应用。"));
    }
}

fn bind_login(app: &LoginWindow) {
    let state = app.global::<State>();
    state.set_apple(cfg!(target_os = "macos"));
    state.on_thumbnail(crate::media::thumbnail::sample);
    state.on_pieces(view::pieces);
    app.global::<Tester>()
        .on_action(|action| with_app(|app| app.check(&action)));
    state.on_update_app(|| with_app(Controller::delivery));
    state.on_defer_update(|| with_app(Controller::defer_update));
    state.on_launch(launch_link);
    let weak = app.as_weak();
    state.on_login(move |username, password, code, mode, remember| {
        let Some(app) = weak.upgrade() else { return };
        let ui = app.global::<State>();
        ui.set_error(false);
        ui.set_message("".into());
        let host = ui.get_host().to_string();
        let command = if mode == 2 {
            Command::Reset {
                host,
                code: code.to_string(),
                password: password.to_string(),
            }
        } else {
            Command::Login {
                host,
                username: username.to_string(),
                password: password.to_string(),
                invite: (mode == 1).then(|| code.to_string()),
                remember,
            }
        };
        with_app(|c| c.dispatch(command));
    });
    state.on_action(|name| with_app(|c| c.action(&name)));
    app.window().on_close_requested(|| {
        with_app(|c| c.check("close"));
        let _ = slint::quit_event_loop();
        slint::CloseRequestResponse::HideWindow
    });
}
fn bind(app: &MainWindow, tray: &RbleTray, overlay: &VoiceWindow) {
    players::install(app);
    media::photos::install(app);
    let ui = app.global::<State>();
    ui.set_apple(cfg!(target_os = "macos"));
    ui.on_thumbnail(crate::media::thumbnail::sample);
    ui.on_pieces(view::pieces);
    ui.on_profile_detail(view::profile_detail);
    ui.on_table_info(|code, tables| {
        use slint::Model;
        tables.iter().find(|t| t.code == code).unwrap_or_default()
    });
    ui.on_open(|panel| with_app(|c| c.open(panel, None)));
    ui.on_browse(|id, key| with_app(|c| c.browse(id, key.parse().ok())));
    ui.on_filter_inbox(|| with_app(|c| c.render_lanes()));
    ui.on_member_list(|instance, expanded| with_app(|c| c.member_list(&instance, expanded)));
    ui.on_join(|id| {
        with_app(|c| {
            c.cancel_return();
            c.dispatch(Command::Join {
                channel: (id >= 0).then_some(id as u32),
            })
        })
    });
    ui.on_inspect(|id| with_app(|c| c.open(4, Some(i64::from(id)))));
    ui.on_action(|name| with_app(|c| c.action(&name)));
    ui.on_press(|down| with_app(|c| c.press(down)));
    ui.on_edit(|nickname, bio| with_app(|c| c.save_profile(nickname.into(), bio.into())));
    ui.on_revoke(|id| with_app(|c| c.dispatch(Command::Revoke { id: id.into() })));
    ui.on_wear(|id, step| with_app(|c| c.wear(&id, step)));
    ui.on_audio(|| with_app(Controller::configure));
    ui.on_tune(|| with_app(Controller::tune));
    ui.on_volume(|user, value| {
        with_app(|c| {
            c.dispatch(Command::Level {
                member: user as u32,
                percent: value.clamp(0, 200) as u16,
            })
        })
    });
    ui.on_shortcut(|id| with_app(|c| c.change_hotkey(id)));
    ui.on_float_window(|visible| with_app(|c| c.float(visible)));
    ui.on_picture(media::picture);
    ui.on_gallery(media::photos::sequence);
    ui.on_fetch(media::fetch);
    ui.on_patches(crate::media::ornaments::patches);
    ui.on_skin(media::ornaments::get);
    ui.on_load_skin(media::ornaments::request);
    ui.on_choose(media::choose);
    ui.on_library(controller::library::action);
    ui.on_file(|op, value| with_app(|app| app.file(&op, &value)));
    ui.on_submit(|| with_app(Controller::send));
    ui.on_search(|term| with_app(|app| app.search(&term)));
    ui.on_contact(|key| with_app(|app| app.contact(&key)));
    ui.on_typing(|anchor, cursor| {
        let _ = slint::invoke_from_event_loop(move || with_app(|app| app.typing(anchor, cursor)));
    });
    ui.on_mark(|op, value, anchor, cursor| {
        let mut range = EditRange { anchor, cursor };
        with_app(|app| app.mark(&op, &value, &mut range));
        range
    });
    ui.on_paste_image(media::paste_image);
    ui.on_post(|op, id| {
        if op == "seen" || op == "older" {
            let _ = slint::invoke_from_event_loop(move || with_app(|c| c.post(&op, &id)));
        } else {
            with_app(|c| c.post(&op, &id));
        }
    });
    ui.on_update_app(|| with_app(Controller::delivery));
    ui.on_defer_update(|| with_app(Controller::defer_update));
    ui.on_launch(launch_link);
    ui.on_copy_link(|url| {
        #[cfg(any(windows, target_os = "macos"))]
        if !url.is_empty()
            && arboard::Clipboard::new()
                .and_then(|mut board| board.set_text(url.to_string()))
                .is_err()
        {
            with_app(|app| app.update_error("无法复制链接，请重试。"));
        }
    });
    ui.on_emoji(|s| with_app(|c| c.emoji(&s)));
    overlay
        .global::<State>()
        .set_apple(cfg!(target_os = "macos"));
    let floating = overlay.global::<State>();
    controller::management::bind_calls(&ui, false);
    controller::management::bind_calls(&floating, true);
    floating.on_thumbnail(crate::media::thumbnail::sample);
    floating.on_pieces(view::pieces);
    floating.on_skin(media::ornaments::get);
    floating.on_load_skin(media::ornaments::request);
    floating.on_contact(|key| with_app(|app| app.floating_contact(&key)));
    overlay.on_action(|name| {
        with_app(|c| match name.as_str() {
            "close" => c.float(false),
            "expand" => c.expand_float(),
            "chat" => c.open_voice_chat(),
            _ => c.action(&name),
        })
    });
    overlay.window().on_close_requested(|| {
        Timer::single_shot(Duration::ZERO, || with_app(|c| c.float(false)));
        slint::CloseRequestResponse::KeepWindowShown
    });
    tray.on_restore(|| {
        // On Windows a tray click originates inside the notification area's
        // window procedure, outside winit's normal dispatch. Wake the loop
        // explicitly so even a fully idle tray can recreate the UI.
        let _ = slint::invoke_from_event_loop(|| with_app(Controller::show));
    });
    tray.on_toggle_float(|| {
        let _ = slint::invoke_from_event_loop(|| with_app(|c| c.toggle_float()));
    });
    tray.on_mute(|| with_app(|c| c.action("mute")));
    tray.on_leave(|| with_app(|c| c.action("leave")));
    tray.on_quit(|| {
        let _ = slint::quit_event_loop();
    });
}
fn configuration() -> std::io::Result<Configuration> {
    if cfg!(feature = "tray-test") {
        // No account, OS vault, network or display GPU is required in CI.
        let directory = std::env::temp_dir().join(format!("rble-tray-{}", std::process::id()));
        std::fs::create_dir(&directory)?;
        return Ok(Configuration {
            directory,
            loopback_ca: Some(Vec::new()),
        });
    }
    #[cfg(feature = "preview")]
    if let Some(root) = std::env::var_os("RBLE_LOCAL_TEST") {
        let dir = PathBuf::from(root);
        return Ok(Configuration {
            directory: dir.join("client-slint"),
            loopback_ca: Some(std::fs::read(dir.join("certificates/ca.pem"))?),
        });
    }
    #[cfg(target_os = "macos")]
    let base = PathBuf::from(std::env::var_os("HOME").ok_or(std::io::ErrorKind::NotFound)?)
        .join("Library/Application Support");
    #[cfg(not(target_os = "macos"))]
    let base = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(std::io::ErrorKind::NotFound)?);
    Ok(Configuration::local(base.join("Rble")))
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(windows)]
    check_version()?;
    // SAFETY: before Slint, networking or audio creates other threads.
    unsafe {
        std::env::set_var("SLINT_DESTROY_WINDOW_ON_HIDE", "1");
        // Let Slint dispatch context menus without a nested OS menu event loop.
        std::env::set_var("SLINT_NO_MUDA", "1");
        #[cfg(windows)]
        std::env::set_var("WGPU_BACKEND", "dx12");
        #[cfg(target_os = "macos")]
        std::env::set_var("WGPU_BACKEND", "metal");
    }
    #[cfg(windows)]
    let _notifications = mentions::notifications();
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name(
            if cfg!(feature = "tray-test") {
                "software"
            } else {
                "femtovg-wgpu"
            }
            .into(),
        )
        .select()?;
    let login = LoginWindow::new()?;
    let app = MainWindow::new()?;
    let overlay = VoiceWindow::new()?;
    let tray = RbleTray::new()?;
    tray.set_bird(Image::load_from_svg_data(include_bytes!(
        "../../assets/rble.svg"
    ))?);
    bind_login(&login);
    bind(&app, &tray, &overlay);
    #[cfg(feature = "preview")]
    if let Some(directory) = std::env::var_os("RBLE_PREVIEW_DIR") {
        let directory = PathBuf::from(directory);
        preferences::install(&app, &login, &overlay, &directory.join("local-preferences"));
        return preview::render(login, app, overlay, directory);
    }
    platform::Shortcut::listen();
    let config = configuration()?;
    preferences::install(&app, &login, &overlay, &config.directory);
    let build = env!("RBLE_DESKTOP_BUILD")
        .parse::<u32>()
        .expect("desktop build");
    let desktop = Desktop::start_with_cache(config, None, build, |event| {
        let _ = slint::invoke_from_event_loop(move || with_app(|c| c.update(event)));
    })
    .map_err(|_| "unable to start Rble")?;
    Controller::install(desktop, &login, &app, &tray, &overlay);
    #[cfg(windows)]
    let timer = Timer::default();
    #[cfg(windows)]
    timer.start(slint::TimerMode::Repeated, Duration::from_secs(2), || {
        with_app(|c| c.game(in_game()))
    });
    tray.show()?;
    login.show()?;
    #[cfg(feature = "preview")]
    let _smoke = preview::smoke(&app, &login)?;
    #[cfg(feature = "tray-test")]
    let _tray_smoke = controller::tray_test::start(&app, &login, &tray);
    slint::run_event_loop_until_quit()?;
    controller::shutdown();
    tray.hide()?;
    overlay.hide()?;
    app.hide()?;
    login.hide()?;
    Ok(())
}
