//! Selection offsets supplied by Slint are UTF-8 bytes. Never index across an
//! IME/composition boundary and never infer an account ID from a display name.
use super::{Command, Controller, State, chat};
use crate::{EditRange, ListRow};
use rble_desktop::Choice;
use slint::{ComponentHandle, ModelRc, VecModel};
use std::{collections::BTreeMap, ops::Range};

const END: char = '\u{2063}';

#[derive(Default)]
pub(super) struct Aliases(BTreeMap<String, String>);

impl Aliases {
    fn bind(&mut self, name: &str, token: &str) -> String {
        if let Some((label, _)) = self.0.iter().find(|(_, t)| *t == token) {
            return label.clone();
        }
        let prefix = format!("@{}", name.replace(END, ""));
        let mut alias = format!("{prefix}{END}");
        let mut n = 2;
        while self.0.contains_key(&alias) {
            alias = format!("{prefix}·{n}{END}");
            n += 1;
        }
        self.0.insert(alias.clone(), token.to_owned());
        alias
    }

    pub(super) fn wire(&self, mut text: String) -> String {
        let mut entries = self.0.iter().collect::<Vec<_>>();
        entries.sort_by_key(|(label, _)| std::cmp::Reverse(label.len()));
        for (label, token) in entries {
            text = text.replace(label, token);
        }
        text.replace(END, "")
    }
}

fn span(text: &str, anchor: i32, cursor: i32) -> Range<usize> {
    let range = anchor.min(cursor) as usize..anchor.max(cursor) as usize;
    if text.get(range.clone()).is_some() {
        range
    } else {
        text.len()..text.len()
    }
}
fn tag<'a>(text: &'a str, range: &Range<usize>) -> Option<&'a str> {
    if !range.is_empty() {
        return None;
    }
    let (before, query) = text.get(..range.start)?.rsplit_once('@')?;
    if before.ends_with(|c: char| c.is_ascii_alphanumeric())
        || query.chars().count() > 64
        || query.contains(|c: char| c.is_whitespace() || "{},，。、\u{2063}".contains(c))
    {
        return None;
    }
    Some(query)
}

fn replace(text: &mut String, span: Range<usize>, value: &str) -> EditRange {
    let cursor = (span.start + value.len()) as i32;
    text.replace_range(span, value);
    EditRange {
        anchor: cursor,
        cursor,
    }
}
fn format(text: &mut String, mut range: Range<usize>, op: &str) -> Option<EditRange> {
    let mark = match op {
        "bold" => "**",
        "italic" => "*",
        "strike" => "~~",
        "code" => "`",
        "block" => "\n```\n",
        "quote" => {
            range.start = text[..range.start].rfind('\n').map_or(0, |pos| pos + 1);
            let quoted = format!("> {}", text[range.clone()].replace('\n', "\n> "));
            return Some(replace(text, range, &quoted));
        }
        "at" => {
            let prefix = if text[..range.start].ends_with(|c: char| c.is_ascii_alphanumeric()) {
                " @"
            } else {
                "@"
            };
            return Some(replace(text, range, prefix));
        }
        _ => return None,
    };
    text.insert_str(range.end, mark);
    text.insert_str(range.start, mark);
    Some(EditRange {
        anchor: (range.start + mark.len()) as i32,
        cursor: (range.end + mark.len()) as i32,
    })
}

#[derive(Default)]
pub(super) struct Editor {
    pub(super) aliases: Aliases,
    pub(super) reply_prefix: Option<String>,
    sequence: u32,
    query: Option<String>,
    people: Vec<Choice>,
}

impl Editor {
    fn next(&mut self) -> u32 {
        self.sequence = self.sequence.wrapping_add(1);
        self.sequence
    }

