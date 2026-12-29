//! A small, read-only vocabulary for assistant replies. The model supplies
//! literal data, never widget properties, actions, markup or resource paths.
/// Restrict this reply to the current prompt, without MCP or earlier turns.
pub const PREFIX: &str = "/visual ";
pub const MAX_PARTS: usize = 6;

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Kind {
    Bars,
    Trend,
    Share,
    Facts,
    Steps,
}

#[derive(Debug, PartialEq)]
#[non_exhaustive]
pub struct Visual {
    pub kind: Kind,
    pub title: String,
    pub rows: Vec<(String, String)>,
    // Chart coordinates in [0,1]. Text is kept verbatim for exact values.
    pub fractions: Vec<f64>,
}

fn field(text: &str, limit: usize) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()
        && text.chars().count() <= limit
        && !text.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        }))
    .then(|| text.to_owned())
}

fn coordinates(kind: Kind, rows: &[(String, String)]) -> Option<Vec<f64>> {
    if matches!(kind, Kind::Facts | Kind::Steps) {
        return Some(Vec::new());
    }
    let mut unit = None;
    let mut values = Vec::new();
    for (_, raw) in rows {
        let end = raw
            .find(|c: char| !c.is_ascii_digit() && !matches!(c, '.' | '-' | '+'))
            .unwrap_or(raw.len());
        let suffix = raw[end..].trim();
        if suffix.len() > 12
            || !suffix
                .chars()
                .all(|c| c.is_alphabetic() || "%°/".contains(c))
            || *unit.get_or_insert(suffix) != suffix
        {
            return None;
        }
        let value = raw[..end].parse::<f64>().ok()?;
        if !value.is_finite() || value.abs() > 1e15 || (kind != Kind::Trend && value < 0.) {
            return None;
        }
        values.push(value);
    }
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let (base, span) = match kind {
        Kind::Trend => {
            if values.len() < 2 {
                return None;
            }
            let min = values.iter().copied().fold(f64::INFINITY, f64::min);
            (min, max - min)
        }
        Kind::Share => {
            let sum = values.iter().sum::<f64>();
            if sum == 0. || (unit == Some("%") && (sum - 100.).abs() > 0.01) {
                return None;
            }
            (0., sum)
        }
        _ if unit == Some("%") && max <= 100. => (0., 100.),
        _ => (0., max),
    };
    for v in &mut values {
        *v = if span != 0. {
            (*v - base) / span
        } else if kind == Kind::Trend {
            0.5
        } else {
            0.
        };
    }
    Some(values)
}

impl Visual {
    pub fn parse(lang: &str, text: &str) -> Option<Self> {
        let kind = match lang {
            "uf-bars" => Kind::Bars,
            "uf-trend" => Kind::Trend,
            "uf-share" => Kind::Share,
            "uf-facts" => Kind::Facts,
            "uf-steps" => Kind::Steps,
            _ => return None,
        };
        if text.len() > 4096 {
            return None;
        }
        let mut lines = text.trim().lines().map(str::trim).peekable();
        let title = field(lines.next()?, 80)?;
        let limit = if kind == Kind::Share { MAX_PARTS } else { 12 };
        let mut rows = vec![];
        // Some Local replies separate each heading and its explanation
        // with a newline. Require numbered headings or blank separators.
        let pairs = kind == Kind::Steps && !text.contains('|');
        while let Some(line) = lines.next() {
            if line.trim().is_empty() {
                continue;
            }
            if rows.len() == limit {
                return None;
            }
            let (label, value) = if pairs {
                let detail = lines.next()?;
                if let Some(next) = lines.peek()
                    && !next.is_empty()
                    && !next.starts_with(&format!("{}. ", rows.len() + 2))
                {
                    return None;
                }
                (line, detail)
            } else {
                let pair = line.split_once('|')?;
                if pair.1.contains('|') {
                    return None;
                }
                pair
            };
            let label = if kind == Kind::Steps {
                label
                    .strip_prefix(&format!("{}. ", rows.len() + 1))
                    .unwrap_or(label)
            } else {
                label
            };
            rows.push((field(label, 64)?, field(value, 240)?));
        }
        if rows.is_empty() {
            return None;
        }
        let fractions = coordinates(kind, &rows)?;
        Some(Self {
            kind,
            title,
            rows,
            fractions,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn multiline_instructions() {
        let v = Visual::parse("uf-steps", "Tea\n\nHeat\nBoil water.\n\nPour\nFill cup.").unwrap();
        let numbered =
            Visual::parse("uf-steps", "Tea\n1. Heat\nBoil water.\n2. Pour\nFill cup.").unwrap();
        assert_eq!(v, numbered);
        assert_eq!(v.rows[1], ("Pour".into(), "Fill cup.".into()));
        assert!(Visual::parse("uf-steps", "Tea\nHeat\nBoil.\nExtra").is_none());
    }
    #[test]
    fn chart_scales() {
        for (kind, rows, expected) in [
            ("uf-bars", "A|0\nB|25%", None),
            ("uf-bars", "A|0%\nB|25%", Some(vec![0., 0.25])),
            ("uf-bars", "A|1 GB\nB|2 GB", Some(vec![0.5, 1.])),
            ("uf-bars", "A|0\nB|0", Some(vec![0., 0.])),
            ("uf-trend", "A|-5\nB|0\nC|5", Some(vec![0., 0.5, 1.])),
            ("uf-trend", "A|4\nB|4", Some(vec![0.5, 0.5])),
            ("uf-share", "A|3\nB|1", Some(vec![0.75, 0.25])),
        ] {
            assert_eq!(
                Visual::parse(kind, &format!("Title\n{rows}")).map(|v| v.fractions),
                expected
            );
        }
    }

    #[test]
    fn reject_invalid_or_oversized_data() {
        for (kind, rows) in [
            ("uf-trend", "A|5"),
            ("uf-share", "A|0"),
            ("uf-share", "A|55%\nB|55%"),
            ("uf-share", "A|-1\nB|2"),
            ("uf-bars", "A|NaN"),
            ("uf-bars", "A|1e400"),
            ("uf-bars", "A|1 GB\nB|3 MB"),
            ("uf-bars", "A|3.2.1"),
            ("uf-steps", "a|b|c"),
            ("uf-steps", "a|"),
            ("uf-facts", "a|b\u{202e}c"),
            ("uf-action", "a|approve"),
        ] {
            assert!(Visual::parse(kind, &format!("Title\n{rows}")).is_none());
        }
        assert!(Visual::parse("uf-share", &format!("Title\n{}", "A|3\n".repeat(7))).is_none());
        assert!(Visual::parse("uf-bars", &format!("Title\n{}", "A|3\n".repeat(13))).is_none());
        assert!(Visual::parse("uf-facts", &format!("Title\nA|{}", "x".repeat(241))).is_none());
    }
}
