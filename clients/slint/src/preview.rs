//! Development-only snapshots using the actual Slint application and GPU renderer.
mod photos;
use crate::{Lane, LoginWindow, MainWindow, Member, State, VoiceWindow};
use slint::{ComponentHandle, ModelRc, Timer, VecModel};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

fn snapshot(app: &impl ComponentHandle, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let pixels = app.window().take_snapshot()?;
    let mut png = png::Encoder::new(
        std::fs::File::create(path)?,
        pixels.width(),
        pixels.height(),
    );
    png.set_compression(png::Compression::Fastest);
    png.set_filter(png::Filter::NoFilter);
    png.set_color(png::ColorType::Rgba);
    png.set_depth(png::BitDepth::Eight);
    png.write_header()?.write_image_data(pixels.as_bytes())?;
    Ok(())
}
pub fn render(
    login: LoginWindow,
    app: MainWindow,
    overlay: VoiceWindow,
    directory: PathBuf,
) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(&directory)?;
    if std::env::var_os("RBLE_PREVIEW_COMPACT").is_some() {
        app.window().set_size(slint::LogicalSize::new(964., 626.));
    }
    app.show()?;
    #[cfg(any(windows, target_os = "macos"))]
    if std::env::var_os("RBLE_PREVIEW_EMBED").is_some() {
        use slint::Model;
        let ui = app.global::<State>();
        ui.set_painting(true);
        ui.set_signed_in(true);
        ui.set_online(true);
        ui.set_may_browse(true);
        ui.set_browsing(1);
        ui.set_destination("视频消息测试".into());
        sample_links(&ui);
        let video = ui
            .get_posts()
            .iter()
            .find(|p| p.players.row_count() == 1)
            .unwrap();
        let mut rows = Vec::with_capacity(25);
        for i in 0..24 {
            let mut row = ui.get_posts().row_data(0).unwrap();
            row.key = format!("sample-{i}").into();
            row.day = "".into();
            rows.push(row);
        }
        rows.push(video);
        ui.set_posts(ModelRc::new(VecModel::from(rows)));
        ui.set_scroll_request(ui.get_scroll_request() + 1);
        slint::run_event_loop()?;
        return Ok(());
    }
    if std::env::var_os("RBLE_PREVIEW_NAVIGATION").is_some() {
        let check = navigation(&app, directory);
        slint::run_event_loop()?;
        drop(check);
        return Ok(());
    }
    if std::env::var_os("RBLE_PREVIEW_HINTS").is_some() {
        let probe = hover(&app, directory);
        slint::run_event_loop()?;
        drop(probe);
        return Ok(());
    }
    login.show()?;
    overlay.set_channel("一起打游戏 🎮".into());
    overlay.set_speaker("摩卡 👩‍💻".into());
    overlay.set_active(true);
    overlay.set_muted(true);
    overlay
        .global::<State>()
        .set_apple(cfg!(target_os = "macos") && std::env::var_os("RBLE_PREVIEW_WINDOWS").is_none());
    crate::presentation::show_overlay(&overlay)?;
    let admin = crate::AdminWindow::new()?;
    if std::env::var_os("RBLE_PREVIEW_COMPACT").is_some() {
        admin
            .window()
            .set_size(slint::LogicalSize::new(1000., 650.));
    }
    let apple = cfg!(target_os = "macos") && std::env::var_os("RBLE_PREVIEW_WINDOWS").is_none();
    admin
        .global::<State>()
        .set_theme_font(app.global::<State>().get_theme_font());
    admin.global::<State>().set_apple(apple);
    login.global::<State>().set_apple(apple);
    app.global::<State>().set_apple(apple);
    admin.show()?;
    capture_when_ready(login, app, overlay, admin, directory, 24);
    slint::run_event_loop()?;
    Ok(())
}

// Exercise real pointer delivery and capture painted pixels. In particular,
// a tooltip that becomes a pointer target must not strand the button.
fn hover(app: &MainWindow, dir: PathBuf) -> Timer {
    use slint::platform::{PointerEventButton, WindowEvent};
    let timer = Timer::default();
    let app = app.clone_strong();
    let ui = app.global::<State>();
    ui.set_apple(false);
    ui.set_signed_in(true);
    ui.set_painting(true);
    ui.set_online(true);
    ui.set_panel(5);
    ui.set_ptt(true);
    ui.set_hotkey_ready(true);
    ui.set_audio_devices_loaded(true);
    ui.set_username("lark".into());
    ui.set_nickname("云雀 🐣".into());
    ui.set_initial("云".into());
    let step = std::cell::Cell::new(0);
    let last_event = std::cell::Cell::new(std::time::Instant::now());
    let clicked = std::rc::Rc::new(std::cell::Cell::new(false));
    let pressed = clicked.clone();
    ui.on_action(move |v| {
        if v == "minimize" {
            pressed.set(true);
        }
    });
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(300),
        move || {
            // A synchronous GPU readback can take longer than a tick. Measure
            // from the last dispatched event, not the start of that frame.
            if last_event.get().elapsed() < Duration::from_millis(240) {
                return;
            }
            let w = app.window();
            let width = w.size().to_logical(w.scale_factor()).width;
            let position = slint::LogicalPosition::new(width - 107., 17.);
            // Count the panel color in logical coordinates, independent of
            // text rasterization and monitor scale. Ignore other dark labels.
            let visible = |x: f32, y: f32, dx: f32, dy: f32| {
                let frame = w.take_snapshot().unwrap();
                let scale = w.scale_factor();
                let px = |v: f32| (v * scale) as usize;
                let filled = frame
                    .as_bytes()
                    .chunks_exact(frame.width() as usize * 4)
                    .skip(px(y))
                    .take(px(dy))
                    .map(|line| {
                        line.as_chunks::<4>()
                            .0
                            .iter()
                            .skip(px(x))
                            .take(px(dx))
                            .filter(|p| {
                                p[0].abs_diff(44) < 5
                                    && p[1].abs_diff(50) < 5
                                    && p[2].abs_diff(82) < 5
                            })
                            .count()
                    })
                    .sum::<usize>();
                filled > px(20.) * px(20.)
            };
            let title_hint = || visible(width - 160., 35., 160., 50.);
            match step.get() {
                0 => w.dispatch_event(WindowEvent::PointerMoved { position }),
                1 => {
                    snapshot(&app, &dir.join("windows-hint.png")).unwrap();
                    assert!(title_hint(), "hover hint did not appear");
                    let button = PointerEventButton::Left;
                    w.dispatch_event(WindowEvent::PointerPressed { position, button });
                    w.dispatch_event(WindowEvent::PointerReleased { position, button });
                    assert!(clicked.get(), "hint blocked click");
                    w.dispatch_event(WindowEvent::PointerExited);
                }
                2 => {
                    snapshot(&app, &dir.join("windows-hint-exit.png")).unwrap();
                    assert!(!title_hint(), "hover hint did not dismiss");
                    // Check a multiline explanation on the standard desktop layout.
                    w.dispatch_event(WindowEvent::PointerMoved {
                        position: slint::LogicalPosition::new(675., 213.),
                    });
                }
                3 => {
                    snapshot(&app, &dir.join("windows-help.png")).unwrap();
                    assert!(visible(522., 239., 302., 62.), "settings hint is missing");
                    w.dispatch_event(WindowEvent::PointerMoved { position });
                }
                4 => {
                    assert!(title_hint(), "hover target did not change");
                    assert!(!visible(522., 239., 302., 62.), "stale settings hint");
                    eprintln!("PASS title and settings hints, click through, exit and retarget");
                    let _ = slint::quit_event_loop();
                }
                _ => (),
            }
            last_event.set(std::time::Instant::now());
            step.set(step.get() + 1);
        },
    );
    timer
}