    pub(super) fn dismiss(&mut self, ui: &State) {
        self.next();
        self.query = None;
        self.people.clear();
        ui.set_recipients(ModelRc::default());
        ui.set_querying(false);
        ui.set_contacting(false);
        ui.set_suggesting(false);
        ui.set_new_chat(false);
        ui.set_recipient_query("".into());
    }
    pub(super) fn reset(&mut self, ui: &State) {
        self.reply_prefix = None;
        self.aliases = Aliases::default();
        self.dismiss(ui);
    }
    pub(super) fn reply_to(&mut self, ui: &State, target: Option<(i64, &str)>) {
        let mut draft = ui.get_draft().to_string();
        if let Some(prefix) = self.reply_prefix.take()
            && draft.starts_with(&prefix)
        {
            draft.drain(..prefix.len());
        }
        if let Some((id, name)) = target
            && id > 0
            && !name.is_empty()
            && !ui.get_direct()
        {
            let token = chat::Mention::Member(id).token();
            if !self.aliases.wire(draft.clone()).contains(&token) {
                let alias = self.aliases.bind(name, &token);
                let prefix = format!("{alias} ");
                if prefix.chars().count() + draft.chars().count() <= 4000 {
                    draft.insert_str(0, &prefix);
                    self.reply_prefix = Some(prefix);
                }
            }
        }
        if let Ok(end) = i32::try_from(draft.len()) {
            ui.set_draft(draft.into());
            ui.set_reply_cursor(end);
            ui.set_reply_focus(ui.get_reply_focus().wrapping_add(1));
        }
    }
    pub(super) fn restore(&mut self, ui: &State, content: &chat::Content) {
        self.reset(ui);
        let mut text = content.text.clone();
        for run in &content.runs {
            if let Some(mention) = run.mention {
                let token = mention.token();
                let label = self
                    .aliases
                    .bind(run.text.strip_prefix('@').unwrap_or(&run.text), &token);
                text = text.replace(&token, &label);
            }
        }
        ui.set_draft(text.into());
    }
    pub(super) fn choices(&mut self, ui: &State, request: u32, items: Vec<Choice>) {
        if request != self.sequence || !ui.get_querying() {
            return;
        }
        ui.set_querying(false);
        let rows = items
            .iter()
            .filter(|c| !ui.get_new_chat() || c.member.is_some())
            .map(|c| ListRow {
                key: c.token.as_str().into(),
                initial: c
                    .member
                    .map(|_| rble_desktop::emoji::initial(&c.name).into())
                    .unwrap_or_default(),
                portrait: crate::view::portrait(c.portrait.as_ref()),
                title: c.name.as_str().into(),
                subtitle: match c.member {
                    Some(id) => format!("#{id}").into(),
                    None if c.kind == "role" => "角色".into(),
                    _ => "全员".into(),
                },
                ..Default::default()
            })
            .collect::<Vec<_>>();
        ui.set_recipients(ModelRc::new(VecModel::from(rows)));
        self.people = items;
    }
}

impl Controller {
    pub fn search(&mut self, term: &str) {
        let ui = self.window.global::<State>();
        if !self.visible || ui.get_contacting() || !(ui.get_new_chat() || ui.get_suggesting()) {
            return;
        }
        let instance = if ui.get_new_chat() {
            None
        } else {
            let Some(p) = self
                .selected_place()
                .filter(|p| p.mode != chat::Mode::Direct)
            else {
                return;
            };
            Some(p.instance.clone())
        };
        self.editor.people.clear();
        ui.set_recipients(ModelRc::default());
        ui.set_querying(self.desktop.dispatch(Command::Targets {
            request: self.editor.next(),
            instance,
            query: term.chars().take(64).collect(),
        }));
    }

    pub fn typing(&mut self, anchor: i32, cursor: i32) {
        let ui = self.window.global::<State>();
        if !self.visible || ui.get_new_chat() || ui.get_direct() || ui.get_panel() != 0 {
            return;
        }
        let text = ui.get_draft();
        let query = tag(&text, &span(&text, anchor, cursor));
        if self.editor.query.as_deref() == query {
            return;
        }
        self.editor.dismiss(&ui);
        if let Some(term) = query {
            self.editor.query = Some(term.to_owned());
            ui.set_suggesting(true);
            self.search(term);
        }
    }

    fn show_card(&mut self, member: i64) {
        if self.account_id <= 0 || member <= 0 {
            return;
        }
        self.show();
        let ui = self.window.global::<State>();
        if ui.get_applying() || ui.get_contacting() || ui.get_viewer() {
            return;
        }
        self.editor.dismiss(&ui);
        self.card_request = self.card_request.wrapping_add(1);
        ui.set_card_badges(false);
        ui.set_card_id(member.to_string().into());
        ui.set_card_version("".into());
        ui.set_card_cover("".into());
        ui.set_card(Default::default());
        ui.set_card_open(true);
        ui.set_card_loading(self.desktop.dispatch(Command::MemberCard {
            request: self.card_request,
            member,
        }));
    }

