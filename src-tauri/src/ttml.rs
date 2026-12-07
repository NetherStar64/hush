//! Parser for Apple Music / TTML timed lyrics (`.ttml` / `.xml`).
//!
//! Supports word- and syllable-synced `<span begin="..." end="...">` elements
//! (preserving inter-span whitespace for word boundaries), nested
//! `ttm:role="x-bg"` background vocals, `ttm:agent` duet alignment (`v2`,
//! `v2000`, etc.), line-synced `<p>`, static `<p>`, and `<songwriter>` metadata.

use crate::server::types::{LyricLine, LyricSyllable, Lyrics, LyricsSource};

#[derive(Debug)]
enum Token<'a> {
    Open {
        name: &'a str,
        attrs: &'a str,
        self_closing: bool,
    },
    Close {
        name: &'a str,
    },
    Text(&'a str),
}

fn tokenize(xml: &str) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let bytes = xml.as_bytes();
    let mut i = 0;
    let len = bytes.len();

    while i < len {
        if bytes[i] == b'<' {
            // Skip XML comments <!-- ... -->
            if xml[i..].starts_with("<!--") {
                if let Some(end) = xml[i + 4..].find("-->") {
                    i += 4 + end + 3;
                    continue;
                }
                break;
            }
            // Skip CDATA <![CDATA[ ... ]]>
            if xml[i..].starts_with("<![CDATA[") {
                if let Some(end) = xml[i + 9..].find("]]>") {
                    tokens.push(Token::Text(&xml[i + 9..i + 9 + end]));
                    i += 9 + end + 3;
                    continue;
                }
                break;
            }
            // Skip processing instructions <? ... ?> and <!DOCTYPE ...>
            if xml[i..].starts_with("<?") || xml[i..].starts_with("<!") {
                if let Some(end) = xml[i..].find('>') {
                    i += end + 1;
                    continue;
                }
                break;
            }

            // Find closing '>' outside quotes
            let mut j = i + 1;
            let mut quote: Option<u8> = None;
            while j < len {
                let b = bytes[j];
                if let Some(q) = quote {
                    if b == q {
                        quote = None;
                    }
                } else if b == b'"' || b == b'\'' {
                    quote = Some(b);
                } else if b == b'>' {
                    break;
                }
                j += 1;
            }
            if j >= len {
                break;
            }

            let inner = xml[i + 1..j].trim();
            i = j + 1;

            if let Some(rest) = inner.strip_prefix('/') {
                let name = rest.split_whitespace().next().unwrap_or("");
                if !name.is_empty() {
                    tokens.push(Token::Close { name });
                }
            } else {
                let (core, self_closing) = match inner.strip_suffix('/') {
                    Some(stripped) => (stripped.trim_end(), true),
                    None => (inner, false),
                };
                let split_at = core
                    .find(|c: char| c.is_ascii_whitespace())
                    .unwrap_or(core.len());
                let name = &core[..split_at];
                let attrs = core[split_at..].trim();
                if !name.is_empty() {
                    tokens.push(Token::Open {
                        name,
                        attrs,
                        self_closing,
                    });
                }
            }
        } else {
            let start = i;
            while i < len && bytes[i] != b'<' {
                i += 1;
            }
            tokens.push(Token::Text(&xml[start..i]));
        }
    }

    tokens
}

fn local_name(name: &str) -> &str {
    name.rsplit_once(':').map(|(_, n)| n).unwrap_or(name)
}

fn get_attr(attrs: &str, wanted: &str) -> Option<String> {
    let bytes = attrs.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let key_start = i;
        while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' {
            i += 1;
        }
        let key = &attrs[key_start..i];
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len {
            break;
        }
        let quote = bytes[i];
        if quote != b'"' && quote != b'\'' {
            while i < len && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            continue;
        }
        i += 1;
        let val_start = i;
        while i < len && bytes[i] != quote {
            i += 1;
        }
        let val = &attrs[val_start..i];
        if i < len {
            i += 1;
        }
        if key == wanted || local_name(key) == wanted {
            return Some(decode_xml_entities(val));
        }
    }
    None
}