// On a cold GPU the first swapchain may not exist for several frames.
// Only the preview tool retries. The application has no redraw timer.
fn capture_when_ready(
    login: LoginWindow,
    app: MainWindow,
    overlay: VoiceWindow,
    admin: crate::AdminWindow,
    directory: PathBuf,
    retries: u8,
) {
    Timer::single_shot(Duration::from_millis(250), move || {
        if retries > 0
            && [
                app.window(),
                login.window(),
                overlay.window(),
                admin.window(),
            ]
            .iter()
            .any(|window| window.take_snapshot().is_err())
        {
            capture_when_ready(login, app, overlay, admin, directory, retries - 1);
            return;
        }
        let result = (|| -> Result<(), Box<dyn std::error::Error>> {
            let ui = app.global::<State>();
            if std::env::var_os("RBLE_PREVIEW_STUDIO_ONLY").is_some() {
                return studio_examples(&admin, &directory);
            }
            snapshot(&overlay, &directory.join("windows-overlay.png"))?;
            snapshot(&login, &directory.join("windows-login.png"))?;
            let prompt = login.global::<State>();
            prompt.set_update_open(true);
            prompt.set_update_version("0.2.0 · 预览版 16".into());
            prompt.set_update_note("正在下载更新 · 65%".into());
            prompt.set_updating(true);
            prompt.set_update_progress(65);
            snapshot(&login, &directory.join("windows-update-progress.png"))?;
            prompt.set_updating(false);
            prompt.set_update_open(false);
            let check = login.global::<crate::Tester>();
            check.set_opened(true);
            snapshot(&login, &directory.join("windows-check.png"))?;
            let value = |text: &str| crate::Reading {
                ok: true,
                text: text.into(),
            };
            check.set_accounts(value("168 ms"));
            check.set_voice(value("152 ms"));
            check.set_udp(value("32 ms"));
            check.set_status("正在录音".into());
            check.set_level(66);
            check.set_listening(true);
            check.set_progress(42);
            snapshot(&login, &directory.join("windows-listen.png"))?;
            check.set_opened(false);
            let form = login.global::<State>();
            form.set_login_mode(1);
            snapshot(&login, &directory.join("windows-register.png"))?;
            form.set_error(true);
            form.set_message("邀请码无效、已过期或已用完。".into());
            snapshot(&login, &directory.join("windows-register-error.png"))?;
            form.set_login_mode(2);
            form.set_message("".into());
            form.set_error(false);
            snapshot(&login, &directory.join("windows-reset.png"))?;
            ui.set_signed_in(true);
            ui.set_connected(true);
            ui.set_online(true);
            ui.set_username("lark".into());
            ui.set_nickname("云雀 🐣".into());
            ui.set_level("Lv.7 · 52 XP".into());
            ui.set_phase("connected".into());
            ui.set_current(1);
            ui.set_browsing(1);
            ui.set_may_browse(true);
            ui.set_may_join(true);
            ui.set_destination("一起打游戏".into());
            ui.set_destination_avatar("🎮".into());
            ui.set_voice_speaker("摩卡 👩‍💻".into());
            ui.set_udp(true);
            ui.set_playback("接收端补帧 0.12%     已回收积压 28 ms".into());
            ui.set_driver("采集 5.3 ms     播放 10.7 ms     设备缓冲异常 0 次".into());
            ui.set_local_drops("本机队列丢包     发送 0     接收 0".into());
            ui.set_quality("UDP 往返 21 ms     上行丢包 0.0%     自动回退 0 次".into());
            ui.set_channel_name("一起打游戏 🎮".into());
            ui.set_can_manage(true);
            ui.set_can_admin(true);
            ui.set_emojis(crate::messages::emoji_list());
            ui.set_lanes(ModelRc::new(VecModel::from(vec![
                Lane {
                    id: -1,
                    label: "社区".into(),
                    heading: true,
                    ..Default::default()
                },
                Lane {
                    label: "主频道".into(),
                    hint: "云雀 · 晚间联赛报名".into(),
                    activity: "20:12".into(),
                    unread: 3,
                    avatar: "🏠".into(),
                    enter: true,
                    browse: true,
                    ..Lane::default()
                },
                Lane {
                    id: -1,
                    label: "游戏与语音".into(),
                    heading: true,
                    ..Default::default()
                },
                Lane {
                    id: 1,
                    label: "一起打游戏".into(),
                    hint: "云雀、摩卡".into(),
                    people: ModelRc::new(VecModel::from(vec![Member {
                        id: 2,
                        name: "摩卡 👩‍💻".into(),
                        letter: "摩".into(),
                        ..Default::default()
                    }])),
                    activity: "19:45".into(),
                    avatar: "🎮".into(),
                    depth: 0,
                    enter: true,
                    browse: true,
                    count: 1,
                    ..Default::default()
                },
                Lane {
                    id: 2_000_000_000,
                    forum: true,
                    browse: true,
                    label: "战术讨论".into(),
                    hint: "周末联赛".into(),
                    activity: "昨天".into(),
                    draft: true,
                    ..Default::default()
                },
                Lane {
                    id: 3,
                    enter: true,
                    browse: true,
                    label: "闲聊".into(),
                    hint: "晚上好！".into(),
                    avatar: "☕".into(),
                    ..Default::default()
                },
                Lane {
                    id: 2,
                    voice_only: true,
                    label: "自习室".into(),
                    hint: "纯语音".into(),
                    depth: 0,
                    enter: true,
                    browse: true,
                    count: 0,
                    ..Default::default()
                },
                Lane {
                    id: -1,
                    label: "私聊".into(),
                    heading: true,
                    ..Default::default()
                },
                Lane {
                    id: 2_100_000_000,
                    direct: true,
                    peer: "3".into(),
                    peer_away: true,
                    label: "远山".into(),
                    initial: "远".into(),
                    activity: "18:54".into(),
                    hint: "一起排练吗？".into(),
                    unread: 2,
                    browse: true,
                    ..Default::default()
                },
            ])));
            ui.set_unread_channels(3);
            ui.set_members(ModelRc::new(VecModel::from(vec![
                Member {
                    id: 1,
                    user_id: 1,
                    platform: "macos".into(),
                    labels: crate::view::labels(&sample_equipment(1)),
                    name: "云雀 🐣".into(),
                    letter: "云".into(),
                    username: "lark".into(),
                    location: "🇨🇳 广东·广州".into(),
                    muted: true,
                    mine: true,
                    level: "    Lv.7".into(),
                    ..Member::default()
                },
                Member {
                    id: 2,
                    user_id: 2,
                    can_moderate: true,
                    picture: "9/1".into(),
                    platform: "windows".into(),
                    labels: crate::view::labels(&sample_equipment(2)),
                    name: "摩卡 👩‍💻".into(),
                    letter: "摩".into(),
                    username: "mocha".into(),
                    location: "🇨🇳 北京市".into(),
                    talking: true,
                    level: "    Lv.4".into(),
                    ..Member::default()
                },
                Member {
                    id: 3,
                    user_id: 3,
                    name: "远山".into(),
                    letter: "远".into(),
                    username: "hill".into(),
                    location: "🇨🇳 广东·广州".into(),
                    level: "    Lv.8".into(),
                    away: true,
                    muted: true,
                    platform: "windows".into(),
                    ..Member::default()
                },
            ])));
            ui.set_voice_people(ui.get_members());
            ui.set_unread_direct(2);
            overlay.set_people(ui.get_members());
            let attendees = slint::Model::row_count(&ui.get_members());
            overlay.set_detail(format!("{attendees} 人 · 21:03 加入").into());
            overlay.set_recent(ModelRc::new(VecModel::from(
                [
                    ("摩卡 👩‍💻", "等我两分钟，马上来！"),
                    ("云雀 🐣", "[图片]"),
                    ("摩卡 👩‍💻", "看到了，我们去东边集合吧。"),
                ]
                .into_iter()
                .map(|(name, text)| crate::ListRow {
                    title: name.into(),
                    subtitle: text.into(),
                    ..Default::default()
                })
                .collect::<Vec<_>>(),
            )));
            overlay.set_chat_available(true);
            overlay.set_expanded(true);
            crate::presentation::size_overlay(&overlay);
            sample_badges(&ui)?;
            ui.set_painting(true);
            ui.set_media_ready(true);
            ui.set_upload_avatar(true);
            ui.set_initial("云".into());
            sample_chat(&ui);
            if std::env::var_os("RBLE_PREVIEW_TABLES").is_some() {
                let mut sample = sample_chat(&ui);
                sample.pins.clear();
                sample.channel.profile.announcement.clear();
                sample.messages.truncate(2);
                for (n, entry) in sample.messages.iter_mut().enumerate() {
                    let (code, game, host, seats, phase) = if n == 0 {
                        ("AB2", "国标麻将", "云雀", "3/4", "waiting")
                    } else {
                        ("XYZ", "五子棋", "摩卡", "2/2", "playing")
                    };
                    entry.pinned = false;
                    entry.quote = None;
                    let raw = format!("https://rble.example/?room={code}");
                    let content = entry.content.as_mut().unwrap();
                    content.text = raw.clone();
                    content.runs = vec![rble_desktop::chat::Run {
                        table: Some(code.into()),
                        text: raw.clone(),
                        url: Some(raw),
                        ..Default::default()
                    }];
                    crate::messages::update_table(
                        &ui,
                        rble_desktop::tables::Table {
                            code: code.into(),
                            game: game.into(),
                            host: host.into(),
                            seats: seats.into(),
                            state: phase,
                            target: String::new(),
                        },
                    );
                }
                crate::messages::display(&ui, &sample, 1, &[]);
                snapshot(&app, &directory.join("table-invites.png"))?;
                return Ok(());
            }
            snapshot(&app, &directory.join("windows-room.png"))?;
            if std::env::var_os("RBLE_PREVIEW_LAYOUT").is_some() {
                use slint::Model;
                let lanes = ui.get_lanes();
                let mut live = lanes.row_data(3).unwrap();
                live.folded = true;
                lanes.set_row_data(3, live.clone());
                let mut other = lanes.row_data(5).unwrap();
                let saved = other.clone();
                other.folded = true;
                other.count = 7;
                other.people = ModelRc::new(VecModel::from(vec![
                    Member {
                        picture: "8/1".into(),
                        ..Default::default()
                    },
                    Member {
                        picture: "9/1".into(),
                        ..Default::default()
                    },
                    Member {
                        letter: "辰".into(),
                        ..Default::default()
                    },
                    Member {
                        picture: "7/1".into(),
                        ..Default::default()
                    },
                    Member {
                        picture: "6/1".into(),
                        ..Default::default()
                    },
                    Member {
                        letter: "禾".into(),
                        ..Default::default()
                    },
                    Member {
                        letter: "夜".into(),
                        ..Default::default()
                    },
                ]));
                lanes.set_row_data(5, other);
                snapshot(&app, &directory.join("windows-folded.png"))?;
                ui.set_channels_width(368);
                snapshot(&app, &directory.join("windows-folded-wide.png"))?;
                ui.set_channels_width(266);
                live.folded = false;
                lanes.set_row_data(3, live);
                lanes.set_row_data(5, saved);
                let apple = ui.get_apple();
                ui.set_apple(true);
                ui.set_dock_width(162);
                ui.set_channels_width(281);
                snapshot(&app, &directory.join("mac-expanded.png"))?;
                ui.set_dock_width(68);
                ui.set_channels_width(266);
                ui.set_apple(apple);
                let hover = slint::LogicalPosition::new(515., 156.);
                app.window()
                    .dispatch_event(slint::platform::WindowEvent::PointerMoved { position: hover });
                snapshot(&app, &directory.join("windows-mention-name.png"))?;
                app.window()
                    .dispatch_event(slint::platform::WindowEvent::PointerExited);
                // Local synthetic values only. Never hand a demo action to the OS.
                sample_links(&ui);
                snapshot(&app, &directory.join("windows-links.png"))?;
                preview_link(&app, &directory)?;
                let mut example = sample_chat(&ui);
                let content = example.messages[0].content.as_mut().unwrap();
                content.runs[0].text = rble_desktop::links::UU_LABEL.into();
                content.runs[0].assist = Some(rble_desktop::chat::RemoteInvite {
                    device: "000000000".into(),
                    code: String::new(),
                    url: "https://rble.example/".into(),
                });
                example.pins.clear();
                example.messages[0].pinned = false;
                example.messages[1].quote = None;
                example.channel.profile.announcement.clear();
                crate::messages::display(&ui, &example, 1, &[]);
                snapshot(&app, &directory.join("windows-assist.png"))?;
                sample_chat(&ui);
                ui.set_panel(1);
                snapshot(&app, &directory.join("windows-profile.png"))?;
                ui.set_panel(0);
                ui.set_details(true);
                snapshot(&app, &directory.join("windows-details.png"))?;
                ui.set_details(false);
                ui.set_card(crate::Member {
                    name: "远山".into(),
                    letter: "远".into(),
                    away: true,
                    level: "Lv.8".into(),
                    location: "🇨🇳 广东·广州".into(),
                    platform: "windows".into(),
                    labels: crate::view::labels(&sample_equipment(2)),
                    ..Default::default()
                });
                ui.set_card_id("3".into());
                ui.set_card_version("win-0.2.0(22)".into());
                ui.invoke_profile("3".into(), 116., 297., 28.);
                ui.set_card_open(true);
                snapshot(&app, &directory.join("windows-member-card.png"))?;
                let other = ui.get_card();
                ui.set_card(crate::Member {
                    name: ui.get_nickname(),
                    letter: ui.get_initial(),
                    mine: true,
                    level: "Lv.7".into(),
                    location: "广东·广州".into(),
                    platform: "windows".into(),
                    labels: crate::view::labels(&sample_equipment(1)),
                    ..Default::default()
                });
                ui.invoke_profile("self".into(), 1100., 672., 36.);
                snapshot(&app, &directory.join("windows-own-card.png"))?;
                ui.invoke_profile("3".into(), 116., 297., 28.);
                ui.set_card(other);
                let mut sample = ui.get_card();
                sample.labels.profile = "45/1".into();
                sample.labels.profile_ink = slint::Color::from_rgb_u8(61, 65, 164);
                sample.picture = "9/1".into();
                ui.set_card(sample);
                snapshot(&app, &directory.join("windows-frame.png"))?;
                ui.set_card_badges(true);
                snapshot(&app, &directory.join("windows-badges.png"))?;
                ui.set_card_badges(false);
                ui.set_card_open(false);
                ui.set_away(true);
                ui.set_draft("周末见 👋 🥰 🎮 ❤️".into());
                snapshot(&app, &directory.join("windows-editor.png"))?;
                ui.set_draft("".into());
                ui.set_account_menu(true);
                snapshot(&app, &directory.join("windows-menu.png"))?;
                ui.set_account_menu(false);
                ui.set_away(false);
                let floating = overlay.global::<State>();
                floating.set_painting(true);
                floating.set_media_ready(true);
                sample_badges(&floating)?;
                snapshot(&overlay, &directory.join("windows-roster.png"))?;
                floating.set_call_name("摩卡".into());
                floating.set_call_status("移动到语音频道".into());
                floating.set_call_choices(ModelRc::new(VecModel::from(vec![crate::ListRow {
                    key: "target".into(),
                    title: "合作训练".into(),
                    ..Default::default()
                }])));
                snapshot(&overlay, &directory.join("windows-voice-menu.png"))?;
                ui.set_panel(5);
                ui.set_hotkey_ready(true);
                ui.set_audio_devices_loaded(true);
                ui.set_inputs(ModelRc::new(VecModel::from(vec!["系统默认输入".into()])));
                ui.set_outputs(ModelRc::new(VecModel::from(vec!["系统默认输出".into()])));
                ui.set_denoise(true);
                ui.set_low_cut(true);
                ui.set_join_sound(true);
                snapshot(&app, &directory.join("windows-sound.png"))?;
                ui.set_preferences_section(1);
                snapshot(&app, &directory.join("windows-fonts.png"))?;
                ui.set_preferences_section(2);
                snapshot(&app, &directory.join("windows-diagnostics.png"))?;
                return Ok(());
            }
            if std::env::var_os("RBLE_PREVIEW_SETTINGS").is_some() {
                settings_navigation(&app, &directory)?;
            }
            if std::env::var_os("RBLE_PREVIEW_CALLS").is_some() {
                let floating = overlay.global::<State>();
                floating.set_painting(true);
                floating.set_media_ready(true);
                sample_badges(&floating)?;
                let clicked = std::rc::Rc::new(std::cell::Cell::new(false));
                let hit = clicked.clone();
                floating.on_contact(move |v| hit.set(v == "card/2"));
                let action = std::rc::Rc::new(std::cell::Cell::new(false));
                let hit = action.clone();
                floating.on_call_menu(move |op, key| hit.set(op == "open" && key == "2"));
                snapshot(&overlay, &directory.join("windows-roster.png"))?;
                let click = |x, y| {
                    use slint::platform::{PointerEventButton, WindowEvent};
                    let position = slint::LogicalPosition::new(x, y);
                    let button = PointerEventButton::Left;
                    overlay
                        .window()
                        .dispatch_event(WindowEvent::PointerMoved { position });
                    overlay
                        .window()
                        .dispatch_event(WindowEvent::PointerPressed { position, button });
                    overlay
                        .window()
                        .dispatch_event(WindowEvent::PointerReleased { position, button });
                };
                click(25., 143.);
                assert!(
                    clicked.get(),
                    "participant avatar should open a member card"
                );
                click(252., 143.);
                assert!(
                    action.get(),
                    "participant actions should open from the panel"
                );
                floating.set_call_name("摩卡".into());
                floating.set_call_status("移动到语音频道".into());
                floating.set_call_choices(ModelRc::new(VecModel::from(vec![crate::ListRow {
                    key: "target".into(),
                    title: "合作训练".into(),
                    ..Default::default()
                }])));
                snapshot(&overlay, &directory.join("windows-voice-menu.png"))?;
                println!("PASS floating participant avatar, member card and menu");
                return Ok(());
            }
            ui.set_update_version("0.2.0 · 预览版 19".into());
            ui.set_update_remembered(true);
            ui.set_update_note("下载和校验已完成。".into());
            ui.set_update_ready(true);
            ui.set_update_automatic(!ui.get_apple());
            ui.set_update_open(true);
            snapshot(&app, &directory.join("windows-update-ready.png"))?;
            ui.set_update_open(false);
            ui.set_update_ready(false);
            ui.set_connected(false);
            ui.set_phase("offline".into());
            snapshot(&app, &directory.join("windows-browse.png"))?;
            ui.set_connected(true);
            ui.set_phase("connected".into());
            ui.set_details(true);
            snapshot(&app, &directory.join("windows-details.png"))?;
            ui.set_details(false);
            ui.set_account_menu(true);
            snapshot(&app, &directory.join("windows-menu.png"))?;
            ui.set_account_menu(false);
            sample_links(&ui);
            snapshot(&app, &directory.join("windows-links.png"))?;
            ui.set_details(true);
            snapshot(&app, &directory.join("windows-links-narrow.png"))?;
            ui.set_details(false);
            preview_link(&app, &directory)?;
            sample_images(&app, &directory)?;
            if std::env::var_os("RBLE_PREVIEW_CHAT_ONLY").is_some() {
                return Ok(());
            }
            // Include short wide Latin names, a descender, small emoji,
            // a long CJK name and the fallback artwork in every GPU run.
            let saved_members = ui.get_members();
            let mut names = sample_chat(&ui);
            let mut people = Vec::new();
            for (index, (message, name)) in names
                .messages
                .iter_mut()
                .zip([
                    "Trih",
                    "WWWW",
                    "jQgy",
                    "星野的昵称很长很长但应该优雅省略",
                    "A🌙B",
                ])
                .enumerate()
            {
                let device = ["macos", "windows", "ios", "android", "watchos"][index];
                message.platform = Some(device.into());
                message.nickname = name.into();
                message.profile_revision += 1;
                message.equipment = sample_equipment(1);
                people.push(Member {
                    id: index as i32 + 1,
                    user_id: index as i32 + 1,
                    name: name.into(),
                    platform: device.into(),
                    letter: rble_desktop::emoji::initial(name).into(),
                    labels: crate::view::labels(&message.equipment),
                    location: "🇨🇳 上海市".into(),
                    mine: index == 0,
                    ..Default::default()
                });
            }
            ui.set_members(ModelRc::new(VecModel::from(people)));
            ui.set_nickname("Trih".into());
            ui.set_details(true);
            crate::messages::display(&ui, &names, 1, &[]);
            snapshot(&app, &directory.join("windows-labels.png"))?;
            ui.set_details(false);
            ui.set_members(saved_members);
            ui.set_nickname("云雀 🐣".into());
            sample_chat(&ui);
            ui.set_picker(true);
            snapshot(&app, &directory.join("windows-picker.png"))?;
            ui.set_picker(false);
            ui.set_reply("摩卡 · 今天打几局？".into());
            snapshot(&app, &directory.join("windows-reply.png"))?;
            ui.set_reply("".into());
            ui.set_voice_only(true);
            snapshot(&app, &directory.join("windows-silent.png"))?;
            ui.set_voice_only(false);
            ui.set_forum(true);
            ui.set_destination_avatar("".into());
            ui.set_browsing(2_000_000_000);
            ui.set_may_join(false);
            ui.set_destination("战术讨论".into());
            ui.set_pins(ModelRc::default());
            ui.set_topics(ModelRc::new(VecModel::from(vec![
                crate::Discussion {
                    key: "1".into(),
                    title: "周末联赛".into(),
                    summary: "周六晚八点训练，先在大厅集合。".into(),
                    tags: "#联赛  #训练".into(),
                    detail: "云雀  ·  8 条回复".into(),
                    pinned: true,
                    ..Default::default()
                },
                crate::Discussion {
                    key: "2".into(),
                    title: "语音设备推荐".into(),
                    draft: true,
                    summary: "大家日常都用什么耳机？".into(),
                    tags: "#交流".into(),
                    detail: "摩卡  ·  3 条回复".into(),
                    ..Default::default()
                },
            ])));
            snapshot(&app, &directory.join("windows-forum.png"))?;
            ui.set_composing(true);
            snapshot(&app, &directory.join("windows-new-post.png"))?;
            ui.set_composing(false);
            ui.set_forum(false);
            ui.set_browsing(1);
            ui.set_may_join(true);
            ui.set_destination("一起打游戏 🎮".into());
            sample_chat(&ui);
            studio_examples(&admin, &directory)?;
            for (page, name) in [
                (12, "members"),
                (12, "group-batch"),
                (12, "reset-confirm"),
                (13, "roles"),
                (14, "rules"),
                (15, "invitations"),
                (16, "storage"),
                (18, "status"),
                (13, "delegate"),
            ] {
                crate::controller::management::preview(&admin, page, name);
                snapshot(&admin, &directory.join(format!("windows-{name}.png")))?;
            }
            {
                let ui = admin.global::<State>();
                crate::controller::management::preview(&admin, 6, "channels");
                ui.set_admin_rows(ModelRc::new(VecModel::from(vec![
                    crate::ListRow {
                        badge: true,
                        key: "section-0".into(),
                        title: "常用频道".into(),
                        ..Default::default()
                    },
                    crate::ListRow {
                        key: "root".into(),
                        title: "主频道".into(),
                        subtitle: "语音与文字".into(),
                        active: true,
                        ..Default::default()
                    },
                    crate::ListRow {
                        key: "sample".into(),
                        title: "一起打游戏".into(),
                        subtitle: "语音与文字".into(),
                        ..Default::default()
                    },
                    crate::ListRow {
                        badge: true,
                        key: "section-1".into(),
                        title: "休闲时光".into(),
                        ..Default::default()
                    },
                    crate::ListRow {
                        key: "quiet".into(),
                        title: "自习室".into(),
                        subtitle: "纯语音".into(),
                        ..Default::default()
                    },
                ])));
                ui.set_managed("sample".into());
                ui.set_channel_avatar("🎮".into());
                ui.set_channel_nick("一起打游戏".into());
                ui.set_channel_notice(app.global::<State>().get_announcement());
                ui.set_channel_description(app.global::<State>().get_description());
                snapshot(&admin, &directory.join("windows-admin.png"))?;
            }
            assert_eq!(ui.get_panel(), 0);
            ui.set_ptt(true);
            ui.set_hotkey_ready(true);
            ui.set_audio_devices_loaded(true);
            ui.set_panel(5);
            snapshot(&app, &directory.join("windows-emoji.png"))?;
            ui.set_panel(1);
            snapshot(&app, &directory.join("windows-settings.png"))?;
            ui.set_panel(5);
            ui.set_about(true);
            snapshot(&app, &directory.join("windows-about.png"))?;
            Ok(())
        })();
        if let Err(error) = result {
            eprintln!("Preview failed: {error}");
            std::process::exit(1);
        }
        if std::env::var_os("RBLE_PREVIEW_STUDIO_ONLY").is_some()
            || std::env::var_os("RBLE_PREVIEW_LAYOUT").is_some()
        {
            let _ = slint::quit_event_loop();
            return;
        }
        Timer::single_shot(Duration::from_millis(350), move || {
            let window = overlay.window();
            let width = window.size().width as f32 / window.scale_factor();
            assert!(
                (width - overlay.get_content_width()).abs() <= 1.,
                "overlay is {width} wide"
            );
            let height = window.size().height as f32 / window.scale_factor();
            assert!(
                (height - overlay.get_content_height()).abs() <= 1.,
                "expanded overlay is {height} high"
            );
            overlay.set_foreground(true);
            snapshot(&overlay, &directory.join("windows-overlay-expanded.png"))
                .expect("expanded panel");
            overlay.set_foreground(false);
            snapshot(&overlay, &directory.join("windows-overlay-inactive.png"))
                .expect("inactive panel");
            use slint::platform::WindowEvent;
            let size = window.size();
            overlay.set_people(ModelRc::new(VecModel::from(
                (1..=64)
                    .map(|i| Member {
                        name: format!("成员 {i}").into(),
                        letter: i.to_string().into(),
                        ..Default::default()
                    })
                    .collect::<Vec<_>>(),
            )));
            overlay.set_detail("64 人 · 21:03 加入".into());
            overlay.set_foreground(true);
            let before = window.take_snapshot().unwrap();
            let position = slint::LogicalPosition::new(140., 162.);
            window.dispatch_event(WindowEvent::PointerMoved { position });
            window.dispatch_event(WindowEvent::PointerScrolled {
                position,
                delta_x: 0.,
                delta_y: -120.,
            });
            let after = window.take_snapshot().unwrap();
            assert_eq!(window.size(), size);
            assert!(
                before.as_bytes() != after.as_bytes(),
                "roster should scroll"
            );
            snapshot(&overlay, &directory.join("windows-overlay-scroll.png"))
                .expect("many members");
            overlay.set_chat_available(false);
            assert_eq!(overlay.get_content_height(), 312.);
            assert_eq!(window.size(), size);
            photos::verify(app, directory);
        });
    });
}