    pub fn contact(&mut self, key: &str) {
        if key == "card/self" {
            self.show_card(self.account_id);
            return;
        }
        if let Some(member) = key
            .strip_prefix("card/")
            .and_then(|s| s.parse::<i64>().ok())
        {
            self.show_card(member);
            return;
        }
        if let Some(member) = key
            .strip_prefix("member/")
            .and_then(|s| s.parse::<i64>().ok())
        {
            if member <= 0 || member == self.account_id || self.account_id <= 0 {
                return;
            }
            if !self.visible {
                self.show();
            }
            let ui = self.window.global::<State>();
            if ui.get_contacting() || ui.get_applying() || ui.get_viewer() {
                return;
            }
            self.editor.dismiss(&ui);
            ui.set_card_open(false);
            ui.set_pins_visible(false);
            ui.set_inbox_filter(0);
            ui.set_inbox_query("".into());
            self.render_lanes();
            if let Some(id) = self
                .inbox
                .places
                .iter()
                .find(|p| {
                    p.mode == chat::Mode::Direct
                        && p.preview.peer_id == Some(member)
                        && p.preview.can_browse
                })
                .and_then(|p| p.id)
            {
                self.browse(id as i32, None);
                return;
            }
            ui.set_contacting(self.desktop.dispatch(Command::Direct {
                request: self.editor.next(),
                member,
            }));
            if !ui.get_contacting() {
                self.update_error("暂时无法打开私聊，请重试。");
            }
            return;
        }
        let ui = self.window.global::<State>();
        match key {
            "new" => {
                self.editor.dismiss(&ui);
                ui.set_new_chat(true);
                let query = ui.get_inbox_query();
                ui.set_recipient_query(query.clone());
                self.search(&query);
            }
            "close" => self.editor.dismiss(&ui),
            token if ui.get_new_chat() && !ui.get_contacting() => {
                if let Some(member) = self
                    .editor
                    .people
                    .iter()
                    .find(|c| c.token == token)
                    .and_then(|c| c.member)
                {
                    self.show_card(member);
                }
            }
            _ => (),
        }
    }

    pub(super) fn direct(&mut self, request: u32, destination: Option<chat::Destination>) {
        let ui = self.window.global::<State>();
        if request != self.editor.sequence || !ui.get_contacting() {
            return;
        }
        ui.set_contacting(false);
        if let Some(d) = destination
            && self.inbox.places.iter().any(|p| {
                p.mode == chat::Mode::Direct
                    && p.id == Some(d.channel)
                    && p.instance == d.instance
                    && p.preview.can_browse
            })
        {
            self.editor.dismiss(&ui);
            self.browse(d.channel as i32, None);
        }
    }

    pub fn mark(&mut self, op: &str, value: &str, selection: &mut EditRange) {
        let ui = self.window.global::<State>();
        if !self.visible || self.pending.is_some() || ui.get_panel() != 0 {
            return;
        }
        let mut text = ui.get_draft().to_string();
        let mut range = span(&text, selection.anchor, selection.cursor);
        let changed = match op {
            "member" if ui.get_can_mention() => {
                let Some(id) = value
                    .parse::<i64>()
                    .ok()
                    .filter(|&n| n > 0 && n != self.account_id)
                else {
                    return;
                };
                let name = ui.get_mention_name();
                if name.is_empty() {
                    return;
                }
                // Reuse the exact same aliases and server-side ACLs as the @ picker.
                // A slash, emoji or a second user with the same name cannot change the ID.
                let token = chat::Mention::Member(id).token();
                let alias = self.editor.aliases.bind(&name, &token);
                if let Some(term) = tag(&text, &range) {
                    range.start -= term.len() + 1;
                }
                let space = if text[..range.start].ends_with(|c: char| c.is_ascii_alphanumeric()) {
                    " "
                } else {
                    ""
                };
                self.editor.dismiss(&ui);
                replace(&mut text, range, &format!("{space}{alias} "))
            }
            "choose" => {
                let Some(term) = tag(&text, &range) else {
                    return;
                };
                if Some(term) != self.editor.query.as_deref() || ui.get_direct() {
                    return;
                }
                let Some(item) = self.editor.people.iter().find(|c| c.token == value) else {
                    return;
                };
                range.start -= term.len() + 1;
                let alias = self.editor.aliases.bind(&item.name, &item.token);
                self.editor.dismiss(&ui);
                replace(&mut text, range, &format!("{alias} "))
            }
            _ => {
                let Some(next) = format(&mut text, range, op) else {
                    return;
                };
                next
            }
        };
        if text.chars().count() <= 4000 {
            ui.set_draft(text.into());
            *selection = changed;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn utf8_formatting_and_invalid_cursor_safety() {
        let mut text = "🎮集合".to_string();
        let region = span(&text, 10, 4);
        let r = format(&mut text, region, "bold").unwrap();
        assert_eq!(text, "🎮**集合**");
        assert_eq!(&text[span(&text, r.anchor, r.cursor)], "集合");
        assert_eq!(span(&text, -1, 3), text.len()..text.len());
        let mut text = "甲\n乙\n丙".to_string();
        let r = span(&text, 7, 11);
        format(&mut text, r, "quote");
        assert_eq!(text, "甲\n> 乙\n> 丙");
    }
    #[test]
    fn aliases_disambiguate_without_changing_typed_names() {
        let mut bindings = Aliases::default();
        let one = bindings.bind("同名", "@{member:1}");
        let two = bindings.bind("同名", "@{member:2}");
        assert_eq!(
            bindings.wire(format!("{two} @同名 {one}")),
            "@{member:2} @同名 @{member:1}"
        );
        for text in ["me@test", "@test ", "@{role:2}", &one] {
            assert!(tag(text, &(text.len()..text.len())).is_none());
        }
        assert_eq!(tag("你好@阿", &(10..10)), Some("阿"));
    }
}