fn decode_xml_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp + 1..];
        if let Some(semi) = rest.find(';') {
            let entity = &rest[..semi];
            let decoded = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some('\u{00a0}'),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                }
                _ if entity.starts_with('#') => {
                    entity[1..].parse::<u32>().ok().and_then(char::from_u32)
                }
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &rest[semi + 1..];
                continue;
            }
        }
        out.push('&');
    }
    out.push_str(rest);
    out
}

/// Parses TTML timestamps: `HH:MM:SS.mmm`, `MM:SS.mmm`, `SS.mmm`, `12.34s`, `1234ms`.
pub fn parse_ttml_time_ms(raw: &str) -> Option<u64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(ms_str) = s.strip_suffix("ms") {
        let v: f64 = ms_str.trim().parse().ok()?;
        return (v.is_finite() && v >= 0.0).then_some(v.round() as u64);
    }
    if let Some(sec_str) = s.strip_suffix('s') {
        let v: f64 = sec_str.trim().parse().ok()?;
        return (v.is_finite() && v >= 0.0).then_some((v * 1000.0).round() as u64);
    }
    let parts: Vec<&str> = s.split(':').collect();
    let seconds: f64 = match parts.as_slice() {
        [sec] => sec.parse().ok()?,
        [min, sec] => {
            let m: f64 = min.parse().ok()?;
            let s: f64 = sec.parse().ok()?;
            m * 60.0 + s
        }
        [hr, min, sec] => {
            let h: f64 = hr.parse().ok()?;
            let m: f64 = min.parse().ok()?;
            let s: f64 = sec.parse().ok()?;
            h * 3600.0 + m * 60.0 + s
        }
        _ => return None,
    };
    if !seconds.is_finite() || seconds < 0.0 {
        return None;
    }
    Some((seconds * 1000.0).round() as u64)
}

/// True when a space-separated TTML `ttm:role` value contains `wanted`
/// (the spec allows a list of role tokens on a single element).
fn has_role(role: Option<&str>, wanted: &str) -> bool {
    role.map(|value| value.split_whitespace().any(|part| part == wanted))
        .unwrap_or(false)
}

fn is_opposite_agent(agent: Option<&str>) -> bool {
    let Some(agent) = agent.map(str::trim) else {
        return false;
    };
    if agent == "v2" || agent == "v2000" {
        return true;
    }
    let Some(num_str) = agent.strip_prefix('v') else {
        return false;
    };
    let Ok(num) = num_str.parse::<u32>() else {
        return false;
    };
    num > 0 && num < 1000 && num.is_multiple_of(2)
}

#[derive(Debug)]
struct SpanFrame {
    is_bg: bool,
    ignored_role: bool,
    begin_ms: Option<u64>,
    end_ms: Option<u64>,
    text: String,
}

