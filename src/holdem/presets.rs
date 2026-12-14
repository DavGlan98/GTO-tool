//! Named preflop ranges from `ranges/*.txt`, usable as `@id` wherever a
//! range is expected.

use super::range::Range;

const FILES: &[&str] = &[include_str!("../../ranges/6max-100bb.txt")];

#[derive(Clone, Debug, Default)]
pub struct Preset {
    pub id: String,
    pub name: String,
    /// The published share of all 1326 hands, when the source gives one.
    pub percent: Option<f64>,
    /// The published number of hand combos, when the source gives one.
    pub combos: Option<f64>,
    pub quality: String,
    pub source: String,
    pub notes: String,
    pub range: String,
}

/// Every preset, in file order.
pub fn all() -> Vec<Preset> {
    FILES.iter().flat_map(|f| parse_file(f)).collect()
}

pub fn find(id: &str) -> Option<Preset> {
    all().into_iter().find(|p| p.id.eq_ignore_ascii_case(id))
}

/// Parses `text` as a range, or looks it up as a preset if it starts with @.
pub fn resolve(text: &str) -> Result<Range, String> {
    match text.trim().strip_prefix('@') {
        Some(id) => {
            let preset = find(id).ok_or(format!("No preset named @{id}. Run `gto ranges` to list them."))?;
            Range::parse(&preset.range)
        }
        None => Range::parse(text),
    }
}

/// Blocks start with `[id]`, followed by `key: value` lines; `#` comments.
fn parse_file(text: &str) -> Vec<Preset> {
    let mut presets: Vec<Preset> = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(id) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            presets.push(Preset { id: id.to_string(), ..Default::default() });
            continue;
        }
        let (Some(preset), Some((key, value))) = (presets.last_mut(), line.split_once(':')) else {
            continue;
        };
        let value = value.trim().to_string();
        match key.trim() {
            "name" => preset.name = value,
            "percent" => preset.percent = value.parse().ok(),
            "combos" => preset.combos = value.parse().ok(),
            "quality" => preset.quality = value,
            "source" => preset.source = value,
            "notes" => preset.notes = value,
            "range" => preset.range = value,
            _ => {}
        }
    }
    presets
}

/// Number of hand combos, counting weights (a 50% hand is half a combo).
pub fn combos(range: &Range) -> f64 {
    range.weights.values().sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::holdem::range::class_name;

    #[test]
    fn every_preset_parses() {
        let presets = all();
        assert!(presets.len() >= 7);
        for p in &presets {
            assert!(!p.name.is_empty() && !p.source.is_empty(), "{} is missing fields", p.id);
            Range::parse(&p.range).unwrap_or_else(|e| panic!("@{}: {e}", p.id));
        }
    }

    /// Catches transcription mistakes: each range must hold the share of
    /// hands its source states, within rounding.
    #[test]
    fn sizes_match_published_percentages() {
        for p in all() {
            if let Some(expected) = p.percent {
                let actual = combos(&Range::parse(&p.range).unwrap()) / 1326.0 * 100.0;
                assert!((actual - expected).abs() < 0.15, "@{}: {actual:.2}% vs published {expected}%", p.id);
            }
        }
    }

    /// The same for sources that count combos: these must match exactly.
    #[test]
    fn sizes_match_published_combo_counts() {
        let wrong: Vec<String> = all()
            .iter()
            .filter_map(|p| {
                let expected = p.combos?;
                let actual = combos(&Range::parse(&p.range).unwrap());
                ((actual - expected).abs() > 1e-9).then(|| format!("@{}: {actual} combos vs published {expected}", p.id))
            })
            .collect();
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// The opener's range in a 3-bet pot can only hold hands it opens.
    #[test]
    fn calls_of_a_3bet_lie_within_the_open() {
        for p in all() {
            let Some(opener) = p.id.strip_suffix("-3bet").and_then(|id| id.split("-call-vs-").next()) else { continue };
            let open = resolve(&format!("@{opener}-rfi")).unwrap();
            let call = Range::parse(&p.range).unwrap();
            let outside: Vec<String> =
                call.weights.keys().filter(|h| !open.weights.contains_key(*h)).map(|&h| class_name(h)).collect();
            assert!(outside.is_empty(), "@{} calls with hands @{opener}-rfi does not open: {outside:?}", p.id);
        }
    }

    /// A hand cannot be both flat-called and 3-bet more than all the time.
    #[test]
    fn calls_and_3bets_vs_an_open_do_not_overlap() {
        for p in all() {
            let Some((who, opener)) = p.id.split_once("-call-vs-") else { continue };
            if opener.ends_with("-3bet") {
                continue;
            }
            let Some(three) = find(&format!("{who}-3bet-vs-{opener}")) else { continue };
            let (call, raise) = (Range::parse(&p.range).unwrap(), Range::parse(&three.range).unwrap());
            for (hand, w) in &call.weights {
                let total = w + raise.weights.get(hand).unwrap_or(&0.0);
                assert!(total <= 1.0 + 1e-9, "@{} and @{} together play {} {total} times", p.id, three.id, class_name(*hand));
            }
        }
    }

    #[test]
    fn resolves_presets_and_plain_ranges() {
        assert_eq!(resolve("AA").unwrap().weights.len(), 6);
        assert!(resolve("@btn-rfi").unwrap().weights.len() > 400);
        assert!(resolve("@BTN-RFI").is_ok());
        assert!(resolve("@nope").is_err());
    }

    #[test]
    fn flat_range_drops_the_3bets() {
        let flat = resolve("@bb-call-vs-btn").unwrap();
        let defend = resolve("@bb-defend-vs-btn").unwrap();
        assert!(combos(&flat) < combos(&defend));
        // AA is always 3-bet, so it never flat-calls.
        assert!(flat.weights.keys().all(|h| !(h[0] / 4 == 12 && h[1] / 4 == 12)));
    }
}
