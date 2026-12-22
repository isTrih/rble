//! Local desktop appearance. Keep the small preferences and installed fonts
//! with the existing client database, never with account credentials or media.
mod catalog;
use crate::{FontEntry, LoginWindow, MainWindow, State, VoiceWindow};
use catalog::Result;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use slint::{
    ComponentHandle, ModelRc, VecModel, Weak,
    fontique_011::{fontique, shared_collection},
};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

const DEFAULT: &str = "nowar";
const DB_ERROR: &str = "无法保存本机偏好，请检查磁盘空间。";
const LOAD_ERROR: &str = "字体不可用，请选择其他字体。";

fn default_transparency() -> i32 {
    35
}

#[derive(Serialize, Deserialize)]
struct Layout {
    #[serde(default = "default_transparency")]
    transparency: i32,
    dock: i32,
    channels: i32,
    people: i32,
    settings: i32,
    font: String,
}
impl Layout {
    fn apply(self, ui: &State) {
        ui.set_overlay_transparency(self.transparency.clamp(0, 85));
        ui.set_dock_width(self.dock.clamp(60, 208));
        ui.set_channels_width(self.channels.clamp(230, 424));
        ui.set_people_width(self.people.clamp(238, 426));
        ui.set_settings_width(self.settings.clamp(190, 312));
        ui.set_font_key(self.font.into());
    }
    fn save(ui: &State, file: &Path) -> Result<()> {
        let layout = Self {
            transparency: ui.get_overlay_transparency(),
            dock: ui.get_dock_width(),
            channels: ui.get_channels_width(),
            people: ui.get_people_width(),
            settings: ui.get_settings_width(),
            font: ui.get_font_key().to_string(),
        };
        let text = serde_json::to_string(&layout).map_err(|_| DB_ERROR)?;
        database(file)?
            .execute(
                "INSERT OR REPLACE INTO desktop_layout(id,settings) VALUES(1,?)",
                [text],
            )
            .map_err(|_| DB_ERROR)?;
        Ok(())
    }
}

fn database(file: &Path) -> Result<Connection> {
    let db = Connection::open(file).map_err(|_| DB_ERROR)?;
    db.busy_timeout(Duration::from_millis(80))
        .map_err(|_| DB_ERROR)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA cache_size=-384;
        CREATE TABLE IF NOT EXISTS desktop_layout(id INTEGER PRIMARY KEY CHECK(id=1), settings TEXT NOT NULL) STRICT;
        CREATE TABLE IF NOT EXISTS desktop_fonts(
            id TEXT PRIMARY KEY, title TEXT NOT NULL, digest TEXT NOT NULL,
            face BLOB NOT NULL CHECK(length(face) BETWEEN 256 AND 37748736)
        ) STRICT;").map_err(|_|DB_ERROR)?;
    Ok(db)
}

struct Face {
    key: String,
    name: String,
    bytes: Vec<u8>,
}

