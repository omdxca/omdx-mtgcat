// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Scryfall page links (`--link`).
//!
//! - A printing known from a picture match: `https://scryfall.com/card/{set}/{number}/{slug}`,
//!   built from the set code and collector number stored in the picture index (no lookup).
//! - Otherwise the card's own page: Scryfall's `scryfall_uri` for the oracle card, kept (as a short
//!   path) in the card-name data by `mtgcat data update`. Name data written by v0.0.1/v0.0.2 has no
//!   such path; those cards fall back to Scryfall's exact-name search, which redirects to the card page.
//!
//! Scryfall appends `?utm_source=api` to every `scryfall_uri` it serves; all query tracking
//! parameters are removed here.

pub const SITE: &str = "https://scryfall.com/";

/// Drop utm_* query parameters (and a `?` left empty) and any fragment.
pub fn strip_utm(url: &str) -> String {
    let url = url.split('#').next().unwrap_or(url);
    let Some((base, query)) = url.split_once('?') else { return url.to_string() };
    let keep: Vec<&str> = query.split('&').filter(|p| !p.is_empty() && !p.to_ascii_lowercase().starts_with("utm_")).collect();
    if keep.is_empty() {
        base.to_string()
    } else {
        format!("{base}?{}", keep.join("&"))
    }
}

/// What the names data stores for a `scryfall_uri`: utm removed and, for scryfall.com pages, only the path.
pub fn shorten(uri: &str) -> String {
    let u = strip_utm(uri);
    u.strip_prefix(SITE).map(str::to_string).unwrap_or(u)
}

/// Inverse of [`shorten`].
pub fn expand(stored: &str) -> String {
    if stored.starts_with("http://") || stored.starts_with("https://") {
        stored.to_string()
    } else {
        format!("{SITE}{stored}")
    }
}

/// Percent-encode everything but unreserved characters.
pub fn pct(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// Scryfall's URL slug of a card name: ASCII, lowercase, runs of other characters become one `-`
/// ("Fire // Ice" -> "fire-ice", "Lim-Dûl's Vault" -> "lim-duls-vault"). Scryfall redirects a
/// slightly different slug to the right page, so this only has to be close.
pub fn slug(name: &str) -> String {
    let mut o = String::new();
    for ch in deunicode::deunicode(name).chars() {
        if ch.is_ascii_alphanumeric() {
            o.push(ch.to_ascii_lowercase());
        } else if ch == '\'' || ch == '\u{2019}' {
            // "Urza's" -> "urzas"
        } else if !o.ends_with('-') {
            o.push('-');
        }
    }
    o.trim_matches('-').to_string()
}

/// Page of one printing.
pub fn print_url(set: &str, collector_number: &str, name: &str) -> String {
    let s = slug(name);
    let base = format!("{SITE}card/{}/{}", pct(&set.to_ascii_lowercase()), pct(collector_number));
    if s.is_empty() {
        base
    } else {
        format!("{base}/{s}")
    }
}

/// Fallback for a card without a stored page: Scryfall's exact-name search (303 to the card page).
pub fn search_url(name: &str) -> String {
    format!("{SITE}search?q={}", pct(&format!("!\"{}\"", name.replace('"', "\\\""))))
}

/// A Scryfall search-syntax string literal: wrapped in double quotes, inner `"` and `\`
/// backslash-escaped.
pub fn quoted(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        if c == '"' || c == '\\' {
            o.push('\\');
        }
        o.push(c);
    }
    o.push('"');
    o
}

/// The collector number as a `cn:` term, always quoted (`cn:"310"`, `cn:"38c"`): unquoted,
/// `cn:38c` is read as the number 38 and also matches 38a, 38b and 38d, and `cn:XLN-217` or
/// `cn:213★` match nothing, while `cn:"..."` is exact.
pub fn cn_term(collector_number: &str) -> String {
    format!("cn:{}", quoted(collector_number))
}

/// "s:fem cn:"38c"" (Scryfall advanced search), with a trailing "?" for a guessed printing.
pub fn set_terms(set: &str, collector_number: &str, guess: bool) -> String {
    format!("s:{} {}{}", set.to_ascii_lowercase(), cn_term(collector_number), if guess { "?" } else { "" })
}

/// A ready-to-paste Scryfall search for one printing:
/// `!"Hymn to Tourach" s:fem cn:"38c"`.
pub fn search_query(name: &str, set: &str, collector_number: &str) -> String {
    format!("!{} {}", quoted(name), set_terms(set, collector_number, false))
}