fn settings_navigation(
    app: &MainWindow,
    directory: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    use slint::platform::{Key, PointerEventButton, WindowEvent};
    let window = app.window();
    let ui = app.global::<State>();
    let dock = ui.get_dock_width() as f32;
    let weak = app.as_weak();
    ui.on_open(move |panel| {
        if let Some(app) = weak.upgrade() {
            app.global::<State>().set_panel(panel);
        }
    });
    let click = |x, y| {
        let position = slint::LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        window.dispatch_event(WindowEvent::PointerMoved { position });
        window.dispatch_event(WindowEvent::PointerPressed { position, button });
        window.dispatch_event(WindowEvent::PointerReleased { position, button });
        window.take_snapshot().unwrap();
    };
    let key = |text: slint::SharedString| {
        window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window.dispatch_event(WindowEvent::KeyReleased { text });
    };
    let old = ui.get_draft();
    ui.set_draft("没发完的消息".into());
    let before = (
        ui.get_current(),
        ui.get_browsing(),
        ui.get_muted(),
        ui.get_deaf(),
    );
    for connected in [false, true] {
        ui.set_connected(connected);
        window.take_snapshot()?;
        click(dock / 2., if ui.get_apple() { 75. } else { 39. });
        assert!(ui.get_account_menu());
        let extra = u8::from(ui.get_media_ready()) + u8::from(ui.get_can_admin());
        click(dock + 88., 204. + f32::from(extra) * 45.);
        assert!(!ui.get_account_menu());
        assert_eq!(ui.get_panel(), 5, "settings from avatar menu");
        for (y, panel) in [(87., 1), (132., 2), (350., 3), (395., 4), (196., 5)] {
            click(148., y);
            assert_eq!(ui.get_panel(), panel, "settings tab");
        }
        let back = if ui.get_apple() { 86. } else { 30. };
        click(back, 30.);
        assert_eq!(ui.get_panel(), 0, "return arrow");
        window.dispatch_event(WindowEvent::KeyPressed {
            text: Key::Control.into(),
        });
        key(",".into());
        window.dispatch_event(WindowEvent::KeyReleased {
            text: Key::Control.into(),
        });
        assert_eq!(ui.get_panel(), 5, "settings shortcut");
        window.take_snapshot()?;
        click(148., 87.);
        snapshot(app, &directory.join("settings-profile.png"))?;
        key(Key::Escape.into());
        assert_eq!(ui.get_panel(), 0, "escape");
        assert_eq!(ui.get_connected(), connected);
        assert_eq!(
            before,
            (
                ui.get_current(),
                ui.get_browsing(),
                ui.get_muted(),
                ui.get_deaf()
            )
        );
        assert_eq!(ui.get_draft(), "没发完的消息");
    }
    ui.set_draft(old);
    window.dispatch_event(WindowEvent::PointerExited);
    println!("PASS avatar menu, settings shortcuts and tabs with and without voice");
    Ok(())
}

fn studio_examples(
    admin: &crate::AdminWindow,
    directory: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    use serde_json::json;
    crate::controller::management::preview(admin, 11, "studio");
    let ui = admin.global::<State>();
    ui.set_can_catalog(true);
    ui.set_media_ready(true);
    ui.set_painting(true);
    ui.set_theme_animations(true);
    ui.set_catalog_edit(true);
    ui.set_catalog_active(true);
    ui.set_catalog_kind(1);
    ui.set_catalog_order("10".into());
    ui.set_catalog_name("联赛领队".into());
    ui.set_catalog_title("🏆 周末队长".into());
    ui.set_catalog_color("#633394".into());
    ui.set_catalog_background("#F5DFFF".into());
    ui.set_catalog_style("{}".into());
    ui.set_catalog_detail("本周联赛冠军".into());
    snapshot(admin, &directory.join("windows-studio-title.png"))?;
    ui.set_catalog_kind(4);
    ui.set_catalog_name("薄荷晴空".into());
    ui.set_catalog_title_mode(1);
    ui.set_catalog_detail("聊天气泡".into());
    ui.set_catalog_asset(
        json!({"static_key":"preview","width":128,"height":96,"render":{"opacity":0.85}})
            .to_string()
            .into(),
    );
    ui.set_catalog_summary("128 × 96 · 静态".into());
    ui.set_catalog_style(json!({"insets":[16,16,16,16],"padding":[14,16,14,16],"text_box":{"x":40,"y":24,"size":48},"text_color":"#283453","link_color":"#455AC3"}).to_string().into());
    let pixels = image::RgbaImage::from_fn(128, 96, |x, y| {
        let l = x.min(127 - x);
        let t = y.min(95 - y);
        let distance = (15_u32.saturating_sub(l)).pow(2) + (15_u32.saturating_sub(t)).pow(2);
        if x > 110 && y.abs_diff(56) < x.saturating_sub(110) / 2 {
            image::Rgba([10, 111, 124, 255])
        } else if distance > 225 {
            image::Rgba([0, 0, 0, 0])
        } else if distance > 121 || l < 4 || t < 4 {
            image::Rgba([9, 124, 133, 255])
        } else {
            image::Rgba([49, 195, 195, 255])
        }
    });
    ui.set_catalog_local(ModelRc::new(VecModel::from(vec![crate::StudioArt {
        key: "preview\n".into(),
        art: crate::ArtworkLayer {
            still: slint::Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(
                pixels.as_raw(),
                128,
                96,
            )),
            zoom: 1.,
            alpha: 1.,
            ..Default::default()
        },
    }])));
    snapshot(admin, &directory.join("windows-studio-bubble.png"))?;
    ui.set_catalog_kind(1);
    ui.set_catalog_style("{}".into());
    snapshot(admin, &directory.join("windows-studio-image-title.png"))?;
    ui.set_catalog_kind(6);
    snapshot(admin, &directory.join("windows-studio-placement.png"))?;
    if std::env::var_os("RBLE_PREVIEW_STUDIO").is_some() {
        use slint::platform::{PointerEventButton, WindowEvent};
        let weak = admin.as_weak();
        ui.on_catalog_action(move |op, value| {
            if let Some(window) = weak.upgrade() {
                crate::controller::tune_preview(&window.global::<State>(), &op, &value);
            }
        });
        let drag = |x, y, a, b| {
            let window = admin.window();
            let position = slint::LogicalPosition::new(x, y);
            let button = PointerEventButton::Left;
            window.dispatch_event(WindowEvent::PointerMoved { position });
            window.dispatch_event(WindowEvent::PointerPressed { position, button });
            let position = slint::LogicalPosition::new(a, b);
            window.dispatch_event(WindowEvent::PointerMoved { position });
            window.dispatch_event(WindowEvent::PointerReleased { position, button });
            let _ = window.take_snapshot();
        };
        let asset = || serde_json::from_str::<serde_json::Value>(&ui.get_catalog_asset()).unwrap();
        drag(1109., 622., 1074., 611.);
        assert!(
            asset()["render"]["scale"]
                .as_f64()
                .is_some_and(|s| s < 0.99),
            "corner handle must shrink the layer"
        );
        drag(862., 569., 887., 583.);
        let changed = asset();
        assert!(changed["render"]["offset_x"].as_i64().unwrap_or(0) > 0);
        assert!(changed["render"]["offset_y"].as_i64().unwrap_or(0) > 0);
        assert_eq!(changed["render"]["opacity"], 0.85);
        snapshot(admin, &directory.join("windows-studio-dragged.png"))?;
        ui.set_catalog_kind(4);
        ui.set_catalog_style(json!({"insets":[16,16,16,16],"padding":[14,16,14,16],"text_box":{"x":40,"y":24,"size":48},"text_color":"#283453","link_color":"#455AC3"}).to_string().into());
        let _ = admin.window().take_snapshot();
        drag(1064., 205., 1064., 205.);
        snapshot(admin, &directory.join("windows-studio-guides.png"))?;
        let style = || serde_json::from_str::<serde_json::Value>(&ui.get_catalog_style()).unwrap();
        // Full-size view: source is 128×96, insets T/R/B/L start at 16.
        for (i, (x, y, a, b)) in [
            (902., 372., 902., 398.),
            (1063., 453., 1043., 453.),
            (945., 555., 945., 541.),
            (789., 467., 800., 467.),
        ]
        .into_iter()
        .enumerate()
        {
            let before = style();
            drag(x, y, a, b);
            let after = style();
            assert!(
                after["insets"][i].as_u64().unwrap() > 16,
                "guide {i} was not draggable"
            );
            for edge in 0..4 {
                if edge != i {
                    assert_eq!(after["insets"][edge], before["insets"][edge]);
                }
            }
            assert_eq!(after["padding"], before["padding"]);
        }
        let before = style();
        drag(926., 460., 905., 445.);
        let moved = style();
        assert!(moved["text_box"]["x"].as_u64().unwrap() < 40);
        assert!(moved["text_box"]["y"].as_u64().unwrap() < 24);
        assert_eq!(moved["insets"], before["insets"]);
        let edge = |axis: &str, origin: f32| {
            origin + (moved["text_box"][axis].as_u64().unwrap() + 48) as f32 * (366. / 128.)
        };
        let x = edge("x", 743.);
        let y = edge("y", 326.);
        drag(x, y, x + 16., y + 16.);
        assert!(style()["text_box"]["size"].as_u64().unwrap() > 48);
        assert_eq!(style()["insets"], before["insets"]);
        snapshot(admin, &directory.join("windows-studio-guides-edited.png"))?;
        drag(1104., 205., 1104., 205.);
        snapshot(admin, &directory.join("windows-studio-live.png"))?;
        drag(878., 336., 878., 510.);
        let limited = style();
        assert_eq!(
            limited["insets"][0].as_u64().unwrap() + limited["insets"][2].as_u64().unwrap(),
            95
        );
        assert!(limited["text_box"]["size"].as_u64().unwrap() > 48);
        // At a one-pixel gap the lines overlap each other's hit areas.
        // Re-grab the top grip to expand the center without moving the bottom.
        drag(878., 466., 878., 400.);
        let separated = style();
        assert!(separated["insets"][0].as_u64() < limited["insets"][0].as_u64());
        assert_eq!(separated["insets"][2], limited["insets"][2]);
        println!(
            "PASS studio move, proportional resize and independent four-edge nine-slice editing"
        );
    }
    ui.set_catalog_edit(false);
    ui.set_catalog_local(ModelRc::default());
    Ok(())
}

