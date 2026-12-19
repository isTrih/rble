//! Parse only the subset supported by all clients. Never render user HTML.
use crate::{Error, Result, security::valid_text};
use pulldown_cmark::{Event, Options, Parser, Tag};
use rble_protocol::chat::{Attachment, Content, Draft, Run};
use unicode_segmentation::UnicodeSegmentation;

const INVALID: Error = Error::bad("invalid_message");

pub fn emoji(s: &str) -> bool {
    s.is_empty() || (s.len() <= 64 && emojis::get(s).is_some())
}
pub fn multiline(s: &str, limit: usize) -> bool {
    s.chars().count() <= limit && s.split('\n').all(|line| valid_text(line, limit))
}

fn address(raw: &str) -> Result<String> {
    let url = url::Url::parse(raw).map_err(|_| INVALID)?;
    if !valid_text(raw, 1024)
        || raw.contains('\\')
        || !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.as_str().len() > 1024
    {
        return Err(Error::bad("invalid_link"));
    }
    Ok(url.into())
}

fn push(runs: &mut Vec<Run>, style: &Run, text: &str) -> Result<()> {
    if text.is_empty() {
        return Ok(());
    }
    if !multiline(text, 4000) || runs.len() >= 192 {
        return Err(INVALID);
    }
    runs.push(Run {
        text: text.to_owned(),
        ..style.clone()
    });
    Ok(())
}

fn parse(source: &str) -> Result<Vec<Run>> {
    let mut runs = Vec::new();
    let mut parents = Vec::new();
    let mut style = Run::default();
    for event in Parser::new_ext(source, Options::ENABLE_STRIKETHROUGH) {
        match event {
            Event::Start(tag) => {
                if parents.len() >= 12 {
                    return Err(INVALID);
                }
                parents.push(style.clone());
                match tag {
                    Tag::Paragraph | Tag::CodeBlock(_) => {
                        if runs.last().is_some_and(|r: &Run| !r.text.ends_with('\n')) {
                            push(&mut runs, &Run::default(), "\n")?;
                        }
                        style.code = matches!(tag, Tag::CodeBlock(_));
                    }
                    Tag::BlockQuote(_) => style.quote = true,
                    Tag::Strong => style.bold = true,
                    Tag::Emphasis => style.italic = true,
                    Tag::Strikethrough => style.strike = true,
                    Tag::Link { dest_url, .. } => style.url = Some(address(&dest_url)?),
                    _ => return Err(Error::bad("unsupported_format")),
                }
            }
            Event::End(_) => style = parents.pop().ok_or(INVALID)?,
            Event::Text(text) => push(&mut runs, &style, &text)?,
            Event::Code(code) => push(
                &mut runs,
                &Run {
                    code: true,
                    ..style.clone()
                },
                &code,
            )?,
            Event::SoftBreak | Event::HardBreak => push(&mut runs, &style, "\n")?,
            _ => return Err(Error::bad("unsupported_format")),
        }
    }
    Ok(runs)
}

pub fn normalize(input: Draft) -> Result<(String, String)> {
    let text = input.text.replace("\r\n", "\n").replace('\t', "    ");
    if text.len() > 8192 || !multiline(&text, 4000) || text.lines().count() > 100 {
        return Err(INVALID);
    }
    let runs = parse(&text)?;
    let mut card = input.card;
    let preview = if let Some(c) = &mut card {
        c.title = c.title.trim().to_owned();
        if c.title.is_empty()
            || !valid_text(&c.title, 96)
            || !emoji(&c.icon)
            || c.fields.len() > 8
            || c.fields.iter().any(|f| {
                f.label.trim().is_empty() || !valid_text(&f.label, 32) || !valid_text(&f.value, 256)
            })
        {
            return Err(Error::bad("invalid_card"));
        }
        c.url = c.url.as_deref().map(address).transpose()?;
        c.title.clone()
    } else {
        runs.iter().map(|r| r.text.as_str()).collect::<String>()
    };
    let mut attachments = input.attachments.unwrap_or_default();
    if attachments.len() > 4 {
        return Err(Error::bad("attachment_limit"));
    }
    for part in &mut attachments {
        match part {
            Attachment::ExternalImage { url } | Attachment::ExternalVideo { url } => {
                *url = address(url)?;
            }
            _ if part.upload_id().is_none_or(|id| id <= 0) => return Err(INVALID),
            _ => (),
        }
    }
    if attachments
        .iter()
        .enumerate()
        .any(|(i, part)| attachments[..i].contains(part))
    {
        return Err(Error::bad("duplicate_attachment"));
    }
    let mut summary = preview.split_whitespace().collect::<Vec<_>>().join(" ");
    if summary.is_empty()
        && let Some(first) = attachments.first()
    {
        summary = if first.is_video() {
            "[视频]"
        } else {
            "[图片]"
        }
        .into();
    }
    if summary.is_empty() {
        return Err(INVALID);
    }
    let summary: String = summary
        .graphemes(true)
        .take(96)
        .take_while(|g| g.len() <= 64)
        .collect();
    let content = serde_json::to_string(&Content {
        text,
        runs,
        card,
        attachments,
    })?;
    if content.len() > 24 * 1024 {
        return Err(INVALID);
    }
    Ok((content, summary))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn message(text: &str) -> Result<(String, String)> {
        normalize(Draft {
            text: text.into(),
            card: None,
            attachments: None,
        })
    }
    #[test]
    fn subset_keeps_combined_styles_and_emoji() {
        let (raw, summary) = message(
            "> **你好 *👩🏽‍🚀*** ~~OK~~ [站点](https://example.org)\n\n```rust\nlet x = 1;\n```",
        )
        .unwrap();
        let body: Content = serde_json::from_str(&raw).unwrap();
        assert!(
            body.runs
                .iter()
                .any(|r| r.quote && r.bold && r.italic && r.text == "👩🏽‍🚀")
        );
        assert!(body.runs.iter().any(|r| r.strike && r.text == "OK"));
        assert!(
            body.runs
                .iter()
                .any(|r| r.url.as_deref() == Some("https://example.org/"))
        );
        assert!(body.runs.iter().any(|r| r.code && r.text.contains("let x")));
        assert_eq!(summary, "你好 👩🏽‍🚀 OK 站点 let x = 1;");
    }
    #[test]
    fn rejects_executable_content_and_resource_abuse() {
        for raw in [
            "<script>alert(1)</script>",
            "![pic](https://example.org/p)",
            "[x](javascript:alert(1))",
            "[x](file:///etc)",
            "[x](data:image/svg+xml,foo)",
            "[x](https://ex@example.org)",
            "[x](javascript&#58;evil)",
            "a\u{202e}b",
            "   ",
            "&#x202e;",
        ] {
            assert!(message(raw).is_err())
        }
        assert!(message(&"*x* ".repeat(200)).is_err());
        assert!(message(&"x".repeat(4001)).is_err());
    }
}