impl Face {
    fn builtin() -> Result<Self> {
        let bytes = zstd::bulk::decompress(
            include_bytes!("../fonts/NowarRounded-CN.ttf.zst"),
            catalog::MAX_FONT,
        )
        .map_err(|_| LOAD_ERROR)?;
        Ok(Self {
            key: DEFAULT.into(),
            name: "有爱圆体 · Nowar Rounded".into(),
            bytes,
        })
    }
    fn from_disk(path: &Path, key: String) -> Result<Self> {
        if key == DEFAULT {
            return Self::builtin();
        }
        if matches!(key.as_str(), "system" | "server") {
            let name = if key == "system" {
                "系统默认"
            } else {
                "跟随社区"
            };
            return Ok(Self {
                key,
                name: name.into(),
                bytes: Vec::new(),
            });
        }
        let (name, digest, bytes): (String, String, Vec<u8>) = database(path)?
            .query_row(
                "SELECT title,digest,face FROM desktop_fonts WHERE id=? AND length(face)<=?",
                params![key, catalog::MAX_FONT as i64],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(|_| LOAD_ERROR)?;
        if catalog::fingerprint(&bytes) != digest {
            return Err(LOAD_ERROR);
        }
        catalog::validate(&bytes)?;
        Ok(Self { key, name, bytes })
    }
    fn save(path: &Path, bytes: Vec<u8>, description: Option<(String, String)>) -> Result<Self> {
        let family = catalog::validate(&bytes)?;
        let digest = catalog::fingerprint(&bytes);
        let (key, name) = description.unwrap_or_else(|| (format!("local-{digest}"), family));
        database(path)?
            .execute(
                "INSERT OR REPLACE INTO desktop_fonts(id,title,digest,face) VALUES(?,?,?,?)",
                params![key, name, digest, bytes],
            )
            .map_err(|_| DB_ERROR)?;
        Ok(Self { key, name, bytes })
    }
}

struct Book {
    file: PathBuf,
    app: Weak<MainWindow>,
    login: Weak<LoginWindow>,
    overlay: Weak<VoiceWindow>,
    fonts: Vec<catalog::Entry>,
    installed: BTreeMap<String, String>,
    browsing: bool,
    // Slint uses a shared font collection. Remove our previous registration
    // on every change, even when the user tries many fonts in one session.
    registered: Vec<(fontique::FamilyId, Vec<fontique::FontInfo>)>,
}
thread_local! { static BOOK:RefCell<Option<Book>>=const{RefCell::new(None)}; }
fn with_book(f: impl FnOnce(&mut Book, &State)) {
    BOOK.with_borrow_mut(|state| {
        if let Some(book) = state
            && let Some(window) = book.app.upgrade()
        {
            f(book, &window.global::<State>());
        }
    });
}

impl Book {
    fn apply(&mut self, ui: &State, face: Face) -> Result<()> {
        let mut collection = shared_collection();
        let (name, registered) = if face.bytes.is_empty() {
            (
                if face.key == "server" {
                    ui.get_community_font()
                } else {
                    Default::default()
                },
                Vec::new(),
            )
        } else {
            // The alias does not modify the font. It keeps imported families
            // from replacing system faces of the same name in other windows.
            let alias = format!("Rble {}", face.key);
            let blob = fontique::Blob::new(Arc::new(face.bytes));
            let fonts = collection.register_fonts(
                blob,
                Some(fontique::FontInfoOverride {
                    family_name: Some(&alias),
                    ..Default::default()
                }),
            );
            if fonts.is_empty() {
                return Err(LOAD_ERROR);
            }
            (alias.into(), fonts)
        };
        ui.set_font_label(face.name.clone().into());
        ui.set_font_key(face.key.clone().into());
        ui.set_theme_font(name.clone());
        if let Some(window) = self.login.upgrade() {
            window.global::<State>().set_theme_font(name.clone());
        }
        if let Some(window) = self.overlay.upgrade() {
            window.global::<State>().set_theme_font(name);
        }
        if !matches!(face.key.as_str(), "nowar" | "system" | "server") {
            self.installed.insert(face.key, face.name);
        }
        for (id, fonts) in std::mem::replace(&mut self.registered, registered) {
            if self.registered.iter().any(|(new, _)| *new == id) {
                continue;
            }
            for font in fonts {
                collection.unregister_font(id, font.width(), font.style(), font.weight());
            }
        }
        Ok(())
    }

