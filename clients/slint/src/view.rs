use crate::{Labels, ListRow, Member, Piece, State};
use rble_desktop::{ConnectionRecord, Grant, Room, emoji};
use slint::{Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel};
use std::cell::RefCell;
use time::OffsetDateTime;

thread_local! {
    static PIXELS:RefCell<rble_desktop::render::TexturePool<String,Image>>=RefCell::new(rble_desktop::render::TexturePool::new(1024*1024));
    static GLYPHS:RefCell<emoji::Renderer>=RefCell::new(emoji::Renderer::default());
}
// Keep the ListView's model identity and viewport when a roster changes.
// Speaking transitions already update an individual row in speaking_rows.
pub(crate) fn update_rows<T: Clone + PartialEq + 'static>(
    model: ModelRc<T>,
    data: Vec<T>,
) -> ModelRc<T> {
    let Some(rows) = model.as_any().downcast_ref::<VecModel<T>>() else {
        return ModelRc::new(VecModel::from(data));
    };
    while rows.row_count() > data.len() {
        rows.remove(rows.row_count() - 1);
    }
    for (index, row) in data.into_iter().enumerate() {
        match rows.row_data(index) {
            Some(old) if old != row => rows.set_row_data(index, row),
            None => rows.push(row),
            _ => (),
        }
    }
    model
}

