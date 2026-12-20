//! One in-memory search per open conversation. Only rendered content is
//! searchable. Never copy a private query into the HTTP client or an event.
use rble_core::chat::{Message, Snapshot};
use serde::Serialize;

#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
pub struct MessageMatch {
    pub request: u32,
    /// One-based, newest first. Zero means no current selection.
    pub index: usize,
    pub total: usize,
    pub selected: Option<i64>,
    /// Revisions update the counter without moving the reader.
    pub jump: bool,
}

#[derive(Default)]
pub(super) struct Finder {
    request: u32,
    query: String,
    hits: Vec<i64>,
    cursor: Option<usize>,
}

fn matches(row: &Message, needle: &str, buffer: &mut String) -> bool {
    let Some(content) = &row.content else {
        return false;
    };
    let contains = |text: &str| text.to_lowercase().contains(needle);
    if contains(&row.nickname) {
        return true;
    }
    // A visible word can straddle multiple bold, emoji, or link runs.
    // The raw Markdown can contain hidden URLs and internal mention IDs.
    buffer.clear();
    for run in &content.runs {
        buffer.push_str(&run.text);
    }
    contains(buffer)
        || content.card.as_ref().is_some_and(|card| {
            contains(&card.title)
                || card
                    .fields
                    .iter()
                    .any(|f| contains(&f.label) || contains(&f.value))
        })
}

impl Finder {
    fn result(&self, jump: bool) -> MessageMatch {
        let selected = self.cursor.map(|i| self.hits[i]);
        MessageMatch {
            request: self.request,
            total: self.hits.len(),
            index: self.cursor.map_or(0, |i| i + 1),
            selected,
            jump: jump && selected.is_some(),
        }
    }

    fn scan(&mut self, page: &Snapshot) {
        self.hits.clear();
        let mut buffer = String::new();
        self.hits.extend(
            page.messages
                .iter()
                .rev()
                .filter(|row| matches(row, &self.query, &mut buffer))
                .map(|row| row.id),
        );
    }

    pub fn start(&mut self, page: &Snapshot, request: u32, query: &str) -> MessageMatch {
        *self = Self {
            request,
            ..Default::default()
        };
        let term = query.trim();
        if !term.is_empty() && term.len() <= 4096 {
            self.query = term.to_lowercase();
            self.scan(page);
            self.cursor = (!self.hits.is_empty()).then_some(0);
        }
        self.result(true)
    }

    pub fn refresh(&mut self, page: &Snapshot) -> Option<MessageMatch> {
        if self.query.is_empty() {
            return None;
        }
        let old = self.result(false);
        self.scan(page);
        self.cursor = old
            .selected
            .and_then(|id| self.hits.iter().position(|&hit| hit == id));
        let new = self.result(false);
        (new != old).then_some(new)
    }

    pub fn step(&mut self, request: u32, older: bool) -> Option<MessageMatch> {
        let n = self.hits.len();
        if request != self.request || n == 0 {
            return None;
        }
        self.cursor = Some(match (self.cursor, older) {
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
            (None, true) => 0,
            (None, false) => n - 1,
        });
        Some(self.result(true))
    }
}
