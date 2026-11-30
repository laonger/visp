//! 子 agent 结果的 XML 结构化信封。
//!
//! 子 agent（如 painter）会把图片以 `<image: | {url}>`（远程）或
//! `<image: {path}>`（本地）临时标记混在最终 assistant 文本中回传。系统侧
//! （orchestrator）在回传前把结果组装成 XML 信封，父 agent 通过 [`parse`]
//! 解析信封并发出 ImageBlock 事件；旧的 `<image: ...>` 字符串扫描逻辑仍作为
//! fallback 保留。
//!
//! 信封由系统生成，格式可控，因此这里手写轻量解析，不引入外部 XML 依赖。

/// 信封中的单张图片。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentImage {
    /// 本地路径或远程 URL。
    pub src: String,
    /// 来源：`"local"` 或 `"remote"`。
    pub origin: String,
}

/// 子 agent 结果信封。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentResult {
    /// 子 agent 名称。
    pub agent: String,
    /// 状态（当前系统侧恒为 `"ok"`）。
    pub status: String,
    /// 结果中包含的图片。
    pub images: Vec<SubagentImage>,
    /// 去掉图片标记后的文字说明。
    pub summary: String,
}

const MARKER_PREFIX: &str = "<image: ";

/// 把子 agent 的原始输出组装成 XML 信封。
///
/// 从 `content` 中提取所有 `<image: ...>` 标记转换为 `<image src origin>`
/// 行；去掉标记后的剩余文本（trim）作为 `<summary>`。即使没有任何图片标记，
/// 也会照样包装信封。
pub fn assemble(agent: &str, content: &str) -> String {
    let (images, summary) = extract_images_and_summary(content);
    let mut out = String::new();
    out.push_str(&format!(
        "<subagent-result agent=\"{agent}\" status=\"ok\">\n"
    ));
    for img in &images {
        out.push_str(&format!(
            "<image src=\"{}\" origin=\"{}\"/>\n",
            img.src, img.origin
        ));
    }
    out.push_str(&format!("<summary>{summary}</summary>\n"));
    out.push_str("</subagent-result>");
    out
}

/// 从原始文本中提取图片标记与去掉标记后的 summary。
fn extract_images_and_summary(content: &str) -> (Vec<SubagentImage>, String) {
    let mut images = Vec::new();
    let mut summary = String::new();
    let mut cursor = 0usize;

    while let Some(rel_start) = content[cursor..].find(MARKER_PREFIX) {
        let marker_start = cursor + rel_start;
        let value_start = marker_start + MARKER_PREFIX.len();
        let Some(rel_end) = content[value_start..].find('>') else {
            break;
        };
        let marker_end = value_start + rel_end;
        let raw = content[value_start..marker_end].trim();

        // 标记之前的文本保留到 summary。
        summary.push_str(&content[cursor..marker_start]);

        // `<image: | url>` 中 `|` 前缀表示远程 URL；否则为本地路径。
        if let Some(rest) = raw.strip_prefix('|') {
            let src = rest.trim();
            if !src.is_empty() {
                images.push(SubagentImage {
                    src: src.to_string(),
                    origin: "remote".to_string(),
                });
            }
        } else if !raw.is_empty() {
            images.push(SubagentImage {
                src: raw.to_string(),
                origin: "local".to_string(),
            });
        }

        cursor = marker_end + 1;
    }
    summary.push_str(&content[cursor..]);

    (images, summary.trim().to_string())
}

/// 解析 XML 信封。
///
/// 找不到 `<subagent-result` 起始标签时返回 `None`。属性按简单的
/// `name="value"` 形式解析（信封由系统生成，值均为双引号包裹）。
pub fn parse(content: &str) -> Option<SubagentResult> {
    let start = content.find("<subagent-result")?;
    let after_name = start + "<subagent-result".len();
    let tag_end_rel = content[after_name..].find('>')?;
    let tag_end = after_name + tag_end_rel;
    let attrs = &content[after_name..tag_end];

    let agent = attr_value(attrs, "agent").unwrap_or_default();
    let status = attr_value(attrs, "status").unwrap_or_default();

    let body = &content[tag_end + 1..];

    let mut images = Vec::new();
    let mut cursor = 0usize;
    while let Some(rel) = body[cursor..].find("<image ") {
        let img_start = cursor + rel;
        let after = img_start + "<image ".len();
        let Some(rel_end) = body[after..].find('>') else {
            break;
        };
        let img_end = after + rel_end;
        let img_attrs = &body[after..img_end];
        let src = attr_value(img_attrs, "src").unwrap_or_default();
        let origin = attr_value(img_attrs, "origin").unwrap_or_default();
        if !src.is_empty() {
            images.push(SubagentImage { src, origin });
        }
        cursor = img_end + 1;
    }

    let summary = match body.find("<summary>") {
        Some(s) => {
            let s_start = s + "<summary>".len();
            match body[s_start..].find("</summary>") {
                Some(rel_end) => body[s_start..s_start + rel_end].to_string(),
                None => body[s_start..].to_string(),
            }
        }
        None => String::new(),
    };

    Some(SubagentResult {
        agent,
        status,
        images,
        summary,
    })
}