pub fn release_images() {
    GLYPHS.with_borrow_mut(emoji::Renderer::clear);
    PIXELS.with_borrow_mut(|cache| cache.clear());
}
fn glyph(font: &mut emoji::Renderer, s: &str) -> Option<Image> {
    PIXELS.with_borrow_mut(|cache| {
        let key = s.to_owned();
        if let Some(image) = cache.get(&key) {
            return Some(image.clone());
        }
        let data = font.render(s, 64)?;
        let bitmap = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&data, 64, 64);
        let image = Image::from_rgba8_premultiplied(bitmap);
        cache.put(key, data.len(), image.clone());
        Some(image)
    })
}
pub fn pieces(text: SharedString) -> ModelRc<Piece> {
    GLYPHS.with_borrow_mut(|font| {
        emoji::runs(&text)
            .into_iter()
            .map(|(s, is_emoji)| {
                if is_emoji && let Some(picture) = glyph(font, s) {
                    Piece {
                        text: s.into(),
                        picture,
                        emoji: true,
                    }
                } else {
                    Piece {
                        text: s.into(),
                        ..Piece::default()
                    }
                }
            })
            .collect::<Vec<_>>()
            .as_slice()
            .into()
    })
}
pub fn stamp(t: i64) -> String {
    let Ok(d) = OffsetDateTime::from_unix_timestamp(t) else {
        return String::new();
    };
    let d = d.to_offset(time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC));
    format!(
        "{}-{:02}-{:02} {:02}:{:02}",
        d.year(),
        d.month() as u8,
        d.day(),
        d.hour(),
        d.minute()
    )
}
fn paint_color(hex: &str) -> Option<slint::Color> {
    let digits = hex.strip_prefix('#')?;
    if !matches!(digits.len(), 6 | 8) || !digits.bytes().all(|v| v.is_ascii_hexdigit()) {
        return None;
    }
    let code = u32::from_str_radix(digits, 16).ok()?;
    Some(slint::Color::from_argb_encoded(if digits.len() == 8 {
        code.rotate_right(8)
    } else {
        0xff000000 | code
    }))
}
pub fn title_paint(hex: &str) -> crate::TitlePaint {
    let ink = paint_color(hex).unwrap_or_else(|| slint::Color::from_argb_encoded(0xff383b8c));
    let luminance = relative_luminance(ink);
    let bg = if luminance >= 0.18 {
        0x000000
    } else if luminance <= 0.13 {
        0xedeefe
    } else {
        0xffffff
    };
    crate::TitlePaint {
        ink,
        surface: slint::Color::from_argb_encoded(0xff00_0000 | bg),
    }
}
fn relative_luminance(ink: slint::Color) -> f32 {
    let rgb = ink.as_argb_encoded();
    let [r, g, b] = [16, 8, 0].map(|shift| {
        let x = ((rgb >> shift) & 255) as f32 / 255.;
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// Prefer the exact catalog revision of a worn avatar. Only personal
/// uploads use the unversioned avatar key.
pub fn portrait(data: Option<&rble_desktop::chat::Portrait>) -> Labels {
    let Some(data) = data else {
        return Labels::default();
    };
    let mut result = labels(&data.equipment);
    if result.avatar.is_empty() {
        result.avatar = crate::media::avatar(data.avatar_asset_id);
    }
    result
}

pub fn labels(equipment: &rble_desktop::Equipment) -> Labels {
    let key = |item: &rble_desktop::CosmeticRef| {
        if item.text_only {
            return SharedString::default();
        }
        SharedString::from(format!("{}/{}", item.asset_id, item.revision))
    };
    let first = |slot: &str| {
        equipment
            .get(slot)
            .and_then(|v| v.first())
            .map(key)
            .unwrap_or_default()
    };
    let named = |slot: &str| {
        equipment
            .get(slot)
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                let v = entry.label.as_deref()?.trim();
                (!v.is_empty() && v.chars().count() <= 64 && !v.chars().any(char::is_control))
                    .then_some((v, entry))
            })
    };
    let (badges, images): (Vec<_>, Vec<_>) = named("badge")
        .take(16)
        .map(|(name, item)| (name, key(item)))
        .unzip();
    let titles = named("title")
        .take(16)
        .map(|(name, item)| crate::WornTitle {
            caption: name.into(),
            art: key(item),
            image_only: item.image_only,
            paint: {
                let mut paint = title_paint(item.color.as_deref().unwrap_or_default());
                if let Some(bg) = item.background_color.as_deref().and_then(paint_color) {
                    paint.surface = bg;
                }
                paint
            },
        })
        .collect::<Vec<_>>();
    let profile_ink = equipment
        .get("profile_background")
        .and_then(|v| v.first()?.color.as_deref())
        .and_then(paint_color)
        .unwrap_or(slint::Color::from_rgb_u8(54, 73, 100));
    Labels {
        all_titles: titles
            .iter()
            .map(|v| v.caption.as_str())
            .collect::<Vec<_>>()
            .join("  ·  ")
            .into(),
        titles: ModelRc::new(VecModel::from(titles)),
        frame: first("avatar_frame"),
        avatar: first("avatar"),
        bubble: first("chat_bubble"),
        profile: first("profile_background"),
        profile_ink,
        profile_light_ink: relative_luminance(profile_ink) >= 0.18,
        backdrop: first("ui_background"),
        all_badges: badges.join("  ·  ").into(),
        badge_art: ModelRc::new(VecModel::from(images)),
        badges: ModelRc::new(VecModel::from(
            badges
                .into_iter()
                .map(SharedString::from)
                .collect::<Vec<_>>(),
        )),
    }
}
pub fn connection(quality: Option<rble_desktop::chat::LinkQuality>) -> crate::Connection {
    use rble_desktop::chat::{LinkGrade, VoiceTransport};
    let Some(quality) = quality else {
        return Default::default();
    };
    let stats = quality.stats;
    let (grade, label) = match quality.grade {
        LinkGrade::Good => (1, "良好"),
        LinkGrade::Fair => (2, "一般"),
        LinkGrade::Poor => (3, "较差"),
    };
    let transport = match stats.transport {
        VoiceTransport::Udp => "UDP",
        VoiceTransport::Tls => "TCP / TLS",
    };
    let mut details = format!("{label} · {transport} 往返 {} ms", stats.rtt_ms);
    if let (Some(loss), Some(late)) = (stats.loss_per_mille, stats.late_per_mille) {
        details.push_str(&format!(
            " · 上行丢包 {:.1}% · 迟到 {:.1}%",
            f64::from(loss) / 10.,
            f64::from(late) / 10.
        ));
    }
    crate::Connection {
        grade,
        delay: format!("{} ms", stats.rtt_ms).into(),
        details: details.into(),
    }
}
pub fn platform(value: Option<&str>) -> SharedString {
    match value {
        Some(name @ ("windows" | "macos" | "ios" | "android" | "watchos")) => name.into(),
        _ => SharedString::default(),
    }
}

pub fn room(ui: &State, room: &Room, active: &[u32], occupants: &[rble_desktop::chat::Occupant]) {
    ui.set_current(room.current as i32);
    ui.set_udp(room.udp);
    ui.set_channel_name(
        room.navigation
            .iter()
            .find(|l| l.id == Some(room.current))
            .map_or("语音频道", |l| l.name.as_str())
            .into(),
    );
    if ui.get_browsing() != room.current as i32 {
        return;
    }
    let links: std::collections::HashMap<_, _> = occupants.iter().map(|p| (p.id, p)).collect();
    let members = room
        .members
        .iter()
        .filter(|m| m.member.channel == room.current)
        .map(|m| {
            let u = &m.member;
            let occupant = u.user_id.and_then(|id| links.get(&i64::from(id)));
            let mut worn = labels(&m.equipment);
            if let Some(current) = occupant.and_then(|o| o.portrait.as_ref()) {
                let fresh = portrait(Some(current));
                worn.avatar = fresh.avatar;
                worn.frame = fresh.frame;
            }
            Member {
                away: occupant.is_some_and(|p| p.away),
                can_moderate: occupant.is_some_and(|p| p.managed_mute.is_some()),
                managed_mute: occupant.and_then(|p| p.managed_mute).unwrap_or(false),
                platform: platform(occupant.and_then(|p| p.platform.as_deref())),
                connection: connection(occupant.and_then(|p| p.quality)),
                picture: crate::media::avatar(
                    m.avatar_asset_id
                        .or_else(|| occupant.and_then(|o| o.portrait.as_ref()?.avatar_asset_id)),
                ),
                labels: worn,
                id: u.session as i32,
                volume: i32::from(m.volume),
                user_id: u.user_id.unwrap_or(0) as i32,
                name: m.display.as_str().into(),
                username: u.username.as_str().into(),
                letter: emoji::initial(&m.display).into(),
                location: format!("{} {}", m.flag, m.region).into(),
                level: m
                    .level
                    .map(|n| format!("    Lv.{n}").into())
                    .unwrap_or_default(),
                muted: u.muted || u.suppressed || u.self_muted,
                deaf: u.deafened || u.self_deafened,
                mine: u.session == room.session,
                talking: active.contains(&u.session),
            }
        })
        .collect::<Vec<_>>();
    ui.set_members(update_rows(ui.get_members(), members));
}
// The tooltip can reuse the visible roster. Hover never fetches another
// member's private account information or reads connection history.
pub fn profile_detail(author: SharedString, members: ModelRc<Member>) -> SharedString {
    let id = author.parse::<i32>().unwrap_or_default();
    let mut detail = format!("成员 #{author}");
    if id > 0
        && let Some(person) = members.iter().find(|person| person.user_id == id)
    {
        if !person.username.is_empty() {
            detail = format!("@{}", person.username);
        }
        for field in [person.level.trim(), person.location.trim()] {
            if !field.is_empty() {
                detail.push_str("  ·  ");
                detail.push_str(field);
            }
        }
    }
    detail.into()
}

pub fn speakers(ui: &State, active: &[u32]) {
    speaking_rows(ui.get_members(), active);
}
pub fn speaking_rows(members: ModelRc<Member>, active: &[u32]) {
    for i in 0..members.row_count() {
        if let Some(mut row) = members.row_data(i) {
            let now = row.id != 0 && active.contains(&(row.id as u32));
            if row.talking != now {
                row.talking = now;
                members.set_row_data(i, row);
            }
        }
    }
}
pub fn history(ui: &State, items: &[ConnectionRecord]) {
    let rows = items
        .iter()
        .map(|r| {
            let source = match r.source.as_str() {
                "voice" => "语音",
                "ws" => "事件连接",
                "login" => "登录",
                "register" => "注册",
                _ => "连接",
            };
            let address = if ui.get_reveal() {
                r.ip.as_str()
            } else {
                "••••••••"
            };
            ListRow {
                title: format!("{source}    {address}").into(),
                subtitle: format!(
                    "{}   {}",
                    stamp(r.at),
                    r.region.as_deref().unwrap_or_default()
                )
                .into(),
                ..ListRow::default()
            }
        })
        .collect::<Vec<_>>();
    ui.set_history(ModelRc::new(VecModel::from(rows)));
}

pub fn outfit(items: &[Grant], selected: &[i64]) -> Labels {
    let mut equipment = rble_desktop::Equipment::default();
    for id in selected {
        let Some(grant) = items.iter().find(|item| item.grant_id == *id) else {
            continue;
        };
        equipment
            .entry(grant.kind.clone())
            .or_default()
            .push(rble_desktop::CosmeticRef {
                id: grant.cosmetic_id,
                asset_id: grant.asset_id,
                revision: grant.revision,
                text_only: grant.text_only,
                image_only: grant.image_only,
                background_color: grant.background_color.clone(),
                label: Some(grant.label.as_ref().unwrap_or(&grant.name).clone()),
                color: grant.color.clone(),
            });
    }
    labels(&equipment)
}

pub fn wardrobe(ui: &State, items: &[Grant], equipped: &[i64]) {
    let mut rows = items
        .iter()
        .map(|grant| {
            let kind = match grant.kind.as_str() {
                "avatar" => "头像",
                "avatar_frame" => "头像框",
                "title" => "头衔",
                "badge" => "徽章",
                "chat_bubble" => "聊天气泡",
                "profile_background" => "资料卡边框",
                "ui_background" => "界面背景",
                _ => "装扮",
            };
            let expiry = grant
                .expires_at
                .map(|t| format!("  ·  {} 到期", stamp(t)))
                .unwrap_or_default();
            let rank = equipped.iter().position(|id| *id == grant.grant_id);
            (
                rank.unwrap_or(usize::MAX),
                grant.kind.as_str(),
                crate::WardrobeRow {
                    earlier: false,
                    later: false,
                    art: if !grant.text_only && grant.revision > 0 {
                        format!("{}/{}", grant.asset_id, grant.revision).into()
                    } else {
                        Default::default()
                    },
                    item: ListRow {
                        key: grant.grant_id.to_string().into(),
                        title: grant.name.as_str().into(),
                        subtitle: format!("{kind}{expiry}").into(),
                        badge: grant.kind == "badge",
                        active: rank.is_some(),
                        ..Default::default()
                    },
                },
            )
        })
        .collect::<Vec<_>>();
    rows.sort_by_key(|(k, _, _)| *k);
    for kind in ["title", "badge"] {
        let mut previous: Option<&mut crate::WardrobeRow> = None;
        for (_, slot, row) in &mut rows {
            if row.item.active && *slot == kind {
                row.earlier = previous.is_some();
                if let Some(last) = previous.replace(row) {
                    last.later = true;
                }
            }
        }
    }
    ui.set_wardrobe(ModelRc::new(VecModel::from(
        rows.into_iter().map(|(_, _, v)| v).collect::<Vec<_>>(),
    )));
}
pub fn equipment(items: &[Grant], equipped: &[i64], id: i64, direction: i32) -> Option<Vec<i64>> {
    let item = items.iter().find(|g| g.grant_id == id)?;
    let ordered = matches!(item.kind.as_str(), "badge" | "title");
    let same_slot = |n: i64| items.iter().any(|g| g.grant_id == n && g.kind == item.kind);
    let mut selected = equipped.to_vec();
    if let Some(i) = selected.iter().position(|&n| n == id) {
        if direction == 0 {
            selected.remove(i);
        } else if ordered {
            let positions = selected
                .iter()
                .enumerate()
                .filter(|(_, n)| same_slot(**n))
                .map(|(pos, _)| pos)
                .collect::<Vec<_>>();
            let at = positions.iter().position(|&pos| pos == i)?;
            selected.swap(
                i,
                *positions.get(at.checked_add_signed(direction as isize)?)?,
            );
        } else {
            return None;
        }
    } else if direction == 0 {
        selected.retain(|&other| {
            !items.iter().any(|g| {
                g.grant_id == other
                    && (g.cosmetic_id == item.cosmetic_id || g.kind == item.kind && !ordered)
            })
        });
        if selected.len() >= 37
            || ordered && selected.iter().filter(|&&n| same_slot(n)).count() >= 16
        {
            return None;
        }
        selected.push(id);
    } else {
        return None;
    }
    Some(selected)
}
pub fn device_options(list: Vec<String>, selected: &str) -> (ModelRc<SharedString>, i32) {
    let mut values = vec![SharedString::from("系统默认")];
    values.extend(list.into_iter().map(Into::into));
    let index = if selected.is_empty() {
        0
    } else {
        values
            .iter()
            .position(|s| s == selected)
            .unwrap_or_else(|| {
                values.push(selected.into());
                values.len() - 1
            })
    };
    (ModelRc::new(VecModel::from(values)), index as i32)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn grant(id: i64, kind: &str) -> Grant {
        Grant {
            grant_id: id,
            cosmetic_id: id,
            kind: kind.into(),
            name: String::new(),
            expires_at: None,
            asset_id: 1,
            text_only: false,
            image_only: false,
            background_color: None,
            revision: 1,
            label: None,
            color: None,
        }
    }
    #[test]
    fn appearance_respects_wear_order_and_supports_an_older_catalog() {
        let item = |id, label: Option<&str>| rble_desktop::CosmeticRef {
            id,
            asset_id: id,
            revision: 1,
            label: label.map(String::from),
            text_only: false,
            image_only: false,
            background_color: None,
            color: None,
        };
        let data = rble_desktop::Equipment::from([
            (
                "title".into(),
                vec![item(3, Some("领航员")), item(5, Some("主持人"))],
            ),
            (
                "badge".into(),
                vec![
                    item(2, Some("周冠军")),
                    item(1, Some("先锋")),
                    item(4, None),
                ],
            ),
        ]);
        let shown = labels(&data);
        assert_eq!(shown.titles.row_data(0).unwrap().caption, "领航员");
        assert_eq!(shown.titles.row_data(1).unwrap().caption, "主持人");
        assert_eq!(shown.badges.row_data(0).unwrap(), "周冠军");
        assert_eq!(shown.all_badges, "周冠军  ·  先锋");
        assert_eq!(labels(&Default::default()).badges.row_count(), 0);
    }
    #[test]
    fn reorder_titles_and_badges_independently_and_replace_single_slots() {
        let items = [
            grant(1, "badge"),
            grant(2, "title"),
            grant(3, "badge"),
            grant(4, "title"),
            grant(5, "avatar"),
            grant(6, "avatar"),
        ];
        assert_eq!(equipment(&items, &[1, 2, 3], 4, 0), Some(vec![1, 2, 3, 4]));
        assert_eq!(
            equipment(&items, &[1, 2, 3, 4], 4, -1),
            Some(vec![1, 4, 3, 2])
        );
        assert_eq!(equipment(&items, &[5, 2, 4], 6, 0), Some(vec![2, 4, 6]));
        let titles = outfit(&items, &[4, 2]);
        assert_eq!(
            titles.titles.row_count(),
            0,
            "empty labels are never rendered"
        );
        assert_eq!(equipment(&items, &[1, 2, 3], 1, 1), Some(vec![3, 2, 1]));
        assert_eq!(equipment(&items, &[1, 2, 3], 1, -1), None);
        assert_eq!(equipment(&items, &[1, 2, 3], 2, 0), Some(vec![1, 3]));
    }
    #[test]
    fn fitting_uses_title_text_and_badge_order_without_modifying_worn_ids() {
        let mut title = grant(17, "title");
        title.name = "内部名称".into();
        title.label = Some("🏆 队长".into());
        title.text_only = true;
        let mut items: Vec<_> = (1..=16).map(|n| grant(n, "badge")).collect();
        items[0].name = "第一".into();
        items[1].name = "第二".into();
        items.push(title);
        items.push(grant(18, "badge"));
        let equipped = vec![1, 2, 17];
        let fitting = equipment(&items, &equipped, 2, -1).unwrap();
        let labels = outfit(&items, &fitting);
        assert_eq!(equipped, vec![1, 2, 17]);
        assert_eq!(labels.all_badges, "第二  ·  第一");
        let title = labels.titles.row_data(0).unwrap();
        assert_eq!(title.caption, "🏆 队长");
        assert!(title.art.is_empty());
        assert!(equipment(&items, &(1..=17).collect::<Vec<_>>(), 18, 0).is_none());
    }
    #[test]
    fn chinese_and_color_emoji_in_one_row() {
        let row = pieces("队友 🇨🇳 👩‍💻".into());
        assert_eq!(row.row_count(), 4);
        for n in [1, 3] {
            let segment = row.row_data(n).unwrap();
            assert!(segment.emoji && segment.picture.size().width == 64);
        }
    }
}
