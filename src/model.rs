//! Shared data types for page annotations, rendering and AI responses.
use serde::{Deserialize, Serialize};

/// Normalized 0..1000 coordinates relative to a page image.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bubble {
    #[serde(default)]
    pub id: Option<u32>,
    /// Text in the source language (transcribed by vision AI or sidecar annotations).
    #[serde(alias = "source", alias = "original", alias = "s")]
    pub text: String,
    /// speech | narration | thought | system | sfx | shout
    #[serde(rename = "type", alias = "kind", default = "d_speech")]
    pub kind: String,
    /// [x0, y0, x1, y1] in 0..1000 page coordinates around the text area.
    #[serde(alias = "box", alias = "bounds", alias = "rect")]
    pub bbox: [f32; 4],
    #[serde(default, alias = "translation", alias = "translated_text", alias = "t")]
    pub translated: Option<String>,
    #[serde(default)]
    pub skip: bool,
    /// Optional tilt of the bubble/text in degrees (positive = clockwise, clamped to ±45).
    #[serde(default, alias = "angle", alias = "degrees")]
    pub rotation: f32,
}
fn d_speech() -> String {
    "speech".into()
}

impl Bubble {
    pub fn effective_kind(&self) -> &str {
        let k = self.kind.trim().to_lowercase();
        match k.as_str() {
            "speech" | "narration" | "thought" | "system" | "sfx" | "shout" => match k.as_str() {
                "speech" => "speech",
                "narration" => "narration",
                "thought" => "thought",
                "system" => "system",
                "sfx" => "sfx",
                "shout" => "shout",
                _ => "speech",
            },
            _ => "speech",
        }
    }
    pub fn translation(&self) -> &str {
        self.translated.as_deref().unwrap_or("")
    }
}

/// Parse either `{"bubbles":[...]}` or a bare `[...]` array.
pub fn parse_annotations(v: &serde_json::Value) -> Vec<Bubble> {
    if let Some(arr) = v.as_array() {
        return arr
            .iter()
            .filter_map(|x| serde_json::from_value::<Bubble>(x.clone()).ok())
            .collect();
    }
    if let Some(arr) = v.get("bubbles").and_then(|b| b.as_array()) {
        return arr
            .iter()
            .filter_map(|x| serde_json::from_value::<Bubble>(x.clone()).ok())
            .collect();
    }
    Vec::new()
}

/// Style bucket for typography & colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Normal,
    Shout,
    Profane,
    Thought,
    System,
    Sfx,
    Ending,
}

pub fn classify_bubble(b: &Bubble) -> Style {
    let raw = b.text.trim();
    let up = raw.to_uppercase();
    let kind = b.effective_kind();
    let bad = [
        "BASTARD", "SH*T", "SHIT", "FUCK", "DAMN", "HELL", "SON OF A", "IDIOT", "MORON", "ASSHOLE",
        "BITCH", "SCUM", "JERK", "TRASH",
    ];
    if kind == "sfx" {
        return Style::Sfx;
    }
    if kind == "system" || raw.starts_with('[') {
        return Style::System;
    }
    if up.contains("TO BE CONTINUED") {
        return Style::Ending;
    }
    fn has_phrase(hay: &str, needle: &str) -> bool {
        let mut from = 0usize;
        while let Some(pos) = hay[from..].find(needle) {
            let a = from + pos;
            let b = a + needle.len();
            let before_ok = hay[..a]
                .chars()
                .next_back()
                .map(|c| !c.is_alphanumeric())
                .unwrap_or(true);
            let after_ok = hay[b..]
                .chars()
                .next()
                .map(|c| !c.is_alphanumeric())
                .unwrap_or(true);
            if before_ok && after_ok {
                return true;
            }
            from = a + 1;
        }
        false
    }
    if kind == "shout" || bad.iter().any(|w| has_phrase(&up, w)) {
        if bad.iter().any(|w| has_phrase(&up, w)) {
            return Style::Profane;
        }
        return Style::Shout;
    }
    if kind == "thought" {
        return Style::Thought;
    }
    let letters = raw.chars().filter(|c| c.is_alphabetic()).count().max(1);
    let upper = raw.chars().filter(|c| c.is_uppercase()).count();
    if raw.contains('!')
        && ((upper * 100 / letters) >= 65 && letters >= 3 || raw.matches('!').count() >= 2)
    {
        return Style::Shout;
    }
    if kind == "narration" {
        return Style::Thought;
    }
    Style::Normal
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_both_shapes() {
        let raw = r#"[{"type":"speech","text":"Hi","bbox":[0,0,100,100]}]"#;
        let v: serde_json::Value = serde_json::from_str(raw).unwrap();
        let b = parse_annotations(&v);
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].effective_kind(), "speech");
        let wrapped: serde_json::Value =
            serde_json::from_str(r#"{"bubbles":[{"text":"Yo","bbox":[1,2,3,4],"type":"shout"}]}"#)
                .unwrap();
        assert_eq!(parse_annotations(&wrapped)[0].effective_kind(), "shout");
    }
    #[test]
    fn sidecar_accepts_common_aliases() {
        let raw = r#"[{"kind":"narration","source":"Once upon a time.","box":[10,20,900,300],"translation":"یکی بود یکی نبود.","angle":-4}]"#;
        let v: serde_json::Value = serde_json::from_str(raw).unwrap();
        let b = parse_annotations(&v);
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].effective_kind(), "narration");
        assert_eq!(b[0].text, "Once upon a time.");
        assert_eq!(b[0].translation(), "یکی بود یکی نبود.");
        assert_eq!(b[0].rotation, -4.0);
    }
    #[test]
    fn classify_styles() {
        let mk = |t: &str, k: &str| Bubble {
            id: None,
            text: t.into(),
            kind: k.into(),
            bbox: [0.0; 4],
            translated: None,
            skip: false,
            rotation: 0.0,
        };
        assert_eq!(
            classify_bubble(&mk("Hello! Welcome to KUMO.", "speech")),
            Style::Normal
        );
        assert_eq!(
            classify_bubble(&mk("DON'T LET YOUR GUARD DOWN!", "shout")),
            Style::Shout
        );
        assert_eq!(
            classify_bubble(&mk("You bastard!", "speech")),
            Style::Profane
        );
        assert_eq!(
            classify_bubble(&mk("[EFFECT: PARALYZE]", "system")),
            Style::System
        );
        assert_eq!(classify_bubble(&mk("BOOM", "sfx")), Style::Sfx);
        assert_eq!(
            classify_bubble(&mk("To Be Continued...", "speech")),
            Style::Ending
        );
    }
}