/// 解析 `name="value"` 形式的属性值。
fn attr_value(attrs: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=\"");
    let start = attrs.find(&needle)? + needle.len();
    let end = attrs[start..].find('"')? + start;
    Some(attrs[start..end].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_assemble_remote_and_local_images() {
        let content = "painted a cat\n<image: | https://example.com/a.png>\n<image: /tmp/b.png>\n";
        let envelope = assemble("painter", content);
        assert!(envelope.contains("<subagent-result agent=\"painter\" status=\"ok\">"));
        assert!(envelope.contains("<image src=\"https://example.com/a.png\" origin=\"remote\"/>"));
        assert!(envelope.contains("<image src=\"/tmp/b.png\" origin=\"local\"/>"));
        assert!(envelope.contains("<summary>painted a cat</summary>"));
        assert!(envelope.ends_with("</subagent-result>"));
    }

    #[test]
    fn test_assemble_no_images_wraps_original_text() {
        let content = "no images here";
        let envelope = assemble("painter", content);
        assert!(envelope.contains("<summary>no images here</summary>"));
        assert!(!envelope.contains("<image "));
    }

    #[test]
    fn test_assemble_multiple_images() {
        let content = "<image: /a.png><image: | https://e/b.png><image: /c.png>";
        let envelope = assemble("painter", content);
        let parsed = parse(&envelope).expect("envelope should parse");
        assert_eq!(parsed.images.len(), 3);
        assert_eq!(parsed.images[0].src, "/a.png");
        assert_eq!(parsed.images[0].origin, "local");
        assert_eq!(parsed.images[1].src, "https://e/b.png");
        assert_eq!(parsed.images[1].origin, "remote");
        assert_eq!(parsed.images[2].src, "/c.png");
        assert_eq!(parsed.images[2].origin, "local");
        assert_eq!(parsed.summary, "");
    }

    #[test]
    fn test_roundtrip_summary_with_newlines_and_chinese() {
        let content = "第一行说明\n第二行：生成了图片\n<image: | https://example.com/图.png>\n结尾";
        let envelope = assemble("painter", content);
        let parsed = parse(&envelope).expect("envelope should parse");
        assert_eq!(parsed.agent, "painter");
        assert_eq!(parsed.status, "ok");
        assert_eq!(parsed.images.len(), 1);
        assert_eq!(parsed.images[0].src, "https://example.com/图.png");
        assert_eq!(parsed.images[0].origin, "remote");
        assert_eq!(parsed.summary, "第一行说明\n第二行：生成了图片\n\n结尾");
    }

    #[test]
    fn test_parse_returns_none_without_envelope() {
        assert!(parse("just a normal tool result").is_none());
        assert!(parse("<image: | https://example.com/a.png>").is_none());
    }

    #[test]
    fn test_parse_empty_envelope_summary() {
        let envelope = assemble("painter", "");
        let parsed = parse(&envelope).expect("envelope should parse");
        assert_eq!(parsed.agent, "painter");
        assert!(parsed.images.is_empty());
        assert_eq!(parsed.summary, "");
    }

    #[test]
    fn test_parse_handles_attributes_with_quotes() {
        let envelope = r#"<subagent-result agent="painter" status="ok">
<image src="https://example.com/a.png" origin="remote"/>
<summary>done</summary>
</subagent-result>"#;
        let parsed = parse(envelope).expect("envelope should parse");
        assert_eq!(parsed.agent, "painter");
        assert_eq!(parsed.status, "ok");
        assert_eq!(parsed.summary, "done");
        assert_eq!(parsed.images.len(), 1);
    }
}