// A bounded integration test of the same callbacks and tray lifecycle the
// Windows executable uses. It refuses any host beyond the loopback sandbox.
pub fn smoke(app: &MainWindow, login: &LoginWindow) -> std::io::Result<Option<Timer>> {
    use crate::controller::{Controller, with_app};
    use slint::{Model, TimerMode};
    if std::env::var("RBLE_SMOKE").as_deref() != Ok("1") {
        return Ok(None);
    }
    let dir = std::env::var_os("RBLE_LOCAL_TEST").ok_or(std::io::ErrorKind::NotFound)?;
    let dir = PathBuf::from(dir).join("private");
    let invite = std::fs::read_to_string(dir.join("member.invite"))?;
    let owner = std::env::var("RBLE_SMOKE_OWNER").as_deref() == Ok("1");
    let media = std::env::var("RBLE_SMOKE_MEDIA").as_deref() == Ok("1");
    let check_config = owner && media && std::env::var("RBLE_SMOKE_CONFIG").as_deref() == Ok("1");
    let check_extensions =
        check_config && std::env::var("RBLE_SMOKE_EXTENSIONS").as_deref() == Ok("1");
    let mut voice_session = None;
    let mut handoff = None;
    let mut recovery = zeroize::Zeroizing::new(String::new());
    let replacement = zeroize::Zeroizing::new(rble_desktop::chat::nonce());
    let mut revision = 0_u64;
    let mut tested_files = false;
    let mut folder = slint::SharedString::new();
    let upload = dir.join("任意格式.rble-test");
    let download = dir.join("已下载.rble-test");
    let mut original = slint::SharedString::new();
    let mut reply_id = slint::SharedString::new();
    let mut earliest = slint::SharedString::new();
    let mut paragraph = 0;
    let mut quote_highlighted = false;
    let mut forum = slint::SharedString::new();
    let weak = app.as_weak();
    let form = login.as_weak();
    let mut destination = 0;
    let mut step = -2;
    let start = std::time::Instant::now();
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_millis(100), move || {
        let Some(app) = weak.upgrade() else { return };
        let ui = app.global::<State>();
        let mut admin_window = None;
        with_app(|c| admin_window = c.admin.as_ref().map(ComponentHandle::clone_strong));
        let admin = admin_window.as_ref().map(|w| w.global::<State>()).unwrap_or_else(|| app.global::<State>());
        let console = admin_window.as_ref().map(|w| w.global::<crate::Console>()).unwrap_or_else(|| app.global::<crate::Console>());
        let act=|op:&str,key:&str|console.invoke_act(op.into(),key.into());
        let can_upload=||console.get_permissions().iter().find(|r|r.bit=="11").unwrap().mode==1;
        let Some(login)=form.upgrade() else{return};
        let auth=login.global::<State>();
        // A sleeping or headless Mac may skip paints entirely. Exercise the
        // same visible attachment rows that enqueue previews on a real display.
        if step==32 && !ui.get_uploading() && ui.get_files().row_count()==2 {
            let _=app.window().take_snapshot();
        }
        if ui.get_painting() && ui.get_loaded() && (ui.get_target_index() >= 0 || ui.get_restoring() || step == 187) {
            let _ = app.window().take_snapshot();
        }
        // The highlight is deliberately transient. Snapshotting a tall post in
        // software can outlast its fade. Verify both events in order without
        // requiring the paint and the debounced reading mark in the same frame.
        if step==187 && ui.get_return_key()==original && ui.get_highlight_key()==earliest {
            quote_highlighted=true;
        }
        let last=|| ui.get_posts().row_count().checked_sub(1).and_then(|i|ui.get_posts().row_data(i));
        let tap = |text:slint::SharedString| {
            use slint::platform::WindowEvent;
            app.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            app.window().dispatch_event(WindowEvent::KeyReleased { text });
        };
        if start.elapsed() > Duration::from_secs(130) || ui.get_error() ||
            (auth.get_error() && !matches!(step, 171 | 173)) || admin.get_error(){
            if matches!(step, 181 | 182 | 187) {
                eprintln!("Slint test quote highlighted={quote_highlighted} anchored={} waiting={} bottom={} parent={} child={}",
                    ui.get_reading_key()==earliest, ui.get_target_index()>=0, ui.get_at_bottom(),
                    ui.get_return_key()==original, ui.get_return_key()==reply_id);
            }
            let cause=match (if admin.get_error(){admin.get_message()}else{ui.get_message()}).as_str() {
                "操作太频繁，请稍后再试。" => "rate",
                "请先进入对应语音频道。" => "stale-channel",
                "没有执行这项操作的权限。" => "denied",
                "服务暂时不可用，请稍后再试。" => "server",
                "服务器返回的数据不符合 Rble 协议。" => "protocol",
                "当前内容有冲突，请刷新后重试。" => "conflict",
                "频道名称已存在。" => "channel-exists",
                _ if admin.get_error() && admin_window.is_some() => "admin",
                _ if ui.get_error() => "client",
                _ => "timeout",
            };
            eprintln!("Slint test files={} previewed={} uploading={} visible={} roster={}",ui.get_files().row_count(),
                ui.get_files().iter().filter(|part|ui.invoke_picture(part.key.clone()).size().width>0).count(),
                ui.get_uploading(),ui.get_painting(),ui.get_members().row_count());
            eprintln!("Slint test did not complete step {step}, cause={cause} pending={} posts={} topic={} seconds={}",
                ui.get_pending(),ui.get_posts().row_count(),!ui.get_topic().key.is_empty(),start.elapsed().as_secs());
            std::process::exit(1);
        }
        let capture=|name:&str|{
            if owner && media {
                let path=dir.join(format!("windows-{name}.png"));
                if name.starts_with("catalog") || name.starts_with("extensions") || matches!(name,"config"|"releases") {
                    assert!(console.get_secret().is_empty() && !admin.get_ext_ticket());
                    snapshot(admin_window.as_ref().unwrap(),&path).expect("admin capture");
                }else{
                    snapshot(&app,&path).expect("capture");
                }
            }
        };
        let tester=login.global::<crate::Tester>();
        let extension=|op:&str, key:&str| admin.invoke_extension(op.into(), key.into());
        let confirm=|op:&str|{
            extension(op, "");
            assert!(!admin.get_ext_confirm().is_empty());
            extension("confirm", "");
        };
        let entry=|name:&str|admin.get_ext_items().iter().find(|v|v.title==name);
        let catalog=|op:&str, id:&str| admin.invoke_catalog_action(op.into(),id.into());
        let cosmetic=|name:&str| admin.get_catalog_rows().iter().find(|r|r.item.title==name);
        if matches!(step,90..=104 | 120..=130 | 150..=165) {
            assert!(ui.get_connected() && ui.get_udp() && ui.get_muted() && ui.get_deaf());
            with_app(|c| assert_eq!(c.test_session(), voice_session));
        }
        match step {
            -2 if auth.get_host() == "127.0.0.1" => {
                tester.invoke_action("open".into());
                assert!(tester.get_opened());
                tester.invoke_action("network".into());
                assert!(tester.get_probing());
            }
            -1 if !tester.get_probing() => {
                assert!(tester.get_accounts().ok && tester.get_voice().ok && tester.get_udp().ok);
                tester.invoke_action("close".into());
                assert!(!tester.get_opened());
            }
            0 if auth.get_host() == "127.0.0.1" => {
                let n = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos();
                if owner {
                    // An interrupted run can leave a forum in the reusable
                    // sandbox. Only the disposable media lab takes screenshots.
                    forum=if media { "联赛讨论".into() } else { format!("联赛讨论 {n:x}").into() };
                    let secret=std::fs::read_to_string(dir.join("test-owner.local")).expect("sandbox owner missing");
                    auth.invoke_login("local_test_owner".into(),secret.into(),"".into(),0,false);
                }else{ auth.invoke_login(
                    format!("win_{n:x}").into(),
                    format!("{n:x}_test_only").into(),
                    invite.clone().into(),
                    1,
                    false,
                );}
            }
            1 if ui.get_signed_in() && ui.get_online() => {
                if !owner {
                    assert!(!ui.get_can_catalog() && !ui.get_can_grant());
                    ui.invoke_open(11);
                    assert_ne!(ui.get_panel(),11);
                    with_app(|c| assert!(c.admin.is_none()));
                    assert!(!ui.get_can_admin());
                    ui.invoke_open(0);
                    ui.invoke_edit("云雀 👩‍💻".into(), "私有联调".into());
                }
            }
            2 if (owner || ui.get_nickname() == "云雀 👩‍💻") && ui.get_lanes().iter().any(|p|p.id==0 && p.enter) => {
                ui.set_deaf(true);
                ui.invoke_audio();
                // A preceding ACL fixture can leave the owner in 101. Browsing
                // intentionally does not follow voice, so select both explicitly.
                ui.invoke_browse(0, "".into());
                ui.invoke_join(0);
            }
            3 if ui.get_connected()
                && ui.get_udp() && ui.get_current()==0 && ui.get_browsing()==0
                && ui
                    .get_members()
                    .row_data(0)
                    .is_some_and(|m| owner || m.name == "云雀 👩‍💻") =>
            {
                ui.invoke_open(4);
            }
            4 if ui.get_history().row_count() > 0 => {
                assert!(
                    ui.get_history()
                        .row_data(0)
                        .is_some_and(|v| v.title.contains('•'))
                );
                ui.invoke_action("reveal".into());
                assert!(
                    ui.get_history()
                        .row_data(0)
                        .is_some_and(|v| !v.title.contains('•'))
                );
                if check_config {
                    let labels=ui.get_own_style();
                    assert_eq!(labels.titles.row_data(0).unwrap().caption,"领航员");
                    assert_eq!(labels.badges.row_data(0).as_deref(),Some("星火"));
                    assert!(!labels.frame.is_empty() && !labels.bubble.is_empty() && !labels.avatar.is_empty());
                    assert!(!labels.backdrop.is_empty() && !labels.profile.is_empty());
                    with_app(|c| voice_session = c.test_session());
                    ui.set_game(true);
                }
                with_app(Controller::hide);
                if check_config {
                    assert!(!ui.get_painting());
                    assert_eq!(ui.invoke_skin(ui.get_own_style().frame,ui.get_skin_revision()).base.still.size().width,0);
                }
            }
            5 if ui.get_connected()
                && ui.get_members().row_count() == 0
                && ui.get_history().row_count() == 0 =>
            {
                with_app(Controller::show);
            }
            6 if media && !tested_files && ui.get_can_send() && ui.get_allow_file() && ui.get_media_ready()=>{
                ui.invoke_open(1);
                with_app(|c|{
                    let stamp=c.selection("avatar").expect("avatar permissions");
                    c.selected("avatar",stamp,dir.parent().unwrap().join("photo.png"));
                });
                assert!(ui.get_avatar_busy());
                step=29;
            }
            30 if !ui.get_avatar_busy() && ui.invoke_skin(ui.get_avatar(),ui.get_skin_revision()).base.still.size().width>0=>{
                ui.invoke_open(0);
                with_app(|c|{
                    let stamp=c.selection("image").unwrap();
                    c.selected("image",stamp,dir.parent().unwrap().join("photo.png"));
                });
                assert!(ui.get_uploading());
                ui.invoke_submit();
                assert!(!ui.get_pending());
            }
            31 if !ui.get_uploading() && ui.get_files().row_count()==1=>{
                with_app(|c|{
                    let stamp=c.selection("video").unwrap();
                    c.selected("video",stamp,dir.parent().unwrap().join("sample.mp4"));
                });
            }
            32 if !ui.get_uploading() && ui.get_files().row_count()==2 && ui.get_files().iter().all(|part|ui.invoke_picture(part.key).size().width>0)=>{
                let range=ui.invoke_mark("bold".into(),"".into(),0,0);
                assert_eq!((range.anchor,range.cursor),(2,2));
                assert_eq!(ui.get_draft(),"****");
                ui.set_draft("".into());
                ui.invoke_submit();
                assert!(ui.get_pending());
            }
            33 if !ui.get_pending() && last().is_some_and(|p|p.mine&&p.files.row_count()==2)=>{
                let post=last().unwrap();
                ui.invoke_file("open".into(),post.files.row_data(1).unwrap().key);
            }
            34 if ui.get_viewer() && ui.get_viewing() && ui.get_video()=>{
                ui.invoke_file("play".into(),"".into());
                ui.invoke_file("close".into(),"".into());
                ui.invoke_file("open".into(),last().unwrap().files.row_data(1).unwrap().key);
                step=69;
            }
            70 if ui.get_viewer() && ui.get_viewing() && ui.get_video()=>{
                ui.invoke_file("cache".into(),"".into());
                assert!(ui.get_cache_busy());
            }
            71 if !ui.get_cache_busy()=>{
                assert!(!matches!(ui.get_cache_size().as_str(),""|"0 B"|"无法读取"));
                ui.invoke_file("clear-cache".into(),"".into());
                assert!(ui.get_cache_busy());
            }
            72 if !ui.get_cache_busy()=>{
                assert_eq!(ui.get_cache_size(),"0 B");
                assert!(ui.get_viewing() && ui.get_video());
                ui.invoke_file("close".into(),"".into());
                ui.invoke_file("open".into(),last().unwrap().files.row_data(0).unwrap().key);
                step=49;
            }
            50 if ui.get_viewer() && ui.get_viewing() && ui.get_full_image().size().width>0=>{
                capture("image");
                assert!(!ui.get_video());
                ui.invoke_file("choose".into(),"".into());
                let place=ui.get_destinations().iter().find(|p|p.subtitle=="频道").unwrap();
                ui.invoke_file("forward".into(),place.key);
                assert!(ui.get_forwarding());
            }
            51 if !ui.get_viewer() && !ui.get_forwarding()=>{
                step=34;
                ui.invoke_post("edit".into(),last().unwrap().key);
                assert_eq!(ui.get_files().row_count(),2);
                ui.set_draft("保留附件".into());
                ui.invoke_submit();
            }
            35 if !ui.get_pending() && last().is_some_and(|p|p.files.row_count()==2 && p.plain=="保留附件")=>{
                ui.invoke_post("withdraw".into(),last().unwrap().key);
            }
            36 if last().is_some_and(|p|p.removed)=>{
                let at=ui.invoke_mark("at".into(),"".into(),0,0);
                assert_eq!(ui.get_draft(),"@");
                ui.invoke_typing(at.anchor, at.cursor);
                step=51;
            }
            52 if ui.get_suggesting() && ui.get_recipients().iter().any(|r|r.subtitle.starts_with('#'))=>{
                capture("mentions");
                let target=ui.get_recipients().iter().find(|r| r.subtitle.starts_with('#')).unwrap();
                ui.invoke_mark("choose".into(),target.key,1,1);
                assert!(ui.get_draft().contains(&*target.title));
                ui.invoke_submit();
            }
            53 if !ui.get_pending() && last().is_some_and(|p|p.plain.starts_with('@'))=>{
                ui.set_draft("留在频道".into());
                ui.invoke_contact("new".into());
            }
            54 if ui.get_new_chat() && !ui.get_querying() && ui.get_recipients().row_count()>0=>{
                ui.invoke_contact(ui.get_recipients().row_data(0).unwrap().key);
            }
            55 if ui.get_loaded() && ui.get_direct() && ui.get_can_send() =>{
                assert!(ui.get_connected() && ui.get_current() != ui.get_browsing() && ui.get_draft().is_empty());
                ui.invoke_float_window(true);
                with_app(|c| c.expand_float());
                ui.set_draft("内部私聊".into());
                ui.invoke_submit();
            }
            56 if !ui.get_pending() && last().is_some_and(|p|p.plain=="内部私聊" && p.read=="未读")=>{
                with_app(|c| {
                    assert!(!c.panel_messages().iter().any(|text| text.contains("内部私聊")));
                });
                ui.invoke_float_window(false);
                capture("dm");
                ui.invoke_browse(ui.get_current(),"".into());
                assert_eq!(ui.get_draft(),"留在频道");
                ui.set_draft("".into());
                tested_files=true;
                step=5;
            }
            6 if media && !tested_files=>return,
            6 if ui.get_connected() && ui.get_members().row_count()==1 && ui.get_can_send() => {
                assert!(ui.get_muted() && ui.get_deaf());
                ui.set_ptt(true);ui.invoke_shortcut(3);
                ui.invoke_float_window(true);
                with_app(|c| {
                    voice_session = c.test_session();
                    c.expand_float();
                });
                ui.set_draft(format!("{}回环语音联调 · 第一层", "与语音并行翻阅消息。\n".repeat(42)).into());
                ui.invoke_submit();
                step=179;
            }
            180 if !ui.get_pending() && last().is_some_and(|p|p.mine&&p.plain.ends_with("第一层"))=>{
                earliest=last().unwrap().key;
                ui.invoke_post("reply".into(),earliest.clone());
                ui.set_draft("**回环语音**联调".into());
                ui.invoke_emoji("🎮".into());
                ui.invoke_submit();
                ui.invoke_submit();
                assert!(ui.get_pending());
                step=6;
            }
            // A send acknowledgement can precede the next page. Both the long
            // post and its reply contain the search term, so match the quote ID.
            7 if !ui.get_pending() && last().is_some_and(|p|p.mine && p.quote_key==earliest &&
                p.plain.contains("回环语音") && p.card_title.is_empty())=>{
                assert!(ui.get_overlay()&&ui.get_draft().is_empty());
                with_app(|c| {
                    assert!(c.panel_messages().last().is_some_and(|line| line.contains("回环语音")));
                    c.expand_float();
                    assert!(c.panel_messages().is_empty());
                });
                original=last().unwrap().key;
                ui.invoke_post("reply".into(),original.clone());
                assert!(!ui.get_reply().is_empty());
                ui.set_draft("收到".into());ui.invoke_submit();
            }
            8 if !ui.get_pending() && last().is_some_and(|p|p.mine && p.plain=="收到" && p.quote_key==original)=>{
                reply_id=last().unwrap().key;
                ui.invoke_post("locate".into(),reply_id.clone());
                step=180;
            }
            181 if ui.get_return_key()==reply_id && ui.get_highlight_key()==original && ui.get_target_index()<0=>{
                ui.invoke_post("locate".into(),original.clone());
            }
            182 if ui.get_return_key()==original && ui.get_highlight_key()==earliest && ui.get_target_index()<0=>{
                ui.invoke_post("return".into(),original.clone());
                assert_eq!(ui.get_return_key(),reply_id);
                ui.invoke_post("return".into(),reply_id.clone());
                assert!(ui.get_return_key().is_empty());
                ui.set_draft("查找期间的草稿".into());
                use slint::platform::{Key, WindowEvent};
                app.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Control.into() });
                tap("f".into());
                app.window().dispatch_event(WindowEvent::KeyReleased { text: Key::Control.into() });
                if !ui.get_finding() {
                    eprintln!("Slint test find eligibility={} menu={} panel={} loaded={}",ui.get_can_find(),ui.get_account_menu(),ui.get_panel(),ui.get_loaded());
                }
                assert!(ui.get_finding());
            }
            183 if ui.get_finding()=>{
                tap("回环语音联调".into());
                assert_eq!(ui.get_find_text(),"回环语音联调");
            }
            184 if ui.get_find_key()==original && ui.get_find_total()>=2=>{
                assert_eq!(ui.get_find_index(),1);
                capture("find");
                tap(slint::platform::Key::Return.into());
            }
            185 if ui.get_find_key()==earliest && ui.get_find_index()==2=>{
                ui.invoke_post("find-newer".into(),"".into());
            }
            186 if ui.get_find_key()==original && ui.get_find_index()==1 && ui.get_target_index()<0=>{
                tap(slint::platform::Key::Escape.into());
                assert!(!ui.get_finding() && ui.get_find_key().is_empty() && ui.get_find_text().is_empty());
                assert_eq!(ui.get_draft(),"查找期间的草稿");
                with_app(|c|assert_eq!(c.test_session(),voice_session));
                ui.invoke_post("locate".into(),original.clone());
            }
            187 if quote_highlighted && ui.get_target_index()<0 && ui.get_reading_key()==earliest && !ui.get_at_bottom()=>{
                paragraph=ui.get_reading_offset();
                let voice=ui.get_lanes().iter().find(|p|p.id==0).unwrap();
                ui.invoke_member_list(voice.instance.clone(), false);
                assert!(ui.get_lanes().iter().any(|p|p.id==0 && p.folded));
                ui.invoke_show_details(true);
                ui.invoke_browse(101,"".into());
            }
            188 if ui.get_browsing()==101 && ui.get_loaded()=>{
                assert!(ui.get_draft().is_empty() && ui.get_reading_key().is_empty());
                assert!(ui.get_details() && ui.get_lanes().iter().any(|p|p.id==0 && p.folded));
                assert!(ui.get_lanes().iter().any(|p|p.id==0 && p.draft && !p.hint.contains("查找期间的草稿")));
                ui.invoke_browse(0,"".into());
            }
            189 if ui.get_browsing()==0 && ui.get_loaded() && !ui.get_restoring() && ui.get_reading_key()==earliest=>{
                assert!(!ui.get_at_bottom() && (ui.get_reading_offset() - paragraph).abs()<=2);
                assert_eq!(ui.get_draft(),"查找期间的草稿");
                assert!(!ui.get_lanes().iter().any(|p|p.id==0 && p.draft));
                with_app(Controller::hide);
                assert_eq!(ui.get_posts().row_count(),0);
            }
            190 if !ui.get_painting()=>{
                with_app(Controller::show);
            }
            191 if ui.get_painting() && !ui.get_restoring() && ui.get_reading_key()==earliest=>{
                assert!(!ui.get_at_bottom() && (ui.get_reading_offset() - paragraph).abs()<=2);
                assert!(ui.get_muted() && ui.get_deaf() && ui.get_ptt() && ui.get_udp());
                assert!(ui.get_details());
                let voice=ui.get_lanes().iter().find(|p|p.id==0).unwrap();
                assert!(voice.folded);
                ui.invoke_member_list(voice.instance,true);
                ui.invoke_show_details(false);
                with_app(|c|assert_eq!(c.test_session(),voice_session));
                ui.invoke_post("latest".into(),"".into());
            }
            192 if ui.get_at_bottom() && ui.get_reading_key().is_empty()=>{
                ui.invoke_post("withdraw".into(),earliest.clone());
            }
            193 if ui.get_posts().iter().any(|p|p.key==earliest && p.removed)=>{
                ui.set_draft("".into());
                ui.invoke_post("edit".into(),reply_id.clone());
                assert_eq!(ui.get_draft(),"收到");
                ui.set_draft("现在就来".into());ui.invoke_submit();
                step=8;
            }
            9 if check_config && !ui.get_pending() && ui.get_playing() && last().is_some_and(|p|p.key==reply_id&&p.plain=="现在就来")=>{
                let labels=last().unwrap().labels;
                let skin=|id|ui.invoke_skin(id,ui.get_skin_revision());
                let frame=skin(labels.frame);
                let bubble=skin(labels.bubble);
                if frame.base.still.size().width==0 || bubble.base.still.size().width==0 {return}
                assert!(frame.playable && !frame.loaded_motion && frame.layers.row_count()==1);
                assert!(bubble.playable && !bubble.loaded_motion && bubble.left==12 && bubble.right==20);
                assert!(bubble.corner.still.size().width>0);
                assert_eq!(labels.titles.row_data(0).unwrap().caption,"领航员");
                capture("frozen");
                ui.set_game(false);
                step=109;
            }
            110 if ui.get_connected() && ui.get_udp() && !ui.get_playing()=>{
                let labels=ui.get_own_style();
                let skin=|id|ui.invoke_skin(id,ui.get_skin_revision());
                if [labels.frame,labels.bubble,labels.titles.row_data(0).unwrap().art,labels.backdrop].iter().any(|id| {
                    let art=skin(id.clone());
                    !art.loaded_motion || art.base.frames.row_count()!=2
                }) {return}
                assert!(skin(labels.badge_art.row_data(0).unwrap()).base.still.size().width>0);
                with_app(|c|assert_eq!(c.test_session(),voice_session));
                capture("ornaments");
                step=8;
            }
            9 if !ui.get_pending() && last().is_some_and(|p|p.key==reply_id&&p.plain=="现在就来")=>{
                if owner {
                    assert!(ui.get_can_pin());ui.invoke_post("pin".into(),original.clone());
                }
            }
            10 if !owner || ui.get_pins().iter().any(|p|p.key==original)=>{
                if owner {
                    let pin = ui.get_pins().iter().find(|p|p.key==original).unwrap();
                    assert!(!ui.get_pins_visible() && !pin.pin_summary.is_empty());
                    ui.invoke_post("original".into(),original.clone());
                    step=194;
                    return;
                }
            }
            194 if ui.get_highlight_key()==original && !ui.get_pins_visible()=>{
                ui.invoke_post("pin".into(),original.clone());
                step=11;
                return;
            }
            11 if !ui.get_pins().iter().any(|p|p.key==original)=>{
                ui.invoke_post("withdraw".into(),original.clone());
            }
            12 if last().is_some_and(|p|p.key==reply_id&&p.quote.contains("已撤回"))=>{
                ui.invoke_post("withdraw".into(),reply_id.clone());
            }
            13 if last().is_some_and(|p|p.key==reply_id&&p.removed)=>{
                ui.invoke_float_window(false);
                destination=if ui.get_current()==101{0}else{101};
                ui.set_draft("临时草稿".into());ui.invoke_join(destination);
            }
            14 if ui.get_current()==destination && ui.get_loaded() => {
                assert!(ui.get_muted()&&ui.get_deaf()&&ui.get_ptt()&&ui.get_hotkey()==3);
                assert_eq!(ui.get_draft(),"临时草稿");
                assert_ne!(ui.get_current(),ui.get_browsing());
                assert!(ui.get_posts().iter().any(|p|p.key==original));
                ui.set_ptt(false);ui.invoke_audio();assert!(!ui.get_hotkey_ready());
                if check_config {
                    assert!(ui.get_can_configure());
                    with_app(|c| voice_session = c.test_session());
                    ui.invoke_open(20);
                    step = 149;
                } else if owner {ui.invoke_open(6);}
            }
            150 if admin.get_panel()==12 && !console.get_busy() => {
                assert!(ui.get_admin_open() && ui.get_panel()==0 && app.window().is_visible());
                assert!(admin_window.as_ref().unwrap().window().is_visible());
                assert_eq!(console.get_sections().row_count(),12);
                assert!(console.get_rows().row_count()>0 && console.get_owner());
                // A sacrificial account created only in the disposable loopback lab.
                assert_eq!(ui.get_host(),"127.0.0.1");
                console.set_query("file_reader".into());
                act("search","");
                step=161;
            }
            162 if !console.get_busy() => {
                let target=console.get_rows().iter().find(|r|r.subtitle.starts_with("@file_reader ")).unwrap();
                act("select", &target.key);
                assert!(console.get_editable() && !console.get_is_me());
                act("reset","");
                assert!(console.get_prompt().contains(&format!("@file_reader · #{}",target.key)));
                assert!(console.get_note().contains("15 分钟") && console.get_danger());
                act("cancel","");
                assert!(console.get_prompt().is_empty() && !console.get_busy() && console.get_secret().is_empty());
                act("reset","");act("confirm","");
            }
            163 if !console.get_secret().is_empty() => {
                assert_eq!(console.get_secret(),"密码重置码已生成");
                assert!(console.get_prompt().is_empty() && console.get_note().contains("60 秒"));
                with_app(|c| recovery = c.take_fixture_code());
                assert!(!recovery.is_empty() && console.get_secret().is_empty());
            }
            164 if !console.get_busy() => {
                admin.invoke_open(13);
                step=150;
            }
            151 if !console.get_busy() => {
                assert_eq!(console.get_selected(),"1");
                assert!(console.get_editable() && can_upload());
                assert_eq!(console.get_permissions().row_count(),24);
                assert_eq!(console.get_permissions().iter().find(|r|r.bit=="23").unwrap().mode,0);
                act("toggle","11");
                assert!(!can_upload() && console.get_dirty());
                with_app(Controller::hide);
                assert!(!app.window().is_visible());
                assert!(!admin_window.as_ref().unwrap().window().is_visible());
                with_app(Controller::show);
                assert!(app.window().is_visible());
                assert!(admin_window.as_ref().unwrap().window().is_visible());
                assert!(console.get_dirty() && !can_upload() && admin.get_panel()==13);
                assert_eq!(ui.get_draft(),"临时草稿");
                admin.invoke_open(15);
                assert!(!console.get_prompt().is_empty());
                act("cancel","");
                assert!(console.get_dirty() && admin.get_panel()==13);
                act("save","");
                assert!(console.get_prompt().contains("默认成员"));
                act("cancel","");
                assert!(console.get_dirty() && !console.get_busy());
                act("save","");act("confirm","");
            }
            152 if !console.get_busy() => {
                assert_eq!(console.get_selected(),"1");
                assert!(!can_upload() && !console.get_dirty());
                act("toggle","11");act("save","");act("confirm","");
            }
            153 if !console.get_busy() => {
                assert!(can_upload() && !console.get_dirty());
                act("select","2");
                assert_eq!(console.get_selected(),"2");
                assert!(!console.get_editable());
                act("toggle","11");
                assert!(!console.get_dirty());
                admin.invoke_open(14);
            }
            154 if !console.get_busy() => {
                act("new","");
                assert!(console.get_creating() && console.get_editable());
                assert_eq!(console.get_permissions().row_count(),9);
                assert_eq!(console.get_target(),"1");
                act("deny","11");assert!(!can_upload());
                act("allow","11");assert!(can_upload());
                admin.invoke_open(15);
                act("confirm","");
            }
            155 if !console.get_busy() && admin.get_panel()==15 => {
                act("new","");console.set_label("桌面联调邀请".into());
                act("save","");act("confirm","");
            }
            156 if !console.get_secret().is_empty() => {
                assert_eq!(console.get_secret(),"邀请码已生成");
                act("cancel","");
                assert!(console.get_secret().is_empty());
            }
            157 if !console.get_busy() => {
                let invite=console.get_rows().iter().find(|r|r.title=="桌面联调邀请").unwrap();
                act("select",&invite.key);
                assert!(console.get_editable());
                act("remove","");act("confirm","");
            }
            158 if !console.get_busy() => {
                assert!(!console.get_editable());
                admin.invoke_open(16);
            }
            159 if !console.get_busy() => {
                assert!(console.get_rows().row_count()>0 && !console.get_summary().is_empty());
                admin.invoke_open(17);
            }
            160 if !console.get_busy() => {
                assert!(console.get_rows().row_count()>0);
                admin.invoke_open(18);
            }
            161 if !console.get_busy() => {
                assert!(console.get_details().row_count()>0);
                assert_eq!(ui.get_draft(),"临时草稿");
                admin.invoke_open(11);
                step=119;
            }
            120 if !admin.get_catalog_busy() && admin.get_catalog_rows().row_count()>=7 => {
                assert!(ui.get_can_catalog() && ui.get_can_grant());
                capture("catalog");
                catalog("new","");
                assert!(admin.get_catalog_edit() && !admin.get_catalog_existing());
                admin.set_catalog_kind(1);
                catalog("kind","");
                admin.set_catalog_title("领队".into());
                admin.set_catalog_name("联赛领队".into());
                admin.set_catalog_detail("本周活动限定".into());
                with_app(|c|{
                    let context=c.selection("cosmetic").unwrap();
                    c.selected("cosmetic",context,dir.parent().unwrap().join("rim-720.webp"));
                    assert!(c.selection("cosmetic").is_none());
                });
                assert!(admin.get_catalog_uploading());
            }
            121 if !admin.get_catalog_uploading() => {
                let art = admin.get_catalog_local().row_data(0).expect("cached preview").art;
                assert!(art.still.size().width>0);
                assert_eq!(art.frames.row_count(), 2);
                assert!(admin.get_catalog_asset().contains("animated_webp"));
                assert!(admin.get_catalog_summary().contains("含动效"));
                catalog("tune:opacity","76");
                let draft:serde_json::Value=serde_json::from_str(&admin.get_catalog_asset()).unwrap();
                assert_eq!(draft["render"]["opacity"],0.76);
                assert!(draft["animated_key"].is_string() && draft["static_key"].is_string());
                step=129;
            }
            130 => {
                capture("catalog-upload");
                catalog("save","");
                step=121;
            }
            122 if !admin.get_catalog_busy() && !admin.get_catalog_edit() => {
                let title=cosmetic("联赛领队").expect("new title");
                catalog("edit",&title.item.key);
                assert!(admin.get_catalog_existing());
                assert_eq!(admin.get_catalog_title(),"领队");
                admin.set_catalog_name("联赛队长".into());
                admin.set_catalog_title("队长".into());
                admin.set_catalog_advanced(true);
                catalog("save","");
            }
            123 if !admin.get_catalog_busy() && !admin.get_catalog_edit() => {
                assert!(!admin.get_catalog_advanced());
                let title=cosmetic("联赛队长").expect("edited title");
                catalog("self","");
                admin.set_catalog_days("7".into());
                catalog("grant",&title.item.key);
                assert!(admin.get_catalog_confirm().contains("7 天"));
                catalog("cancel","");
                assert!(admin.get_catalog_confirm().is_empty() && !admin.get_catalog_busy());
                catalog("grant",&title.item.key);
                capture("catalog-grant");
                catalog("confirm","");
            }
            124 if !admin.get_catalog_busy() && !admin.get_catalog_member().is_empty() => {
                assert_eq!(admin.get_catalog_member(),admin.get_catalog_target());
                let title=cosmetic("联赛队长").expect("granted title");
                assert!(title.item.subtitle.contains("到期"));
                catalog("revoke",&title.item.key);
                assert!(admin.get_catalog_confirm().contains("回收"));
                catalog("confirm","");
            }
            125 if !admin.get_catalog_busy() => {
                assert!(!admin.get_catalog_member().is_empty());
                assert!(cosmetic("联赛队长").is_none());
                catalog("load","");
            }
            126 if !admin.get_catalog_busy() => {
                assert!(admin.get_catalog_member().is_empty());
                let title=cosmetic("联赛队长").unwrap();
                catalog("edit",&title.item.key);
                admin.set_catalog_active(false);
                catalog("save","");
                assert!(admin.get_catalog_confirm().contains("下架"));
                catalog("confirm","");
            }
            127 if !admin.get_catalog_busy() && !admin.get_catalog_edit() => {
                assert!(!cosmetic("联赛队长").unwrap().item.active);
                with_app(Controller::close_admin);
                assert!(!ui.get_admin_open() && !admin_window.as_ref().unwrap().window().is_visible());
                ui.invoke_open(2);
                assert_eq!(admin.get_catalog_rows().row_count(),0);
                assert!(admin.get_catalog_target().is_empty() && admin.get_catalog_confirm().is_empty());
            }
            128 if ui.get_wardrobe().row_count()>=7 => {
                let first=ui.get_wardrobe().row_data(0).unwrap().item;
                ui.invoke_action("fit".into());
                ui.invoke_wear(first.key.clone(),0);
                assert!(ui.get_fitting() && ui.get_fitting_dirty() && !ui.get_applying());
                capture("wardrobe");
                ui.invoke_action("cancel-fit".into());
                assert!(!ui.get_fitting_dirty());
                assert_eq!(ui.get_wardrobe().row_data(0).unwrap().item.key,first.key);
                assert_eq!(ui.get_draft(),"临时草稿");
                ui.invoke_open(8);
                step=79;
            }
            80 if !admin.get_config_busy() && !admin.get_config_revision().is_empty() => {
                revision = admin.get_config_revision().parse().unwrap();
                assert_eq!(admin.get_config_text(), "[]");
                admin.set_config_id("desktop-preview".into());
                admin.set_config_welcome("联赛集合".into());
                admin.set_config_color("#03624C".into());
                admin.set_config_preset(2);
                admin.invoke_config_action("add".into());
                assert!(admin.get_config_dirty());
                admin.invoke_config_action("preview".into());
            }
            81 if !admin.get_config_busy() && admin.get_config_result().contains("联赛集合") => {
                assert!(admin.get_config_result().contains("mint") && ui.get_welcome().is_empty());
                capture("config");
                admin.invoke_config_action("publish".into());
                assert_eq!(admin.get_config_confirm(), "publish");
                admin.invoke_config_action("confirm".into());
            }
            82 if !admin.get_config_busy() && ui.get_welcome() == "联赛集合" => {
                assert_eq!(admin.get_config_revision().parse::<u64>().unwrap(),revision+1);
                assert!(!admin.get_config_dirty() && ui.get_connected() && ui.get_udp());
                ui.invoke_open(0);
            }
            83 => {
                capture("theme");
                ui.invoke_open(8);
                admin.invoke_config_action(revision.to_string().into());
                assert!(!admin.get_config_confirm().is_empty());
                admin.invoke_config_action("confirm".into());
            }
            84 if !admin.get_config_busy() && ui.get_welcome().is_empty() => {
                assert_eq!(admin.get_config_revision().parse::<u64>().unwrap(),revision+2);
                assert!(ui.get_connected() && ui.get_udp() && ui.get_muted() && ui.get_deaf());
                assert_eq!(ui.get_draft(), "临时草稿");
                if check_extensions {
                    assert!(ui.get_can_plugins() && ui.get_can_bots());
                    with_app(|c| voice_session = c.test_session());
                    assert!(voice_session.is_some());
                    ui.invoke_open(9);
                    step = 89;
                } else {
                    ui.invoke_open(6);
                    step = 14;
                }
            }
            90 if !admin.get_ext_busy() && admin.get_ext_plugins() => extension("bots",""),
            91 if !admin.get_ext_busy() && !admin.get_ext_plugins() => {
                extension("new","");
                admin.set_ext_name("桌面通知助手".into());
                extension("toggle","events/account.registered");
                confirm("save");
            }
            92 | 94 if admin.get_ext_ticket() => extension("forget",""),
            93 | 95 if !admin.get_ext_busy() => {
                let item=entry("桌面通知助手").unwrap();
                assert!(item.subtitle.contains(if step==93 {"r1"} else {"r2"}));
                extension("edit", &item.key);
                confirm(if step==93 {"save"} else {"remove"});
            }
            96 if !admin.get_ext_busy() => {
                assert!(entry("桌面通知助手").is_none());
                extension("plugins","");
            }
            97 if !admin.get_ext_busy() && admin.get_ext_plugins() => {
                extension("new","");
                admin.set_ext_name("欢迎新成员".into());
                let bytes=std::fs::read(dir.parent().unwrap().join("welcome.wasm")).unwrap();
                with_app(|c|c.test_module(&bytes));
                for key in ["events/account.registered","capabilities/profile","capabilities/key_value"] {
                    extension("toggle",key);
                }
                confirm("save");
            }
            98..=102 if !admin.get_ext_busy() => {
                let item=entry("欢迎新成员").unwrap();
                assert!(item.subtitle.ends_with(&format!("r{}",step-97)));
                extension("edit",&item.key);
                assert_eq!(admin.get_ext_enabled(),step!=101);
                if step==98 {
                    assert_eq!(admin.get_ext_choices().iter().filter(|c| c.active).count(),3);
                    admin.set_ext_settings(r#"{"xp":20}"#.into());
                    admin.set_ext_dirty(true);
                    extension("bots","");
                    assert!(console.get_prompt().contains("放弃"));
                    act("cancel","");
                    assert!(admin.get_ext_dirty() && admin.get_ext_plugins());
                    capture("extensions");
                    admin_window.as_ref().unwrap().window().set_size(slint::LogicalSize::new(1000.,650.));
                } else {
                    assert!(admin.get_ext_settings().contains("20"));
                }
                if step==99 {capture("extensions-small");}
                if step==100 {admin_window.as_ref().unwrap().window().set_size(slint::LogicalSize::new(1160.,760.));}
                confirm(["save","reload","disable","enable","remove"][(step-98) as usize]);
            }
            103 if !admin.get_ext_busy() => {
                assert!(entry("欢迎新成员").is_none());
                assert!(ui.get_can_release());
                ui.invoke_open(10);
            }
            104 if !admin.get_release_busy() && !admin.get_release_title().is_empty() => {
                assert_eq!(ui.get_draft(), "临时草稿");
                assert!(admin.get_release_title().contains("还没有通知"));
                assert!(!admin.get_release_changed());
                admin.set_release_channel(2);
                admin.invoke_release_action("select".into());
                capture("releases");
                ui.invoke_open(6);
                step = 14;
            }
            15 if !owner || admin.get_admin_rows().row_count()>0=>{
                if owner {
                    let channel=admin.get_admin_rows().iter().find(|r|!r.badge).unwrap();
                    admin.invoke_manage("edit".into(),channel.key);
                    admin.invoke_manage("forum".into(), forum.clone());
                    step = 39;
                } else {
                    ui.invoke_open(5);
                }
            }
            40 => {
                let Some(place) = ui.get_lanes().iter().find(|p| p.forum && p.label == forum) else {return};
                assert!(place.browse && !place.enter);
                ui.invoke_browse(place.id, "".into());
            }
            41 if ui.get_forum() && ui.get_can_start() && ui.get_loaded() => {
                assert!(!ui.get_can_send() && ui.get_draft().is_empty());
                ui.set_composing(true);
                ui.set_topic_title("周末联赛".into());
                ui.set_topic_tags("训练 集合".into());
                ui.set_draft("今晚几点开始？".into());
                ui.invoke_submit();
                assert!(ui.get_pending());
            }
            42 if !ui.get_pending() && ui.get_topics().row_count() == 1 => {
                let t = ui.get_topics().row_data(0).unwrap();
                assert_eq!(t.title, "周末联赛");
                ui.invoke_browse(ui.get_browsing(), t.key);
            }
            43 if ui.get_can_send() && !ui.get_topic().key.is_empty() => {
                ui.set_draft("八点见".into());
                ui.invoke_submit();
            }
            44 if !ui.get_pending() && last().is_some_and(|p| p.plain == "八点见") => {
                assert_eq!(ui.get_posts().row_data(0).unwrap().floor,1);
                assert_eq!(last().unwrap().floor,2);
                capture("thread");
                ui.invoke_post("topic-pin".into(), ui.get_topic().key);
            }
            45 if ui.get_topic().pinned => {
                ui.invoke_post("topic-lock".into(), ui.get_topic().key);
            }
            46 if ui.get_topic().locked && !ui.get_can_send() => {
                ui.invoke_post("topic-archive".into(), ui.get_topic().key);
            }
            47 if ui.get_topic().archived => {
                ui.invoke_post("withdraw".into(), ui.get_topic().key);
            }
            48 if ui.get_loaded() && ui.get_forum() && ui.get_topic().key.is_empty() && ui.get_topics().row_count()==0 => {
                assert_eq!(ui.get_current(), destination);
                ui.invoke_browse(if destination == 101 { 0 } else { 101 }, "".into());
                assert_eq!(ui.get_draft(), "临时草稿");
                ui.invoke_open(6);
                // Steps 50–56 already belong to the asynchronous media preview.
                step = 139;
            }
            140 if admin.get_panel()==6 => {
                let Some(created)=admin.get_admin_rows().iter().find(|r|!r.badge && r.title==forum) else {return};
                assert!(!created.active && created.subtitle=="文字论坛");
                admin.invoke_manage("archive".into(), created.key);
            }
            141 if !ui.get_lanes().iter().any(|p|p.forum && p.label==forum)
                && !admin.get_admin_rows().iter().any(|r|!r.badge && r.title==forum) => {
                assert_eq!(ui.get_current(), destination);
                with_app(Controller::close_admin);
                ui.invoke_open(5);
                step = 15;
            }
            16 if ui.get_quality().contains("UDP 往返") && ui.get_playback().contains("接收端补帧") && ui.get_driver().contains("设备缓冲异常") && ui.get_local_drops().contains("本机队列丢包") && ui.get_audio_devices_loaded() => {
                ui.invoke_action("reopen-audio".into());
                assert!(ui.get_muted() && ui.get_deaf());
                if owner && media {
                    ui.invoke_library("here".into(),"".into());
                    step=59;
                } else {
                    ui.invoke_open(3);
                }
            }
            60 if ui.get_folder_upload() && !ui.get_folder_busy() => {
                assert!(!ui.get_folder_name().is_empty() && ui.get_connected());
                folder=ui.get_folder_name();
                ui.invoke_library("root".into(),"".into());
            }
            61 if !ui.get_folder_busy() && ui.get_folder_name().is_empty() => {
                let rows = ui.get_library_rows();
                assert!(rows.row_count()>=2 && rows.iter().all(|r|r.active));
                capture("folders");
                ui.invoke_library("folder".into(),rows.iter().find(|r|r.title==folder).unwrap().key);
            }
            62 if ui.get_folder_upload() && !ui.get_folder_busy() => {
                assert_eq!(ui.get_folder_name(),folder);
                std::fs::write(&upload,vec![0x37; (1<<20)+17]).unwrap();
                with_app(|c|c.library_action("upload","",Some(upload.clone())));
            }
            63 if ui.get_file_status().is_empty() && !ui.get_folder_busy() &&
                ui.get_library_rows().iter().any(|r|r.title=="任意格式.rble-test") => {
                let row = ui.get_library_rows().iter().find(|r| r.title=="任意格式.rble-test").unwrap();
                assert!(row.badge && !row.active && ui.get_connected() && ui.get_udp());
                capture("files");
                with_app(|c|c.library_action("save",&row.key,Some(download.clone())));
            }
            64 if !ui.get_folder_busy() && ui.get_file_status().is_empty() && download.is_file() => {
                assert!(ui.get_connected() && ui.get_udp());
                assert!(std::fs::read(&download).unwrap()==std::fs::read(&upload).unwrap());
                let row = ui.get_library_rows().iter().find(|r| r.title=="任意格式.rble-test").unwrap();
                ui.set_file_delete(row.key.clone());
                ui.invoke_library("remove".into(),row.key);
            }
            65 if !ui.get_folder_busy() && ui.get_file_status().is_empty() && ui.get_folder_upload()
                && !ui.get_library_rows().iter().any(|r|r.title=="任意格式.rble-test") => {
                assert!(ui.get_connected() && ui.get_udp());
                with_app(|c|handoff=Some(c.test_handoff()));
                ui.invoke_action("leave".into());
                step=194;
            }
            195 if ui.get_phase()=="offline" && !ui.get_connected() => {
                with_app(|c| c.test_restore(handoff.take().unwrap()));
            }
            196 if ui.get_connected() && ui.get_udp() && ui.get_current()==destination => {
                assert!(ui.get_muted() && ui.get_deaf() && !ui.get_ptt());
                println!("PASS update handoff returns to the same voice channel with both mute switches preserved");
                ui.invoke_action("leave".into());
                step=65;
            }
            66 if !ui.get_connected() => {
                ui.invoke_open(3);
                step=16;
            }
            17 if ui.get_devices().row_count() > 0 => ui.invoke_action("logout".into()),
            18 if !ui.get_signed_in() && !ui.get_connected() && !recovery.is_empty() => {
                assert!(check_config && auth.get_host()=="127.0.0.1");
                auth.set_login_mode(2);
                auth.invoke_login("".into(), "x".into(), recovery.as_str().into(), 2, false);
                step=170;
            }
            171 if !auth.get_busy() && auth.get_error() => {
                assert!(auth.get_login_mode()==2 && auth.get_message().contains("8–128"));
                auth.invoke_login("".into(), replacement.as_str().into(), recovery.as_str().into(), 2, false);
            }
            172 if !auth.get_busy() && auth.get_login_mode()==0 => {
                assert!(auth.get_message().contains("已重置密码"));
                auth.set_login_mode(2);
                auth.invoke_login("".into(), replacement.as_str().into(), recovery.as_str().into(), 2, false);
                recovery = zeroize::Zeroizing::new(String::new());
            }
            173 if !auth.get_busy() && auth.get_error() => {
                assert!(auth.get_login_mode()==2 && auth.get_message().contains("重置码无效"));
                auth.set_login_mode(0);
                auth.invoke_login("file_reader".into(),replacement.as_str().into(),"".into(),0,false);
            }
            174 if ui.get_signed_in() && ui.get_online() => {
                assert!(ui.get_username()=="file_reader" && !ui.get_can_admin());
                ui.invoke_action("logout".into());
                step=17;
            }
            18 if !ui.get_signed_in()
                && !ui.get_connected()
                && ui.get_devices().row_count() == 0 =>
            {
                println!(
                    "PASS Slint, TLS, UDP, diagnostics, history, tray and channel restore, PTT, overlay, cross-channel chat, nested quote, find shortcuts, edit, withdraw, move, logout (admin and pin: {owner})"
                );
                let _ = slint::quit_event_loop();
            }
            _ => return,
        }
        step += 1;
    });
    Ok(Some(timer))
}

