//! Read-only previews of public DEND tables. A browser visit to an invitation
//! may take a seat, so never load that page to obtain a preview.
use crate::links::{TABLE_ORIGIN, table_code};
use serde::{Deserialize, Serialize};
#[cfg(not(target_os = "watchos"))]
use std::time::{Duration, Instant};

const MAX_LIST: usize = 256 * 1024;
#[cfg(not(target_os = "watchos"))]
const CACHE: Duration = Duration::from_secs(5);

#[derive(Clone, Serialize, PartialEq, Eq)]
pub struct Table {
    pub code: String,
    pub game: String,
    pub host: String,
    pub seats: String,
    pub state: &'static str,
    pub target: String,
}

type List = Vec<Room>;

// Ignore malformed entries individually. An invalid player count must
// never be interpreted as an open seat.
fn parse_list(bytes: &[u8]) -> Option<List> {
    #[derive(Deserialize)]
    struct Response {
        rooms: Vec<serde_json::Value>,
    }
    if bytes.len() > MAX_LIST {
        return None;
    }
    let response: Response = serde_json::from_slice(bytes).ok()?;
    Some(
        response
            .rooms
            .into_iter()
            .filter_map(|r| serde_json::from_value(r).ok())
            .collect(),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Room {
    room_id: String,
    game: String,
    game_name: Option<String>,
    mahjong_mode: Option<String>,
    host_name: Option<String>,
    player_count: u32,
    max_players: u32,
    phase: Option<String>,
    #[serde(default)]
    is_private: bool,
}

fn label(s: &str) -> String {
    s.trim().chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}'))
        .take(32).collect()
}

impl Room {
    fn title(&self) -> String {
        let name = match self.game.as_str() {
            "mahjong-sichuan" | "mahjong" => match self.mahjong_mode.as_deref() {
                Some("mcr") => "国标麻将",
                Some("riichi") => "立直麻将",
                Some("cantonese") => "广东麻将",
                Some("sichuan") => "四川麻将",
                _ => self
                    .game_name
                    .as_deref()
                    .filter(|s| s.contains("麻将"))
                    .unwrap_or("麻将"),
            },
            _ if let Some(name) = self.game_name.as_deref().filter(|s| !s.trim().is_empty()) => {
                name
            }
            "tictactoe" => "井字棋",
            "gomoku" => "五子棋",
            "davinci" => "达芬奇密码",
            "uno" => "UNO",
            "doudizhu" => "斗地主",
            "exploding-kittens" => "爆炸猫",
            "rummikub" => "魔力桥",
            "sudoku" => "数独",
            "twentyfour" => "24 点",
            "minesweeper" => "扫雷竞速",
            "numberbomb" => "数字炸弹",
            "oldmaid" => "抽鬼牌",
            "liarsbar" => "骗子酒馆",
            "bigtwo" => "大老二",
            "texas" => "德州扑克",
            "flightchess" => "飞行棋",
            "snakebattle" => "贪吃蛇大乱斗",
            "chinesechess" => "中国象棋",
            "chess" => "国际象棋",
            "checkers" => "西洋跳棋",
            "connect4" => "四子棋",
            "reversi" => "黑白棋",
            "go9" => "九路围棋",
            "monopoly" => "大富翁",
            "suikabattle" => "合成大西瓜",
            "sheeptile" => "羊了个羊",
            "drawguess" => "你画我猜",
            "battleship" => "战舰",
            "hearts" => "红心大战",
            "truthdare" => "真心话大冒险",
            "werewolf" => "狼人杀",
            "sanguo" => "三国身份局",
            "undercover" => "谁是卧底",
            "paodekuai" => "跑得快",
            "quizrace" => "快问快答",
            "blackjack" => "二十一点",
            "liarsdice" => "大话骰",
            "pool" => "台球",
            "guandan" => "掼蛋",
            value => value,
        };
        label(name)
    }
}

#[derive(Default)]
struct Directory {
    waiting: Option<List>,
    playing: Option<List>,
}

impl Directory {
    fn lookup(&self, code: &str) -> Table {
        let mut table = Table {
            code: code.into(),
            game: "桌游邀请".into(),
            host: String::new(),
            seats: String::new(),
            state: if self.waiting.is_some() && self.playing.is_some() {
                "missing"
            } else {
                "offline"
            },
            target: format!("{TABLE_ORIGIN}/?room={code}"),
        };
        // A transition can briefly put a room in both lists. Prefer watching.
        let active = self
            .playing
            .iter()
            .flatten()
            .find(|r| r.room_id == code && r.phase.as_deref() == Some("playing"));
        let waiting = self.waiting.iter().flatten().find(|r| r.room_id == code);
        let Some(r) = active.or(waiting) else {
            return table;
        };
        if r.is_private
            || r.max_players == 0
            || r.player_count > r.max_players
            || matches!(r.phase.as_deref(), Some("finished" | "ended" | "closed"))
        {
            return table;
        }
        let game = r.title();
        if !game.is_empty() {
            table.game = game;
        }
        table.host = label(r.host_name.as_deref().unwrap_or_default());
        table.seats = format!("{}/{}", r.player_count, r.max_players);
        table.state = if r.phase.as_deref() == Some("playing") {
            "playing"
        } else if r.player_count == r.max_players {
            "full"
        } else {
            "waiting"
        };
        if table.state != "waiting" {
            table.target = format!("{TABLE_ORIGIN}/watch.html?room={code}");
        }
        table
    }
}

/// watchOS supplies bounded public responses using URLSession. The same
/// allowlist, state transitions, and destination policy apply on all devices.
#[cfg(target_os = "watchos")]
pub fn from_lists(code: &str, waiting: &[u8], playing: &[u8]) -> Option<Table> {
    table_code(code).then(|| {
        Directory {
            waiting: parse_list(waiting),
            playing: parse_list(playing),
        }
        .lookup(&code.to_ascii_uppercase())
    })
}

// The HTTP lobby is untrusted. Never attach a community session or cookies,
// follow redirects, load remote art, or take any destination from its JSON.
#[cfg(not(target_os = "watchos"))]
async fn list(client: &reqwest::Client, name: &'static str) -> Option<List> {
    let mut res = client
        .get(format!("{TABLE_ORIGIN}/api/{name}"))
        .header("Cache-Control", "no-cache")
        .send()
        .await
        .ok()?;
    if res.status() != reqwest::StatusCode::OK
        || res.content_length().is_some_and(|n| n > MAX_LIST as u64)
    {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = res.chunk().await.ok()? {
        if bytes.len() + chunk.len() > MAX_LIST {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    parse_list(&bytes)
}

/// A signed-in client shares one short-lived directory across visible cards.
/// Only matching entries reach the UI. No background polling or disk cache.
#[cfg(not(target_os = "watchos"))]
#[derive(Default)]
pub struct Lobby {
    cache: Option<(Instant, Directory)>,
}

#[cfg(not(target_os = "watchos"))]
impl Lobby {
    pub async fn preview(&mut self, code: &str) -> Option<Table> {
        if !table_code(code) {
            return None;
        }
        let code = code.to_ascii_uppercase();
        if let Some((at, directory)) = &self.cache
            && at.elapsed() < CACHE
        {
            return Some(directory.lookup(&code));
        }
        let mut directory = Directory::default();
        if let Ok(client) = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(3))
            .build()
        {
            (directory.waiting, directory.playing) =
                tokio::join!(list(&client, "rooms"), list(&client, "watch"));
        }
        let table = directory.lookup(&code);
        self.cache = Some((Instant::now(), directory));
        Some(table)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lobby(count: u32) -> Directory {
        let data = serde_json::json!({"rooms": [
            null,
            {"roomId":"AA1","playerCount":null},
            {"roomId":"AA1","game":"mahjong-sichuan","mahjongMode":"mcr",
             "hostName":" 云\u{202e}雀\n", "playerCount":count,"maxPlayers":4,
             "target":"https://invalid.example/"}
        ]});
        Directory {
            waiting: parse_list(&serde_json::to_vec(&data).unwrap()),
            playing: Some(vec![]),
        }
    }

    #[test]
    fn seats_and_live_games_control_the_action() {
        let mut lobby = lobby(3);
        let room = lobby.lookup("AA1");
        assert_eq!(room.game, "国标麻将");
        assert_eq!(room.host, "云雀");
        assert_eq!(room.seats, "3/4");
        assert_eq!(room.state, "waiting");
        assert_eq!(room.target, format!("{TABLE_ORIGIN}/?room=AA1"));
        let watch = format!("{TABLE_ORIGIN}/watch.html?room=AA1");
        lobby.waiting.as_mut().unwrap()[0].player_count = 4;
        assert_eq!(lobby.lookup("AA1").state, "full");
        assert_eq!(lobby.lookup("AA1").target, watch);

        lobby.waiting.as_mut().unwrap()[0].player_count = 3;
        lobby.playing = parse_list(br#"{"rooms":[{"roomId":"AA1","phase":"playing","game":"gomoku","playerCount":1,"maxPlayers":2}]}"#);
        let room = lobby.lookup("AA1");
        assert_eq!(room.game, "五子棋");
        assert_eq!(room.state, "playing");
        assert_eq!(room.target, watch);
    }

    #[test]
    fn stale_private_and_invalid_rows_never_supply_a_host_or_join_action() {
        let mut dir = lobby(5);
        assert_eq!(dir.lookup("AA1").state, "missing");
        dir.waiting.as_mut().unwrap()[0].player_count = 2;
        dir.waiting.as_mut().unwrap()[0].is_private = true;
        let room = dir.lookup("AA1");
        assert_eq!(room.state, "missing");
        assert!(room.host.is_empty() && room.seats.is_empty());
        assert_eq!(dir.lookup("BB2").state, "missing");
        dir.waiting = parse_list(br#"{"rooms":null}"#);
        assert_eq!(dir.lookup("AA1").state, "offline");
        assert!(parse_list(&vec![b' '; MAX_LIST + 1]).is_none());
    }
}