    fn display(&self, ui: &State) {
        let term = ui.get_font_query().trim().to_lowercase();
        let mut rows = Vec::new();
        let mut local = |key: &str, title: &str, source: &str| {
            if term.is_empty() || title.to_lowercase().contains(&term) || key.contains(&term) {
                rows.push(FontEntry {
                    key: key.into(),
                    title: title.into(),
                    source: source.into(),
                    direct: true,
                    saved: true,
                });
            }
        };
        if !self.browsing || !term.is_empty() {
            local(
                DEFAULT,
                "有爱圆体 · Nowar Rounded",
                "Rble 内置  ·  简体中文",
            );
            local("system", "系统默认", "使用系统字体");
            local("server", "跟随社区", "应用服务器指定的字体偏好");
            for (id, title) in &self.installed {
                local(id, title, "已存到本机");
            }
        }
        if self.browsing {
            for font in &self.fonts {
                if !font.matches(&term) {
                    continue;
                }
                let key = format!("zs-{}", font.id);
                let saved = self.installed.contains_key(&key);
                if saved && !term.is_empty() && rows.iter().any(|row| row.key == key) {
                    continue;
                }
                let source = if saved {
                    "已存到本机".to_owned()
                } else {
                    format!("ZSFT {}  ·  {}", font.id, font.p.join(" / "))
                };
                rows.push(FontEntry {
                    key: key.into(),
                    title: font.name.as_str().into(),
                    source: source.into(),
                    direct: font.direct(),
                    saved,
                });
            }
        }
        ui.set_font_note(
            if rows.is_empty() {
                "没有匹配的字体"
            } else if self.browsing {
                "部分字体仅提供网页分片，可从作者页面下载完整字体后导入。"
            } else {
                ""
            }
            .into(),
        );
        ui.set_fonts(ModelRc::new(VecModel::from(rows)));
    }
}

enum Loaded {
    Font(Face),
    Catalog(Vec<catalog::Entry>),
}
enum Load {
    List,
    Apply(String),
    Download(String, String),
    Import(PathBuf),
}
fn load(file: &Path, task: Load) -> Result<Loaded> {
    Ok(match task {
        Load::List => Loaded::Catalog(catalog::list()?),
        Load::Apply(id) => Loaded::Font(Face::from_disk(file, id)?),
        Load::Download(id, name) => Loaded::Font(Face::save(
            file,
            catalog::download(&id)?,
            Some((format!("zs-{id}"), name)),
        )?),
        Load::Import(path) => Loaded::Font(Face::save(file, catalog::imported(&path)?, None)?),
    })
}

fn action(kind: &str, value: &str) {
    #[cfg(any(windows, target_os = "macos"))]
    let picked = if kind == "import" {
        let Some(file) = rfd::FileDialog::new()
            .add_filter("字体", &["ttf", "otf", "woff2"])
            .pick_file()
        else {
            return;
        };
        Some(file)
    } else {
        None
    };
    #[cfg(not(any(windows, target_os = "macos")))]
    let picked: Option<PathBuf> = None;
    with_book(|book, ui| {
        if ui.get_font_busy() && kind != "filter" {
            return;
        }
        let task = match kind {
            "local" => {
                book.browsing = false;
                ui.set_font_query("".into());
                book.display(ui);
                return;
            }
            "filter" => {
                book.display(ui);
                return;
            }
            "browse" if !book.fonts.is_empty() => {
                book.browsing = true;
                book.display(ui);
                return;
            }
            "browse" => Load::List,
            "import" => {
                let Some(file) = picked else { return };
                Load::Import(file)
            }
            "source" | "download" => {
                let Some(id) = value.strip_prefix("zs-") else {
                    return;
                };
                let Some(entry) = book.fonts.iter().find(|e| e.id == id) else {
                    return;
                };
                if kind == "source" || !entry.direct() {
                    if !crate::platform::open_link(&format!(
                        "https://fonts.zeoseven.com/items/{id}/"
                    )) {
                        ui.set_font_note("未能打开字体来源。".into());
                    }
                    return;
                }
                Load::Download(id.to_owned(), entry.name.clone())
            }
            "apply" if value != ui.get_font_key().as_str() => Load::Apply(value.to_owned()),
            _ => return,
        };
        ui.set_font_busy(true);
        ui.set_font_note(
            match task {
                Load::List => "正在读取 ZeoSeven 字体目录…",
                Load::Download(..) => "正在下载并验证字体…",
                _ => "正在加载字体…",
            }
            .into(),
        );
        let path = book.file.clone();
        let started = std::thread::Builder::new()
            .name("rble-font".into())
            .spawn(move || {
                let result =
                    std::panic::catch_unwind(|| load(&path, task)).unwrap_or(Err(LOAD_ERROR));
                let _ = slint::invoke_from_event_loop(move || {
                    with_book(|book, ui| {
                        ui.set_font_busy(false);
                        let result = result.and_then(|item| {
                            match item {
                                Loaded::Catalog(entries) => {
                                    book.fonts = entries;
                                    book.browsing = true;
                                }
                                Loaded::Font(face) => {
                                    book.apply(ui, face)?;
                                    crate::controller::with_app(|controller| {
                                        controller.sync_admin_media()
                                    });
                                    Layout::save(ui, &book.file)?;
                                }
                            }
                            book.display(ui);
                            Ok(())
                        });
                        if let Err(reason) = result {
                            ui.set_font_note(reason.into());
                        }
                    })
                });
            });
        if started.is_err() {
            ui.set_font_busy(false);
            ui.set_font_note(LOAD_ERROR.into());
        }
    });
}

pub fn install(app: &MainWindow, login: &LoginWindow, overlay: &VoiceWindow, directory: &Path) {
    // Text, styled text and editable fields all shape against this collection.
    // Keep the platform emoji faces at the end for newer Unicode sequences.
    {
        let mut fonts = shared_collection();
        let source = fontique::Blob::new(Arc::new(rble_desktop::emoji::FONT));
        if let Some((id, _)) = fonts.register_fonts(source, None).first() {
            for family in [
                fontique::GenericFamily::Emoji,
                fontique::GenericFamily::SansSerif,
            ] {
                let existing: Vec<_> = fonts.generic_families(family).filter(|v| v != id).collect();
                let chain = if family == fontique::GenericFamily::Emoji {
                    std::iter::once(*id).chain(existing).collect::<Vec<_>>()
                } else {
                    existing.into_iter().chain(std::iter::once(*id)).collect()
                };
                fonts.set_generic_families(family, chain.into_iter());
            }
        }
    }
    let ui = app.global::<State>();
    let mut book = Book {
        app: app.as_weak(),
        login: login.as_weak(),
        overlay: overlay.as_weak(),
        file: directory.join("client.sqlite"),
        fonts: Vec::new(),
        browsing: false,
        installed: BTreeMap::new(),
        registered: Vec::new(),
    };
    if std::fs::create_dir_all(directory).is_ok()
        && let Ok(db) = database(&book.file)
    {
        if let Ok(json) = db.query_row("SELECT settings FROM desktop_layout WHERE id=1", [], |r| {
            r.get::<_, String>(0)
        }) && let Ok(layout) = serde_json::from_str::<Layout>(&json)
        {
            layout.apply(&ui);
        }
        if let Ok(mut query) = db.prepare("SELECT id,title FROM desktop_fonts")
            && let Ok(rows) =
                query.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        {
            book.installed.extend(rows.flatten());
        }
    }
    let chosen =
        Face::from_disk(&book.file, ui.get_font_key().to_string()).or_else(|_| Face::builtin());
    if chosen.and_then(|face| book.apply(&ui, face)).is_err() {
        ui.set_font_key("system".into());
        ui.set_font_label("系统默认".into());
    }
    book.display(&ui);
    BOOK.with_borrow_mut(|slot| *slot = Some(book));
    overlay.set_idle_opacity(100 - ui.get_overlay_transparency());
    ui.on_adjust_transparency(|v| {
        with_book(|book, ui| {
            let v = v.clamp(0, 85);
            ui.set_overlay_transparency(v);
            if let Some(panel) = book.overlay.upgrade() {
                panel.set_idle_opacity(100 - v);
                #[cfg(windows)]
                crate::presentation::apply_panel_alpha(&panel);
            }
        })
    });
    ui.on_save_layout(|| {
        with_book(|book, ui| {
            if let Err(e) = Layout::save(ui, &book.file) {
                ui.set_message(e.into());
                ui.set_error(true);
            }
        })
    });
    ui.on_font_action(|op, value| action(&op, &value));
}