// Synthetic assets make it obvious when a row stretches wide badges into squares.
fn sample_badges(ui: &State) -> Result<(), Box<dyn std::error::Error>> {
    use slint::Model;
    let wide = slint::Image::load_from_svg_data(br##"<svg xmlns="http://www.w3.org/2000/svg" width="94" height="32">
        <rect x="1" y="2" width="92" height="28" rx="14" fill="#fbe3a0"/>
        <path fill="#d88e20" d="M22 4l4 8h9l-7 6 2 9-8-5-8 5 2-9-7-6h9zM43 10h39v4H43zm0 8h26v4H43z"/>
        </svg>"##)?;
    let frame = slint::Image::load_from_svg_data(br##"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="480">
        <rect x="23" y="23" width="354" height="434" rx="32" fill="none" stroke="#7876d8" stroke-width="13"/>
        <rect x="23" y="23" width="354" height="434" rx="32" fill="none" stroke="#b4b7ff" stroke-width="6"/>
        <g fill="#ffde8a" stroke="#655bad" stroke-width="4">
          <path d="M40 8L49 29L70 38L49 47L40 68L31 47L10 38L31 29Z"/>
          <path d="M360 412L369 433L390 442L369 451L360 472L351 451L330 442L351 433Z"/>
          <path d="M157 9L182 23L200 4L218 23L243 9L233 46L167 46Z"/>
          <path d="M187 456Q153 432 150 452T189 466Q200 479 211 466Q252 475 250 452T213 456Q199 440 187 456Z"/>
        </g>
        <g fill="#9380ea" stroke="white" stroke-width="4">
          <circle cx="23" cy="240" r="14"/><circle cx="377" cy="240" r="14"/>
          <circle cx="352" cy="34" r="12"/><circle cx="46" cy="447" r="12"/>
        </g>
        </svg>"##)?;
    // Production artwork is decoded RGBA. Rasterize this SVG once before sampling patches.
    let frame = slint::Image::from_rgba8_premultiplied(frame.to_rgba8_premultiplied().unwrap());
    let images = ["🏆", "🌟", "🎧", "💎", "🪐"].map(|emoji| {
        crate::view::pieces(emoji.into())
            .row_data(0)
            .unwrap()
            .picture
    });
    ui.on_patches(crate::media::ornaments::patches);
    ui.on_skin(move |key, _| {
        let still = match key.as_str() {
            "1/1" => wide.clone(),
            "45/1" => frame.clone(),
            "3/1" => images[0].clone(),
            "6/1" => images[1].clone(),
            "7/1" => images[2].clone(),
            "8/1" => images[3].clone(),
            "9/1" => images[4].clone(),
            _ => return Default::default(),
        };
        crate::Skin {
            frame_outset: 24,
            frame_outsets: ModelRc::new(VecModel::from(vec![24, 16, 12, 16])),
            base: crate::ArtworkLayer {
                hollow: key == "45/1",
                cuts: if key == "45/1" {
                    crate::media::ornaments::grid_cuts(
                        [72; 4],
                        [400, 480],
                        None,
                        rble_desktop::FixedRegions {
                            corners: [true; 4],
                            edges: [
                                Some([300, 700]),
                                Some([400, 600]),
                                Some([280, 720]),
                                Some([400, 600]),
                            ],
                        },
                    )
                } else {
                    Default::default()
                },
                still,
                zoom: 1.,
                alpha: 1.,
                ..Default::default()
            },
            ..Default::default()
        }
    });
    ui.on_load_skin(|_, _| {});
    Ok(())
}

fn sample_equipment(author: i64) -> rble_desktop::Equipment {
    let item = |id, label: &str| rble_desktop::CosmeticRef {
        id,
        asset_id: id,
        revision: 1,
        label: Some(label.into()),
        text_only: false,
        image_only: false,
        background_color: None,
        color: None,
    };
    if author == 1 {
        rble_desktop::Equipment::from([
            (
                "title".into(),
                vec![rble_desktop::CosmeticRef {
                    color: Some("#087967".into()),
                    text_only: true,
                    ..item(4, "先锋")
                }],
            ),
            ("badge".into(), vec![item(1, "早期成员")]),
        ])
    } else {
        rble_desktop::Equipment::from([
            (
                "title".into(),
                vec![
                    item(2, "队长"),
                    rble_desktop::CosmeticRef {
                        color: Some("#9b5922".into()),
                        text_only: true,
                        ..item(5, "战术指导")
                    },
                ],
            ),
            (
                "badge".into(),
                vec![
                    item(3, "周冠军"),
                    item(1, "早期成员"),
                    item(6, "明星"),
                    item(7, "音乐达人"),
                    item(8, "大师"),
                    item(9, "探索者"),
                ],
            ),
        ])
    }
}

// Render a square sticker and a wide upload using only the bundled mascot.
fn sample_images(app: &MainWindow, directory: &Path) -> Result<(), Box<dyn std::error::Error>> {
    use rble_desktop::chat::{Attachment, Content, Run};
    use slint::platform::{PointerEventButton, WindowEvent};
    let ui = app.global::<State>();
    let mut page = sample_chat(&ui);
    page.pins.clear();
    page.channel.profile.announcement.clear();
    page.messages.truncate(4);
    for (i, (row, text)) in page
        .messages
        .iter_mut()
        .zip(["这版头像怎么样？", "", "我喜欢薄荷色！", ""])
        .enumerate()
    {
        row.quote = None;
        row.pinned = false;
        row.content = Some(Content {
            image_sizes: if text.is_empty() {
                vec![rble_desktop::chat::ImageSize {
                    upload_id: i as i64,
                    width: if i == 1 { 280 } else { 128 },
                    height: if i == 1 { 144 } else { 128 },
                }]
            } else {
                vec![]
            },
            text: text.into(),
            runs: if text.is_empty() {
                vec![]
            } else {
                vec![Run {
                    text: text.into(),
                    ..Default::default()
                }]
            },
            attachments: if text.is_empty() {
                vec![Attachment::Image {
                    upload_id: i as i64,
                }]
            } else {
                vec![]
            },
            card: None,
        });
    }
    let mint = image::load_from_memory(include_bytes!("../../assets/mint.png"))?.into_rgba8();
    let sunset = image::load_from_memory(include_bytes!("../../assets/sunset.png"))?.into_rgba8();
    let mut pair = image::RgbaImage::from_pixel(280, 144, image::Rgba([245, 252, 255, 255]));
    image::imageops::overlay(&mut pair, &mint, 8, 8);
    image::imageops::overlay(&mut pair, &sunset, 144, 8);
    let convert = |pixels: &image::RgbaImage| {
        slint::Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(
            pixels.as_raw(),
            pixels.width(),
            pixels.height(),
        ))
    };
    let square = convert(&mint);
    let sunset = convert(&sunset);
    let logo = slint::Image::load_from_svg_data(include_bytes!("../../assets/rble.svg"))?;
    let pair = convert(&pair);
    let reads = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let observed = reads.clone();
    ui.on_picture(move |key| {
        observed.borrow_mut().push(key.clone());
        crate::media::picture(key)
    });
    let capture = |name: &str| -> Result<(), Box<dyn std::error::Error>> {
        crate::media::clear_previews();
        snapshot(app, &directory.join(format!("windows-{name}-loading.png")))?;
        for (id, image) in [(1, &pair), (3, &square), (4, &sunset), (5, &logo)] {
            reads.borrow_mut().clear();
            crate::media::publish(rble_desktop::Preview::Image(id), image.clone());
            app.window().take_snapshot()?;
            let expected = format!("image/{id}");
            let actual = reads.borrow();
            assert!(
                actual.iter().all(|key| key.as_str() == expected),
                "unrelated thumbnail queried: {actual:?}"
            );
            if id == 3 {
                assert!(!actual.is_empty(), "visible photo did not refresh");
            }
        }
        snapshot(app, &directory.join(format!("windows-{name}.png")))?;
        // The sample has outgoing photos and an incoming text reply between
        // them. Decode must only repaint the right-hand part of the timeline.
        let before =
            image::open(directory.join(format!("windows-{name}-loading.png")))?.into_rgba8();
        let after = image::open(directory.join(format!("windows-{name}.png")))?.into_rgba8();
        assert_eq!(before.dimensions(), after.dimensions());
        let mut changes = 0;
        for (x, y, pixel) in before.enumerate_pixels() {
            if pixel != after.get_pixel(x, y) {
                assert!(x > before.width() / 2, "{name}: reply moved at {x}, {y}");
                changes += 1;
            }
        }
        assert!(changes > 1000, "missing photo preview");
        Ok(())
    };
    crate::messages::display(&ui, &page, 1, &[]);
    capture("images")?;
    let photos = |ids: &[i64]| {
        ids.iter()
            .map(|&upload_id| Attachment::Image { upload_id })
            .collect()
    };
    page.messages[1].content.as_mut().unwrap().attachments = photos(&[3, 4]);
    page.messages[3].content.as_mut().unwrap().attachments = photos(&[4, 5, 3, 1]);
    page.messages.remove(0);
    crate::messages::display(&ui, &page, 1, &[]);
    capture("stack")?;
    let window = app.window();
    let weak = app.as_weak();
    let opened = std::rc::Rc::new(std::cell::RefCell::new(slint::SharedString::new()));
    let selected = opened.clone();
    ui.on_file(move |action, value| {
        let app = weak.unwrap();
        let ui = app.global::<State>();
        // Opening also resets the previous viewer before starting the request.
        if action == "close" || action == "open" {
            ui.set_album(ModelRc::default());
            ui.set_photo_index(0);
            ui.set_viewer(false);
        }
        if action == "open" {
            selected.replace(value);
            ui.set_viewer_request(ui.get_viewer_request().wrapping_add(1));
            ui.set_viewer(true);
        }
    });
    let size = window.size().to_logical(window.scale_factor());
    let press = |position, end| {
        let button = PointerEventButton::Left;
        window.dispatch_event(WindowEvent::PointerMoved { position });
        window.dispatch_event(WindowEvent::PointerPressed { position, button });
        window.dispatch_event(WindowEvent::PointerMoved { position: end });
        window.dispatch_event(WindowEvent::PointerReleased {
            position: end,
            button,
        });
    };
    if std::env::var_os("RBLE_PREVIEW_POINTER").is_some() && size.width >= 1100. {
        use slint::Model;
        window.take_snapshot()?;
        let pair = slint::LogicalPosition::new(size.width - 130., 242.);
        press(pair, pair);
        assert_eq!(opened.borrow().as_str(), "image/4");
        assert_eq!(ui.get_album().row_count(), 2);
        ui.invoke_file("close".into(), "".into());
        window.take_snapshot()?;
        let top = slint::LogicalPosition::new(size.width - 180., 510.);
        let left = slint::LogicalPosition::new(top.x - 52., top.y);
        press(top, left);
        assert!(!ui.get_viewer(), "dragging must not open the viewer");
        window.take_snapshot()?;
        press(top, top);
        assert_eq!(opened.borrow().as_str(), "image/5");
        assert_eq!(ui.get_photo_index(), 1);
        assert_eq!(ui.get_album().row_count(), 4);
        ui.invoke_file("close".into(), "".into());
        println!("PASS photo pair, swipe and tap");
    }
    ui.set_viewing(false);
    ui.set_full_image(slint::Image::default());
    ui.on_picture(crate::media::picture);
    crate::media::clear_previews();
    println!("PASS per-image refresh and stable reply during incremental loads");
    window.dispatch_event(WindowEvent::PointerExited);
    println!("PASS square and wide thumbnails");
    Ok(())
}

fn preview_link(app: &MainWindow, directory: &Path) -> Result<(), Box<dyn std::error::Error>> {
    if std::env::var_os("RBLE_PREVIEW_POINTER").is_none() {
        return Ok(());
    }
    use slint::platform::{PointerEventButton, WindowEvent};
    let ui = app.global::<State>();
    let opened = std::rc::Rc::new(std::cell::RefCell::new(slint::SharedString::default()));
    let callback = opened.clone();
    ui.on_launch(move |target| *callback.borrow_mut() = target);
    let position = slint::LogicalPosition::new(475., 165.);
    app.window()
        .dispatch_event(WindowEvent::PointerMoved { position });
    for button in [PointerEventButton::Left, PointerEventButton::Right] {
        app.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        app.window()
            .dispatch_event(WindowEvent::PointerReleased { position, button });
        assert_eq!(
            opened.borrow().as_str(),
            "https://rble.example/guide?lang=zh&section=voice"
        );
    }
    snapshot(app, &directory.join("windows-link-menu.png"))?;
    let text = slint::platform::Key::Escape.into();
    app.window()
        .dispatch_event(WindowEvent::KeyPressed { text });
    app.window().dispatch_event(WindowEvent::PointerExited);
    Ok(())
}

fn sample_links(ui: &State) {
    use rble_desktop::chat::{Content, Run};
    let mut page = sample_chat(ui);
    page.pins.clear();
    page.channel.profile.announcement.clear();
    let examples = [
        (2, "https://rble.example/guide?lang=zh&section=voice"),
        (
            2,
            "可以先看看这个，或者直接打开 tg://resolve?domain=rble 。",
        ),
        (1, "收到，我试一下。"),
        (
            2,
            "https://rble.example/assets/archives/2026/channel/weekend/notes/how-to-get-started-with-a-long-message?from=group&tab=latest&ref=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        ),
        (
            1,
            "https://www.bilibili.com/video/BV1Y3mfzdEeC/?spm_id_from=sample",
        ),
    ];
    for (message, (author, text)) in page.messages.iter_mut().zip(examples) {
        message.author = author;
        message.platform = Some(if author == 1 { "macos" } else { "windows" }.into());
        message.equipment = sample_equipment(author);
        message.nickname = if author == 1 {
            "云雀 🐣"
        } else {
            "摩卡 👩‍💻"
        }
        .into();
        message.quote = None;
        message.pinned = false;
        let mut runs = vec![];
        let mut offset = 0;
        for (range, target) in rble_desktop::links::find(text) {
            if offset < range.start {
                runs.push(Run {
                    text: text[offset..range.start].into(),
                    ..Default::default()
                });
            }
            offset = range.end;
            runs.push(Run {
                player: rble_desktop::links::bilibili(&target, &text[range.clone()]),
                text: text[range].into(),
                url: Some(target),
                ..Default::default()
            });
        }
        if offset < text.len() {
            runs.push(Run {
                text: text[offset..].into(),
                ..Default::default()
            });
        }
        message.content = Some(Content {
            image_sizes: vec![],
            runs,
            text: text.into(),
            card: None,
            attachments: vec![],
        });
    }
    crate::messages::display(ui, &page, 1, &[]);
}

fn sample_chat(ui: &State) -> rble_desktop::chat::Snapshot {
    use rble_desktop::chat::*;
    let make = |id: i64, author, text: &str| Message {
        floor: None,
        id,
        author,
        platform: Some(if author == 1 { "macos" } else { "windows" }.into()),
        profile_revision: 1,
        nickname: if author == 1 {
            "云雀 🐣".into()
        } else {
            "摩卡 👩‍💻".into()
        },
        equipment: sample_equipment(author),
        avatar_asset_id: None,
        created_at: 1797595200 + id * 90,
        edited_at: None,
        pinned: false,
        content: Some(Content {
            image_sizes: vec![],
            attachments: vec![],
            text: text.into(),
            runs: vec![Run {
                text: text.into(),
                ..Default::default()
            }],
            card: None,
        }),
        quote: None,
    };
    let mut one = make(1, 2, "今晚一起打几局？");
    one.pinned = true;
    let mut two = make(2, 1, "我来！等我两分钟，马上上线。");
    two.quote = Some(Quote {
        id: 1,
        nickname: "摩卡".into(),
        summary: Some("今晚一起打几局？".into()),
    });
    let mut three = make(3, 2, "");
    three.content.as_mut().unwrap().card = Some(Card {
        title: "周五小队".into(),
        icon: "🎮".into(),
        fields: vec![
            Field {
                label: "集合时间".into(),
                value: "今晚 20:30".into(),
            },
            Field {
                label: "队伍状态".into(),
                value: "还缺一位，来就开！".into(),
            },
        ],
        url: None,
    });
    let mut four = make(4, 1, "带上我，**语音**已经连好啦。");
    four.content.as_mut().unwrap().runs = vec![
        Run {
            text: "带上我，".into(),
            ..Default::default()
        },
        Run {
            text: "语音".into(),
            bold: true,
            ..Default::default()
        },
        Run {
            text: "已经连好啦。".into(),
            ..Default::default()
        },
    ];
    let snapshot = Snapshot {
        channel: Channel {
            icon_upload_id: None,
            id: 1,
            instance: String::new(),
            profile: Profile {
                announcement: "周五晚 8 点半集合，记得先试一下麦克风。".into(),
                description: "集合与组队".into(),
                ..Default::default()
            },
        },
        access: Access {
            create_topic: true,
            upload: true,
            send: true,
            pin: true,
            moderate: true,
            configure: true,
        },
        revision: 6,
        pins: vec![one.clone()],
        messages: vec![one, two, three, four, make(5, 2, "出发！🚀 🎉")],
        before: None,
        delta: false,
        topics: vec![],
        topic: None,
        more_topics: None,
        peer_read: None,
        opener: None,
    };
    crate::messages::display(ui, &snapshot, 1, &[]);
    snapshot
}

// Exercise the actual virtualized list. Keep the data local and varied in
// height, including messages longer than a screen. No client login or microphone.
fn navigation(app: &MainWindow, directory: PathBuf) -> Timer {
    use crate::messages;
    let ui = app.global::<State>();
    ui.set_painting(true);
    ui.set_signed_in(true);
    ui.set_online(true);
    ui.set_browsing(1);
    ui.set_may_browse(true);
    ui.set_destination("消息定位测试".into());
    let mut page = sample_chat(&ui);
    let make = |id: i64| {
        let mut row = page.messages[1].clone();
        row.id = id;
        row.created_at += id * 120;
        row.quote = None;
        let text = format!(
            "第 {id} 条消息{}",
            "\n检查长短消息的定位。".repeat(if id % 13 == 0 { 28 } else { id as usize % 4 })
        );
        let content = row.content.as_mut().unwrap();
        content.text = text.clone();
        content.runs[0].text = text;
        row
    };
    let rows = (6..=120).map(make).collect::<Vec<_>>();
    page.messages.extend(rows);
    messages::clear_position(&ui);
    ui.set_posts(ModelRc::default());
    messages::display(&ui, &page, 1, &[]);
    let weak = app.as_weak();
    let mut step = -2;
    let mut waiting = 0;
    let timer = Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(260),
        move || {
            let Some(app) = weak.upgrade() else { return };
            let ui = app.global::<State>();
            if step > 9 {
                return;
            }
            if step < 0 {
                let _ = app.window().take_snapshot();
                step += 1;
                return;
            }
            // Force a real layout pass in preview runs where the display sleeps
            // and the compositor doesn't issue its normal redraw events.
            if ui.get_target_index() >= 0 || ui.get_restoring() || ui.get_reading_key() == "probe" {
                let _ = app.window().take_snapshot();
            }
            if (ui.get_target_index() >= 0
                || ((step == 0 || step == 6) && !ui.get_at_bottom())
                || step == 5 && ui.get_reading_key() == "probe")
                && waiting < 8
            {
                waiting += 1;
                return;
            }
            waiting = 0;
            snapshot(&app, &directory.join(format!("navigation-{step}.png")))
                .expect("navigation frame");
            println!(
                "navigation {step}, bottom {}, located {}, unread {}, reading {} + {}",
                ui.get_at_bottom(),
                ui.get_highlight_key(),
                ui.get_new_count(),
                ui.get_reading_key(),
                ui.get_reading_offset()
            );
            let click = |x, y| {
                use slint::platform::{PointerEventButton, WindowEvent};
                let position = slint::LogicalPosition::new(x, y);
                let button = PointerEventButton::Left;
                for event in [
                    WindowEvent::PointerMoved { position },
                    WindowEvent::PointerPressed { position, button },
                    WindowEvent::PointerReleased { position, button },
                ] {
                    app.window().dispatch_event(event);
                }
            };
            match step {
                0 => {
                    assert!(ui.get_at_bottom());
                    messages::position(&ui, &page, Some(37), Some(120));
                }
                1 => {
                    assert_eq!(ui.get_highlight_key(), "37");
                    assert!(!ui.get_at_bottom());
                    let mut next = page.messages[1].clone();
                    next.id = 121;
                    next.created_at = page.messages.last().unwrap().created_at + 30;
                    page.messages.push(next);
                    messages::display(&ui, &page, 1, &[]);
                }
                2 => {
                    assert_eq!(ui.get_new_count(), 1);
                    assert!(!ui.get_at_bottom());
                    messages::position(&ui, &page, Some(120), None);
                }
                3 => {
                    assert_eq!(ui.get_highlight_key(), "120");
                    // A second jump can arrive before the first seek has finished.
                    // It must win even when both destinations have different heights.
                    messages::position(&ui, &page, Some(38), None);
                    let window = app.as_weak();
                    let target = page.clone();
                    Timer::single_shot(Duration::from_millis(100), move || {
                        if let Some(app) = window.upgrade() {
                            let ui = app.global::<State>();
                            messages::position(&ui, &target, Some(13), Some(38));
                        }
                    });
                }
                4 => {
                    assert_eq!(ui.get_highlight_key(), "13");
                    assert_eq!(ui.get_return_key(), "38");
                    println!("PASS newest jump wins during an unfinished seek");
                    messages::restore(
                        &ui,
                        &page,
                        rble_desktop::ReadingPosition {
                            id: 13,
                            offset: 105,
                            latest: 120,
                        },
                    );
                    // Only the settled row's actual position can replace this sentinel.
                    ui.set_reading_key("probe".into());
                }
                5 => {
                    assert_eq!(ui.get_reading_key(), "13");
                    assert!(
                        (ui.get_reading_offset() - 105).abs() <= 2,
                        "reading offset {}",
                        ui.get_reading_offset()
                    );
                    assert_eq!(ui.get_new_count(), 1);
                    messages::position(&ui, &page, None, None);
                }
                6 => {
                    assert!(ui.get_at_bottom());
                    assert_eq!(ui.get_new_count(), 0);
                    println!("PASS variable height message navigation");
                    click(130., 102.); // Search expands filters.
                }
                7 => {
                    click(142., 143.); // Unread
                    assert_eq!(ui.get_inbox_filter(), 1);
                }
                8 => {
                    let size = app.window().size().to_logical(app.window().scale_factor());
                    let rail = (size.width * 0.285).clamp(308., 362.);
                    click(rail - 65., 102.); // Close search.
                    assert_eq!(ui.get_inbox_filter(), 2);
                    assert!(!ui.get_details());
                    click(rail + 104., 64.);
                }
                9 => {
                    assert!(ui.get_details());
                    assert!(ui.get_at_bottom());
                    println!("PASS search filters and chat title details");
                    let _ = slint::quit_event_loop();
                }
                _ => unreachable!(),
            }
            step += 1;
        },
    );
    timer
}
