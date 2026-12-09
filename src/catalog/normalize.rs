// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Text normalization shared by the index and the OCR output.

/// Lowercase, fold accents (Lórien -> lorien, Æther -> aether), turn every
/// non-alphanumeric run into one space, trim.
pub fn normalize(s: &str) -> String {
    let folded = deunicode::deunicode(s).to_lowercase();
    let mut out = String::with_capacity(folded.len());
    let mut space = false;
    for c in folded.chars() {
        if c.is_ascii_alphanumeric() {
            if space && !out.is_empty() {
                out.push(' ');
            }
            space = false;
            out.push(c);
        } else if c == '\'' {
            // apostrophes join words: "Urza's" -> "urzas"
        } else {
            space = true;
        }
    }
    out
}

/// Fold characters OCR commonly confuses so they compare equal. Applied to
/// both index keys and OCR text.
pub fn fold_confusables(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '1' | '|' => 'l',
            '0' => 'o',
            '5' => 's',
            '8' => 'b',
            _ => c,
        })
        .collect::<String>()
        .replace("rn", "m")
}

/// Clean an OCR line before matching: drop short junk tokens at the ends that
/// usually come from the frame edge or mana symbols ("| Lightning Bolt @ R").
pub fn clean_ocr(s: &str) -> String {
    let n = normalize(s);
    let mut toks: Vec<&str> = n.split(' ').filter(|t| !t.is_empty()).collect();
    let junk = |t: &str| t.len() <= 1 || t.chars().all(|c| c.is_ascii_digit());
    while toks.len() > 1 && junk(toks[toks.len() - 1]) {
        toks.pop();
    }
    while toks.len() > 1 && junk(toks[0]) {
        toks.remove(0);
    }
    fold_confusables(&toks.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folds_accents_and_punctuation() {
        assert_eq!(normalize("Lim-Dûl's Vault"), "lim duls vault");
        assert_eq!(normalize("Æther Vial"), "aether vial");
        assert_eq!(normalize("Fire // Ice"), "fire ice");
        assert_eq!(normalize("  Urza's   Saga "), "urzas saga");
    }
    #[test]
    fn strips_ocr_junk() {
        assert_eq!(clean_ocr("| Lightning Bolt @ R"), "lightning bolt");
        assert_eq!(clean_ocr("Bo1t"), "bolt");
        assert_eq!(clean_ocr("Strix Serenade 4"), "strix serenade");
        assert_eq!(clean_ocr("Fog"), "fog");
    }
}