/// Page of one printing without the name slug: `https://scryfall.com/card/{set}/{number}`,
/// both URL-encoded (Scryfall redirects it to the page with the slug).
pub fn card_url(set: &str, collector_number: &str) -> String {
    format!("{SITE}card/{}/{}", pct(&set.to_ascii_lowercase()), pct(collector_number))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scryfall_search_syntax() {
        assert_eq!(search_query("Hymn to Tourach", "fem", "38c"), r#"!"Hymn to Tourach" s:fem cn:"38c""#);
        assert_eq!(search_query("Strix Serenade", "MH3", "71"), r#"!"Strix Serenade" s:mh3 cn:"71""#);
        assert_eq!(search_query("Karn Liberated", "plst", "NPH-1"), r#"!"Karn Liberated" s:plst cn:"NPH-1""#);
        assert_eq!(search_query("Rogue Kavu", "9ed", "213\u{2605}"), format!("!\"Rogue Kavu\" s:9ed cn:\"213{}\"", '\u{2605}'));
        // names with double quotes: backslash-escaped inside the quoted exact name
        assert_eq!(quoted("Henzie \"Toolbox\" Torre"), r#""Henzie \"Toolbox\" Torre""#);
        assert_eq!(set_terms("fem", "38c", true), r#"s:fem cn:"38c"?"#);
        assert_eq!(set_terms("fem", "38c", false), r#"s:fem cn:"38c""#);
        assert_eq!(set_terms("mh3", "71", false), r#"s:mh3 cn:"71""#);
    }

    #[test]
    fn card_urls_are_encoded() {
        assert_eq!(card_url("fem", "38c"), "https://scryfall.com/card/fem/38c");
        assert_eq!(card_url("PLST", "NPH-1"), "https://scryfall.com/card/plst/NPH-1");
        assert_eq!(card_url("9ed", "213\u{2605}"), "https://scryfall.com/card/9ed/213%E2%98%85");
    }

    #[test]
    fn strips_utm_only() {
        assert_eq!(strip_utm("https://scryfall.com/card/mh3/71/strix-serenade?utm_source=api"), "https://scryfall.com/card/mh3/71/strix-serenade");
        assert_eq!(strip_utm("https://scryfall.com/search?q=x&utm_source=api&utm_medium=a"), "https://scryfall.com/search?q=x");
        assert_eq!(strip_utm("https://scryfall.com/a?utm_source=api&lang=ja#top"), "https://scryfall.com/a?lang=ja");
        assert_eq!(strip_utm("https://scryfall.com/a"), "https://scryfall.com/a");
    }

    #[test]
    fn shorten_and_expand_roundtrip() {
        let long = "https://scryfall.com/card/mh3/71/strix-serenade?utm_source=api";
        assert_eq!(shorten(long), "card/mh3/71/strix-serenade");
        assert_eq!(expand(&shorten(long)), "https://scryfall.com/card/mh3/71/strix-serenade");
        assert_eq!(expand("https://example.org/x"), "https://example.org/x");
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("Strix Serenade"), "strix-serenade");
        assert_eq!(slug("Fire // Ice"), "fire-ice");
        assert_eq!(slug("Urza's Tower"), "urzas-tower");
        assert_eq!(slug("Lim-Dûl's Vault"), "lim-duls-vault");
        assert_eq!(slug("\"Ach! Hans, Run!\""), "ach-hans-run");
        assert_eq!(slug("Æther Vial"), "aether-vial");
    }

    #[test]
    fn print_urls() {
        assert_eq!(print_url("mh3", "71", "Strix Serenade"), "https://scryfall.com/card/mh3/71/strix-serenade");
        assert_eq!(print_url("MH3", "71", "Strix Serenade"), "https://scryfall.com/card/mh3/71/strix-serenade");
        assert_eq!(print_url("sld", "1\u{2605}", "Snow-Covered Plains"), "https://scryfall.com/card/sld/1%E2%98%85/snow-covered-plains");
        assert_eq!(print_url("pmh3", "MH3-71", "x"), "https://scryfall.com/card/pmh3/MH3-71/x");
    }

    #[test]
    fn search_fallback() {
        assert_eq!(search_url("Strix Serenade"), "https://scryfall.com/search?q=%21%22Strix%20Serenade%22");
        assert!(search_url("\"Ach! Hans, Run!\"").contains("%5C%22Ach"));
    }
}
