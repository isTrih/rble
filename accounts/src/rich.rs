//! Parse only the subset supported by all clients. Never render user HTML.
use crate::{Error, Result, security::valid_text};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use rble_protocol::chat::{Attachment, Content, Draft, Run};
use unicode_segmentation::UnicodeSegmentation;

const INVALID: Error = Error::bad("invalid_message");
const COMPLEX: Error = Error::bad("message_too_complex");

pub fn emoji(s: &str) -> bool {
    s.is_empty() || (s.len() <= 64 && emojis::get(s).is_some())
}
pub fn multiline(s: &str, limit: usize) -> bool {
    s.chars().count() <= limit && s.split('\n').all(|line| valid_text(line, limit))
}

pub(crate) fn address(raw: &str) -> Result<String> {
    let url = url::Url::parse(raw).map_err(|_| Error::bad("invalid_link"))?;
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
    if runs.len() >= 192 {
        return Err(COMPLEX);
    }
    if !multiline(text, 4000) {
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
    let mut lists = Vec::new();
    let mut marker_end = None;
    let mut style = Run::default();
    for event in Parser::new_ext(source, Options::ENABLE_STRIKETHROUGH) {
        // Keep block boundaries in the existing run format. Loose lists have
        // an extra paragraph right after the marker, tight lists do not.
        if matches!(
            event,
            Event::Start(Tag::Paragraph | Tag::Heading { .. } | Tag::CodeBlock(_) | Tag::Item)
                | Event::Rule
        ) && marker_end != Some(runs.len())
            && runs.last().is_some_and(|r: &Run| !r.text.ends_with('\n'))
        {
            push(&mut runs, &Run::default(), "\n")?;
        }
        match event {
            Event::Start(tag) => {
                if parents.len() >= 12 {
                    return Err(COMPLEX);
                }
                parents.push(style.clone());
                match tag {
                    Tag::Paragraph => (),
                    Tag::Heading { .. } => style.bold = true,
                    Tag::CodeBlock(_) => style.code = true,
                    Tag::List(first) => lists.push(first),
                    Tag::Item => {
                        let marker = match lists.last_mut().ok_or(INVALID)? {
                            Some(number) => {
                                let marker = format!("{number}. ");
                                *number = number.saturating_add(1);
                                marker
                            }
                            None => "• ".into(),
                        };
                        let indent = "  ".repeat(lists.len() - 1);
                        push(&mut runs, &style, &format!("{indent}{marker}"))?;
                        marker_end = Some(runs.len());
                    }
                    Tag::BlockQuote(_) => style.quote = true,
                    Tag::Strong => style.bold = true,
                    Tag::Emphasis => style.italic = true,
                    Tag::Strikethrough => style.strike = true,
                    Tag::Link { dest_url, .. } => style.url = Some(address(&dest_url)?),
                    _ => return Err(Error::bad("unsupported_format")),
                }
            }
            Event::End(tag) => {
                if matches!(tag, TagEnd::List(_)) {
                    lists.pop().ok_or(INVALID)?;
                }
                if tag == TagEnd::Item {
                    marker_end = None;
                }
                style = parents.pop().ok_or(INVALID)?;
            }
            Event::Rule => push(&mut runs, &style, "───")?,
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

pub fn normalize_with(
    input: Draft,
    card: Option<rble_protocol::chat::Card>,
    transform: impl FnOnce(&mut Vec<Run>) -> Result<()>,
) -> Result<(String, String)> {
    let text = input
        .text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', "    ");
    if text.len() > 8192 || text.chars().count() > 4000 || text.lines().count() > 100 {
        return Err(Error::bad("message_too_long"));
    }
    if !multiline(&text, 4000) {
        return Err(INVALID);
    }
    let mut runs = parse(&text)?;
    transform(&mut runs)?;
    if runs.len() > 192 {
        return Err(COMPLEX);
    }
    if input.card.is_some() {
        return Err(Error::FORBIDDEN);
    }
    let preview = runs.iter().map(|r| r.text.as_str()).collect::<String>();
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
    let mut summary = card
        .as_ref()
        .map(|v| v.title.as_str())
        .unwrap_or(&preview)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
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
        image_sizes: Vec::new(),
    })?;
    if content.len() > 24 * 1024 {
        return Err(COMPLEX);
    }
    Ok((content, summary))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn message(text: &str) -> Result<(String, String)> {
        normalize_with(
            Draft {
                text: text.into(),
                card: None,
                attachments: None,
            },
            None,
            |_| Ok(()),
        )
    }
    #[test]
    fn pasted_markdown_preserves_edit_source_and_renders_on_existing_clients() {
        for text in ["**xxx**", "# xxx", "# **xxx**", "###### xxx"] {
            let (raw, summary) = message(text).unwrap();
            let body: Content = serde_json::from_str(&raw).unwrap();
            assert_eq!(summary, "xxx");
            assert_eq!(body.text, text);
            assert_eq!(body.runs.len(), 1);
            assert!(body.runs[0].bold);
        }
        let (raw, _) = message("# 标题\r\n**加粗**\r正文\n## 第二节\n- **项目**\n- 结束").unwrap();
        let body: Content = serde_json::from_str(&raw).unwrap();
        assert_eq!(
            body.runs
                .iter()
                .map(|r| r.text.as_str())
                .collect::<String>(),
            "标题\n加粗\n正文\n第二节\n• 项目\n• 结束"
        );
        assert!(body.runs.iter().any(|r| r.text == "正文" && !r.bold));
        assert!(body.runs.iter().any(|r| r.text == "项目" && r.bold));
        assert_eq!(
            message("1. 第一项\n2. 第二项").unwrap().1,
            "1. 第一项 2. 第二项"
        );
        assert_eq!(
            message("**第一行**\n\n---\n\n**第二行**").unwrap().1,
            "第一行 ─── 第二行"
        );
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
