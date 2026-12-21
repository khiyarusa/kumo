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
            "speech" | "narration" | "thought" | "system" | "sfx" | "shout" | "free" => {
                match k.as_str() {
                    "speech" => "speech",
                    "narration" => "narration",
                    "thought" => "thought",
                    "system" => "system",
                    "sfx" => "sfx",
                    "shout" => "shout",
                    "free" => "free",
                    _ => "speech",
                }
            }
            _ => "speech",
        }
    }
    pub fn translation(&self) -> &str {
        self.translated.as_deref().unwrap_or("")
    }
}

/// Clean up annotation lists coming from vision models or external OCR tools:
/// normalise reversed/clamped boxes, drop degenerate entries, clamp rotation and bubble kinds.
pub fn sanitize_bubbles(bubbles: &mut Vec<Bubble>) {
    bubbles.retain_mut(|b| {
        let mut x0 = b.bbox[0].min(b.bbox[2]);
        let mut x1 = b.bbox[0].max(b.bbox[2]);
        let mut y0 = b.bbox[1].min(b.bbox[3]);
        let mut y1 = b.bbox[1].max(b.bbox[3]);
        if !x0.is_finite() || !x1.is_finite() || !y0.is_finite() || !y1.is_finite() {
            return false;
        }
        x0 = x0.clamp(0.0, 1000.0);
        x1 = x1.clamp(0.0, 1000.0);
        y0 = y0.clamp(0.0, 1000.0);
        y1 = y1.clamp(0.0, 1000.0);
        b.bbox = [x0, y0, x1, y1];
        if x1 - x0 < 4.0 || y1 - y0 < 3.0 {
            return false;
        }
        if !b.rotation.is_finite() {
            b.rotation = 0.0;
        }
        b.rotation = b.rotation.clamp(-45.0, 45.0);
        b.kind = b.effective_kind().to_string();
        b.text = b.text.trim().to_string();
        b.translated = b
            .translated
            .take()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        !(b.text.is_empty() && b.translated.is_none()) && !b.skip
    });
}

/// Parse either `{"bubbles":[...]}` or a bare `[...]` array.
pub fn parse_annotations(v: &serde_json::Value) -> Vec<Bubble> {
    let mut bubbles: Vec<Bubble> = if let Some(arr) = v.as_array() {
        arr.iter()
            .filter_map(|x| serde_json::from_value::<Bubble>(x.clone()).ok())
            .collect()
    } else if let Some(arr) = v.get("bubbles").and_then(|b| b.as_array()) {
        arr.iter()
            .filter_map(|x| serde_json::from_value::<Bubble>(x.clone()).ok())
            .collect()
    } else {
        Vec::new()
    };
    sanitize_bubbles(&mut bubbles);
    bubbles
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
    let chars_len = raw.chars().count();
    let bangs = raw.matches('!').count();
    // Shouts are short, punchy lines. Manga lettering is all-caps, so a normal sentence ending
    // with a single '!' must stay black body text; only multiple bangs or very short commands
    // get the red display style.
    let all_caps = (upper * 100 / letters) >= 65 && letters >= 3;
    let ends_bang = raw.trim_end().ends_with('!');
    if bangs >= 2 || (ends_bang && all_caps && chars_len <= 12) {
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
        let wrapped: serde_json::Value = serde_json::from_str(
            r#"{"bubbles":[{"text":"Yo","bbox":[10,20,300,400],"type":"shout"}]}"#,
        )
        .unwrap();
        assert_eq!(parse_annotations(&wrapped)[0].effective_kind(), "shout");
    }
    #[test]
    fn sanitizer_fixes_boxes_and_drops_junk() {
        let raw = r#"[
          {"type":"SPEECH","text":"  Hello  ","bbox":[900,800,100,50],"rotation":99},
          {"type":"speech","text":"tiny","bbox":[10,10,12,11]},
          {"type":"speech","text":"   ","bbox":[0,0,100,100]},
          {"type":"weird","text":"Hi","bbox":[100,100,500,400],"angle":"bad"},
          {"type":"speech","text":"Kept text","bbox":[-20,100,300,1200],"translation":"  سلام  "}
        ]"#;
        let v: serde_json::Value = serde_json::from_str(raw).unwrap();
        let b = parse_annotations(&v);
        assert_eq!(b.len(), 2, "{b:?}");
        assert_eq!(b[0].kind, "speech");
        assert_eq!(b[0].text, "Hello");
        assert_eq!(&b[0].bbox[..2], &[100.0, 50.0]);
        assert_eq!(&b[0].bbox[2..], &[900.0, 800.0]);
        assert_eq!(b[0].rotation, 45.0);
        assert_eq!(b[1].kind, "speech"); // unknown kind normalised
        assert_eq!(&b[1].bbox[..2], &[0.0, 100.0]);
        assert_eq!(&b[1].bbox[2..], &[300.0, 1000.0]);
        assert_eq!(b[1].translation(), "سلام");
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

    #[test]
    fn long_all_caps_caption_with_quoted_bang_is_not_a_shout() {
        let long = Bubble {
            id: None,
            text: "THOSE RARE OCCURRENCES WHERE PEOPLE, AFTER WAKING FROM NEAR-DEATH EXPERIENCES, WOULD EXCLAIM, \"I SAW THE LIGHT!\" WITH COLD SWEAT ROLLING DOWN THE SIDES OF THEIR FACES.".into(),
            kind: "speech".into(),
            bbox: [0.0, 0.0, 100.0, 100.0],
            translated: None,
            skip: false,
            rotation: 0.0,
        };
        assert_eq!(classify_bubble(&long), Style::Normal);
        let short = Bubble {
            text: "CHARGE!".into(),
            ..long.clone()
        };
        assert_eq!(classify_bubble(&short), Style::Shout);
        let double = Bubble {
            text: "I SAID NO!!".into(),
            ..long.clone()
        };
        assert_eq!(classify_bubble(&double), Style::Shout);
        // Manga lettering is all-caps: a normal sentence ending in '!' is not a red shout bubble.
        let sentence = Bubble {
            text: "YOU'RE CURSED, SO I WILL EXORCISE YOU!".into(),
            ..long.clone()
        };
        assert_eq!(classify_bubble(&sentence), Style::Normal);
        let panic = Bubble {
            text: "WHAT SHOULD I DO?!".into(),
            ..long.clone()
        };
        assert_eq!(classify_bubble(&panic), Style::Normal);
        let crap = Bubble {
            text: "CRAP!".into(),
            ..long.clone()
        };
        assert_eq!(classify_bubble(&crap), Style::Shout);
    }
}
