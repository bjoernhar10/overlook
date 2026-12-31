//! Zentrale Design-Tokens für das Stylesheet und die mit Cairo gezeichneten Graphen.

/// Graphen, Kennzahlen, Tabellencontainer, Dialoge und Popovers.
pub const RADIUS_PANEL: u32 = 8;
/// Einträge der Seitenleiste, Listenzeilen und Ansichtswechsler.
pub const RADIUS_ITEM: u32 = 6;
/// Schaltflächen, Eingabe- und Suchfelder, Dropdowns und Filter.
pub const RADIUS_CONTROL: u32 = 5;
/// Tooltips, kleine Badges und Mini-Graphen der Prozessorkerne.
pub const RADIUS_SMALL: u32 = 4;
/// Bündige innere Elemente, die vom äußeren Container zugeschnitten werden.
pub const RADIUS_NONE: u32 = 0;

const TEMPLATE: &str = include_str!("style.css");

const TOKENS: [(&str, u32); 5] = [
    ("var(--radius-panel)", RADIUS_PANEL),
    ("var(--radius-item)", RADIUS_ITEM),
    ("var(--radius-control)", RADIUS_CONTROL),
    ("var(--radius-small)", RADIUS_SMALL),
    ("var(--radius-none)", RADIUS_NONE),
];

pub fn css() -> String {
    let mut css = TEMPLATE.to_owned();
    for (name, value) in TOKENS {
        css = css.replace(name, &format!("{value}px"));
    }
    css
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stylesheet_uses_only_radius_tokens() {
        for line in TEMPLATE.lines() {
            let line = line.trim();
            if line.starts_with("border") && line.contains("radius:") {
                let value = line.split_once(':').unwrap().1.trim().trim_end_matches(';');
                assert!(
                    TOKENS.iter().any(|(name, _)| *name == value),
                    "Radius ohne Token: {line}"
                );
            }
        }
        let rendered = css();
        assert!(!rendered.contains("var(--radius-"));
        assert!(rendered.contains("border-radius: 8px;"));
    }

    #[test]
    fn nested_radii_are_ordered() {
        const {
            assert!(RADIUS_PANEL >= RADIUS_ITEM);
            assert!(RADIUS_ITEM >= RADIUS_CONTROL);
            assert!(RADIUS_CONTROL >= RADIUS_SMALL);
        }
    }
}