/// Parses a TTML document into Hush's `Lyrics` model (`LyricsSource::Local`).
pub fn parse(xml: &str) -> Option<Lyrics> {
    if xml.trim().is_empty() || !xml.contains("<tt") {
        return None;
    }

    let tokens = tokenize(xml);
    let mut song_writers: Vec<String> = Vec::new();
    let mut in_songwriter = false;
    let mut songwriter_buf = String::new();

    let mut in_body = false;
    let mut in_p = false;
    let mut p_begin: Option<u64> = None;
    let mut p_end: Option<u64> = None;
    let mut p_agent: Option<String> = None;
    let mut p_is_bg = false;
    let mut p_plain_text = String::new();

    let mut lead_syllables: Vec<LyricSyllable> = Vec::new();
    let mut bg_syllables: Vec<LyricSyllable> = Vec::new();
    let mut span_stack: Vec<SpanFrame> = Vec::new();
    let mut pending_lead_gap = false;
    let mut pending_bg_gap = false;

    let mut synced: Vec<LyricLine> = Vec::new();
    let mut plain_lines: Vec<String> = Vec::new();

    for token in tokens {
        match token {
            Token::Open {
                name,
                attrs,
                self_closing,
            } => {
                let lname = local_name(name);
                if lname.eq_ignore_ascii_case("songwriter") && !self_closing {
                    in_songwriter = true;
                    songwriter_buf.clear();
                    continue;
                }
                if lname == "body" && !self_closing {
                    in_body = true;
                    continue;
                }
                if !in_body {
                    continue;
                }
                if lname == "p" && !self_closing {
                    in_p = true;
                    p_begin = get_attr(attrs, "begin").and_then(|v| parse_ttml_time_ms(&v));
                    p_end = get_attr(attrs, "end").and_then(|v| parse_ttml_time_ms(&v));
                    p_agent = get_attr(attrs, "ttm:agent").or_else(|| get_attr(attrs, "agent"));
                    // `ttm:role="x-bg"` on the `<p>` itself marks a standalone
                    // background/adlib line (as opposed to an inline x-bg span).
                    p_is_bg = has_role(
                        get_attr(attrs, "ttm:role")
                            .or_else(|| get_attr(attrs, "role"))
                            .as_deref(),
                        "x-bg",
                    );
                    p_plain_text.clear();
                    lead_syllables.clear();
                    bg_syllables.clear();
                    span_stack.clear();
                    pending_lead_gap = false;
                    pending_bg_gap = false;
                    continue;
                }
                if in_p && lname == "span" && !self_closing {
                    let role = get_attr(attrs, "ttm:role").or_else(|| get_attr(attrs, "role"));
                    // Spans inherit background-ness from their parent span, or
                    // from the enclosing `<p ttm:role="x-bg">`.
                    let parent_bg = span_stack.last().map(|f| f.is_bg).unwrap_or(p_is_bg);
                    let parent_ignored = span_stack.last().map(|f| f.ignored_role).unwrap_or(false);
                    let is_bg = parent_bg || has_role(role.as_deref(), "x-bg");
                    let ignored_role = parent_ignored
                        || ["x-roman", "x-translation", "x-translit"]
                            .iter()
                            .any(|r| has_role(role.as_deref(), r));
                    let begin_ms = get_attr(attrs, "begin").and_then(|v| parse_ttml_time_ms(&v));
                    let end_ms = get_attr(attrs, "end").and_then(|v| parse_ttml_time_ms(&v));
                    span_stack.push(SpanFrame {
                        is_bg,
                        ignored_role,
                        begin_ms,
                        end_ms,
                        text: String::new(),
                    });
                }
            }
            Token::Text(raw) => {
                if in_songwriter {
                    songwriter_buf.push_str(&decode_xml_entities(raw));
                    continue;
                }
                if !in_p {
                    continue;
                }
                let decoded = decode_xml_entities(raw);
                if let Some(top) = span_stack.last_mut() {
                    if top.ignored_role {
                        continue;
                    }
                    // Timed leaf span accumulates its own syllable text.
                    if top.begin_ms.is_some() {
                        top.text.push_str(&decoded);
                    } else if top.is_bg {
                        // Whitespace between timed spans inside an x-bg wrapper
                        if decoded.chars().any(char::is_whitespace) && !bg_syllables.is_empty() {
                            pending_bg_gap = true;
                        }
                        if !decoded.trim().is_empty() {
                            top.text.push_str(&decoded);
                        }
                    } else {
                        p_plain_text.push_str(&decoded);
                    }
                } else {
                    // Text directly inside <p> (whitespace between word spans or plain line text)
                    if decoded.chars().any(char::is_whitespace) && !lead_syllables.is_empty() {
                        pending_lead_gap = true;
                    }
                    p_plain_text.push_str(&decoded);
                }
            }
            Token::Close { name } => {
                let lname = local_name(name);
                if lname.eq_ignore_ascii_case("songwriter") && in_songwriter {
                    in_songwriter = false;
                    let trimmed = songwriter_buf.trim();
                    if !trimmed.is_empty() {
                        song_writers.push(trimmed.to_string());
                    }
                    continue;
                }
                if lname == "body" {
                    in_body = false;
                    continue;
                }
                if in_p && lname == "span" {
                    if let Some(frame) = span_stack.pop() {
                        if frame.ignored_role {
                            continue;
                        }
                        if let Some(start_ms) = frame.begin_ms {
                            let end_ms = frame
                                .end_ms
                                .filter(|&e| e >= start_ms)
                                .unwrap_or(start_ms)
                                .max(start_ms.saturating_add(1));
                            let mut text = frame.text;
                            if frame.is_bg {
                                text = text.replace(['(', ')'], "");
                            }
                            if text.trim().is_empty() {
                                continue;
                            }
                            let target = if frame.is_bg {
                                if pending_bg_gap {
                                    if let Some(prev) = bg_syllables.last_mut() {
                                        if !prev.text.ends_with(' ') {
                                            prev.text.push(' ');
                                        }
                                    }
                                    pending_bg_gap = false;
                                }
                                &mut bg_syllables
                            } else {
                                if pending_lead_gap {
                                    if let Some(prev) = lead_syllables.last_mut() {
                                        if !prev.text.ends_with(' ') {
                                            prev.text.push(' ');
                                        }
                                    }
                                    pending_lead_gap = false;
                                }
                                &mut lead_syllables
                            };
                            target.push(LyricSyllable {
                                start_ms,
                                end_ms,
                                text,
                                is_background: frame.is_bg,
                            });
                        }
                    }
                    continue;
                }
                if in_p && lname == "p" {
                    in_p = false;
                    let opposite_aligned = is_opposite_agent(p_agent.as_deref());

                    if !lead_syllables.is_empty() || !bg_syllables.is_empty() {
                        let start_ms = p_begin
                            .or_else(|| lead_syllables.first().map(|s| s.start_ms))
                            .or_else(|| bg_syllables.first().map(|s| s.start_ms))
                            .unwrap_or(0);
                        let end_ms = p_end
                            .or_else(|| lead_syllables.last().map(|s| s.end_ms))
                            .or_else(|| bg_syllables.last().map(|s| s.end_ms));

                        let (text, syllables, background, is_background) =
                            if !lead_syllables.is_empty() {
                                let lead_text: String =
                                    lead_syllables.iter().map(|s| s.text.as_str()).collect();
                                let bg = if bg_syllables.is_empty() {
                                    None
                                } else {
                                    Some(std::mem::take(&mut bg_syllables))
                                };
                                (
                                    lead_text.trim().to_string(),
                                    Some(std::mem::take(&mut lead_syllables)),
                                    bg,
                                    false,
                                )
                            } else {
                                let bg_text: String =
                                    bg_syllables.iter().map(|s| s.text.as_str()).collect();
                                (
                                    bg_text.trim().to_string(),
                                    Some(std::mem::take(&mut bg_syllables)),
                                    None,
                                    true,
                                )
                            };

                        if !text.is_empty() {
                            plain_lines.push(text.clone());
                            synced.push(LyricLine {
                                start_ms,
                                end_ms,
                                text,
                                syllables,
                                background,
                                opposite_aligned,
                                is_background,
                            });
                        }
                    } else {
                        let mut text = p_plain_text
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ");
                        if p_is_bg {
                            text = text.replace(['(', ')'], "");
                            text = text.trim().to_string();
                        }
                        if !text.is_empty() {
                            plain_lines.push(text.clone());
                            if let Some(start_ms) = p_begin {
                                synced.push(LyricLine {
                                    start_ms,
                                    end_ms: p_end,
                                    text,
                                    syllables: None,
                                    background: None,
                                    opposite_aligned,
                                    is_background: p_is_bg,
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    if synced.is_empty() && plain_lines.is_empty() {
        return None;
    }

    Some(Lyrics {
        plain: (!plain_lines.is_empty()).then(|| plain_lines.join("\n")),
        synced: (!synced.is_empty()).then_some(synced),
        title: None,
        artist: None,
        album: None,
        source: LyricsSource::Local,
        source_url: None,
        song_writers: (!song_writers.is_empty()).then_some(song_writers),
    })
}

fn format_ttml_time(ms: u64) -> String {
    let mins = ms / 60_000;
    let secs = (ms % 60_000) / 1_000;
    let millis = ms % 1_000;
    format!("{mins:02}:{secs:02}.{millis:03}")
}

fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Serialize synced `LyricLine`s (with optional word/syllable timings, duet
/// alignment, and background vocals) into Apple-Music-compatible TTML XML.
pub fn serialize(lines: &[LyricLine], title: Option<&str>, artist: Option<&str>) -> String {
    let has_word_timings = lines
        .iter()
        .any(|line| line.syllables.as_ref().is_some_and(|s| !s.is_empty()));
    let timing_mode = if has_word_timings { "Word" } else { "Line" };

    let mut xml = String::new();
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str(&format!(
        "<tt xmlns=\"http://www.w3.org/ns/ttml\" xmlns:ttm=\"http://www.w3.org/ns/ttml#metadata\" xmlns:itunes=\"http://music.apple.com/lyric-ttml-internal\" itunes:timing=\"{timing_mode}\">\n"
    ));

    if title.is_some() || artist.is_some() {
        xml.push_str("  <head>\n    <metadata>\n");
        if let Some(t) = title.filter(|s| !s.trim().is_empty()) {
            xml.push_str(&format!(
                "      <ttm:title>{}</ttm:title>\n",
                escape_xml(t.trim())
            ));
        }
        if let Some(a) = artist.filter(|s| !s.trim().is_empty()) {
            xml.push_str(&format!(
                "      <ttm:desc>{}</ttm:desc>\n",
                escape_xml(a.trim())
            ));
        }
        xml.push_str("    </metadata>\n  </head>\n");
    }

    xml.push_str("  <body>\n    <div>\n");

    for (idx, line) in lines.iter().enumerate() {
        let start_ms = line.start_ms;
        let end_ms = line
            .end_ms
            .filter(|&e| e > start_ms)
            .or_else(|| {
                line.syllables
                    .as_ref()
                    .and_then(|s| s.last().map(|w| w.end_ms))
                    .filter(|&e| e > start_ms)
            })
            .or_else(|| {
                lines
                    .get(idx + 1)
                    .map(|n| n.start_ms)
                    .filter(|&e| e > start_ms)
            })
            .unwrap_or(start_ms + 3_000);

        let agent = if line.opposite_aligned { "v2" } else { "v1" };
        let role_attr = if line.is_background {
            " ttm:role=\"x-bg\""
        } else {
            ""
        };

        xml.push_str(&format!(
            "      <p begin=\"{}\" end=\"{}\" ttm:agent=\"{agent}\"{role_attr}>",
            format_ttml_time(start_ms),
            format_ttml_time(end_ms),
        ));

        if let Some(syls) = line.syllables.as_ref().filter(|s| !s.is_empty()) {
            for syl in syls {
                let trailing_space = syl.text.ends_with(' ');
                let core = if trailing_space {
                    &syl.text[..syl.text.len() - 1]
                } else {
                    syl.text.as_str()
                };
                let syl_end = syl.end_ms.max(syl.start_ms + 1);
                xml.push_str(&format!(
                    "<span begin=\"{}\" end=\"{}\">{}</span>",
                    format_ttml_time(syl.start_ms),
                    format_ttml_time(syl_end),
                    escape_xml(core),
                ));
                if trailing_space {
                    xml.push(' ');
                }
            }
        } else {
            xml.push_str(&escape_xml(&line.text));
        }

        if let Some(bg) = line.background.as_ref().filter(|b| !b.is_empty()) {
            xml.push_str("<span ttm:role=\"x-bg\">");
            for syl in bg {
                let trailing_space = syl.text.ends_with(' ');
                let core = if trailing_space {
                    &syl.text[..syl.text.len() - 1]
                } else {
                    syl.text.as_str()
                };
                let syl_end = syl.end_ms.max(syl.start_ms + 1);
                xml.push_str(&format!(
                    "<span begin=\"{}\" end=\"{}\">{}</span>",
                    format_ttml_time(syl.start_ms),
                    format_ttml_time(syl_end),
                    escape_xml(core),
                ));
                if trailing_space {
                    xml.push(' ');
                }
            }
            xml.push_str("</span>");
        }

        xml.push_str("</p>\n");
    }

    xml.push_str("    </div>\n  </body>\n</tt>\n");
    xml
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_word_synced_ttml_with_split_syllables_bg_and_duet() {
        let sample = r#"<?xml version="1.0" encoding="UTF-8"?>
<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata" xmlns:itunes="http://music.apple.com/lyric-ttml-internal" itunes:timing="Word">
  <head>
    <metadata>
      <iTunesMetadata>
        <songwriters>
          <songwriter>Tiffany Day</songwriter>
          <songwriter>Niles Forester</songwriter>
        </songwriters>
      </iTunesMetadata>
    </metadata>
  </head>
  <body>
    <div>
      <p begin="00:01.000" end="00:03.000" ttm:agent="v1">
        <span begin="00:01.000" end="00:01.400">To</span> <span begin="00:01.400" end="00:02.000">you,</span> <span begin="00:02.100" end="00:02.400">say</span><span begin="00:02.400" end="00:03.000">ing</span>
        <span ttm:role="x-bg"><span begin="00:02.200" end="00:02.900">(Yeah)</span></span>
      </p>
      <p begin="00:03.200" end="00:04.500" ttm:agent="v2">
        <span begin="00:03.200" end="00:03.800">Reply</span> <span begin="00:03.800" end="00:04.500">back</span>
      </p>
    </div>
  </body>
</tt>"#;

        let lyrics = parse(sample).expect("valid TTML");
        assert_eq!(lyrics.source, LyricsSource::Local);
        assert_eq!(
            lyrics.song_writers.as_deref(),
            Some(&["Tiffany Day".to_string(), "Niles Forester".to_string()][..])
        );
        let lines = lyrics.synced.expect("synced lines");
        assert_eq!(lines.len(), 2);

        // Line 0: "To " + "you, " + "say" (adjacent!) + "ing"
        assert!(!lines[0].opposite_aligned);
        let syls = lines[0].syllables.as_ref().unwrap();
        assert_eq!(syls.len(), 4);
        assert_eq!(syls[0].text, "To ");
        assert_eq!(syls[1].text, "you, ");
        assert_eq!(syls[2].text, "say");
        assert_eq!(syls[3].text, "ing");
        let bg = lines[0].background.as_ref().unwrap();
        assert_eq!(bg.len(), 1);
        assert_eq!(bg[0].text, "Yeah");

        // Line 1: v2 is opposite-aligned
        assert!(lines[1].opposite_aligned);
        assert_eq!(lines[1].text, "Reply back");
    }

    #[test]
    fn parses_p_level_background_role() {
        // Apple Music emits standalone adlib lines with `ttm:role="x-bg"` on
        // the `<p>` element itself (not on an inner `<span>`).
        let sample = r#"<?xml version="1.0" encoding="UTF-8"?>
<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata" xmlns:itunes="http://music.apple.com/lyric-ttml-internal" itunes:timing="Word">
  <body>
    <div>
      <p begin="00:01:11.946" end="00:01:13.343" itunes:key="L22" ttm:agent="v1" ttm:role="x-bg">
        <span begin="00:01:11.946" end="00:01:13.343">(Holiday)</span>
      </p>
      <p begin="00:01:13.500" end="00:01:15.000" ttm:agent="v1">
        <span begin="00:01:13.500" end="00:01:15.000">Lead line</span>
      </p>
    </div>
  </body>
</tt>"#;

        let lyrics = parse(sample).expect("valid TTML");
        let lines = lyrics.synced.expect("synced lines");
        assert_eq!(lines.len(), 2);

        assert!(lines[0].is_background);
        assert_eq!(lines[0].text, "Holiday");
        let syls = lines[0].syllables.as_ref().expect("word timings kept");
        assert_eq!(syls.len(), 1);
        assert_eq!(syls[0].text, "Holiday");
        assert!(syls[0].is_background);
        assert_eq!(syls[0].start_ms, 71_946);

        assert!(!lines[1].is_background);
        assert_eq!(lines[1].text, "Lead line");
        assert!(!lines[1].syllables.as_ref().unwrap()[0].is_background);
    }

    #[test]
    fn p_level_background_role_survives_serialize_round_trip() {
        let sample = r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata">
  <body>
    <div>
      <p begin="00:01:11.946" end="00:01:13.343" ttm:agent="v1" ttm:role="x-bg">
        <span begin="00:01:11.946" end="00:01:13.343">(Holiday)</span>
      </p>
    </div>
  </body>
</tt>"#;

        let parsed = parse(sample).expect("valid TTML");
        let xml = serialize(parsed.synced.as_deref().unwrap_or(&[]), None, None);
        assert!(xml.contains("ttm:role=\"x-bg\""));

        let reparsed = parse(&xml).expect("re-parsed TTML");
        let lines = reparsed.synced.expect("synced lines");
        assert_eq!(lines.len(), 1);
        assert!(lines[0].is_background);
        assert_eq!(lines[0].text, "Holiday");
    }
}
