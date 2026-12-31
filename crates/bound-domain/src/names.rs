//! What may be in a name that somebody else chose.
use alloc::string::String;

/// Leaves out what draws as nothing or turns the text around it, so that a name can't look like another
/// one than it is. What real names need stays: a joiner in a script or an emoji that has them, one choice
/// of a character's form, and the flags of parts of a country.
pub fn without_invisible(name: &str) -> String {
    let mut shown = String::with_capacity(name.len());
    let mut rest = name.chars().filter(|c| !is_invisible(*c)).peekable();
    // How much of a flag's region has come since the black flag.
    let mut region = None;
    while let Some(c) = rest.next() {
        let last = shown.chars().next_back();
        region = match c {
            BLACK_FLAG => Some(0),
            _ if is_tag(c) => region.map(|length: usize| length + 1).filter(|length| *length <= LONGEST_REGION),
            _ => None,
        };
        let stays = if is_joiner(c) {
            last.is_some_and(can_join) && rest.peek().is_some_and(|next| can_join(*next) && !is_form(*next) && !is_tag(*next))
        } else if is_form(c) {
            last.is_some_and(|last| !last.is_whitespace() && !is_joiner(last) && !is_form(last))
        } else {
            !is_tag(c) || region.is_some()
        };
        if stays {
            shown.push(c);
        }
    }
    shown
}

const BLACK_FLAG: char = '\u{1F3F4}';
/// Five letters and an end, such as for Wales.
const LONGEST_REGION: usize = 6;

/// Never of use in a name: hyphens and marks that aren't drawn, fillers of Hangul, vowels of Khmer, marks
/// that turn text around, those of shorthand and music, and what Unicode has set aside for more of these.
#[rustfmt::skip]
fn is_invisible(c: char) -> bool {
    matches!(c,
        '\u{AD}' | '\u{34F}' | '\u{61C}' | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}' | '\u{3164}' | '\u{FFA0}'
        | '\u{200B}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}' | '\u{FFF0}'..='\u{FFFB}'
        | '\u{1BCA0}'..='\u{1BCA3}' | '\u{1D159}' | '\u{1D173}'..='\u{1D17A}'
        | '\u{E0000}'..='\u{E001F}' | '\u{E0080}'..='\u{E00FF}' | '\u{E01F0}'..='\u{E0FFF}')
}

/// The two joiners, and a separator that does the same in Mongolian.
fn is_joiner(c: char) -> bool {
    matches!(c, '\u{200C}' | '\u{200D}' | '\u{180E}')
}

/// Chooses a form of the character before it: an emoji in color, or a variant of a Chinese or Mongolian one.
fn is_form(c: char) -> bool {
    matches!(c, '\u{180B}'..='\u{180D}' | '\u{180F}' | '\u{FE00}'..='\u{FE0F}' | '\u{E0100}'..='\u{E01EF}')
}

fn is_tag(c: char) -> bool {
    matches!(c, '\u{E0020}'..='\u{E007F}')
}

/// The scripts before Arabic, such as Latin, Greek and Cyrillic, have no use for joiners.
fn can_join(c: char) -> bool {
    c >= '\u{600}' && !c.is_whitespace() && !is_joiner(c)
}

#[cfg(test)]
mod tests {
    use alloc::format;

    use super::without_invisible;

    #[test]
    fn names_that_need_joiners_stay() {
        for name in [
            "می\u{200C}خواهم.pdf",
            "क\u{94D}\u{200D}ष ශ\u{DCA}\u{200D}ර",
            "👩\u{200D}💻",
            "👩🏽\u{200D}❤\u{FE0F}\u{200D}💋\u{200D}👨🏻",
            "🏴\u{E0067}\u{E0062}\u{E0077}\u{E006C}\u{E0073}\u{E007F} Wales",
            "1\u{FE0F}\u{20E3} 葛\u{E0100}城 ᠠ\u{180B}",
            "Zoë’s 李的 한국어 a b",
        ] {
            assert_eq!(without_invisible(name), name, "{name:?}");
        }
    }

    #[test]
    fn whatever_draws_as_nothing_goes() {
        for (name, shown) in [
            ("a\u{AD}\u{34F}\u{3164}\u{2067}b", "ab"),
            ("Sam\u{200D}", "Sam"),
            ("S\u{200C}am", "Sam"),
            ("👩\u{200D}\u{200D}\u{200D}💻", "👩\u{200D}💻"),
            ("👩\u{200D}", "👩"),
            ("👩\u{FE0F}\u{FE0F}\u{FE0F}", "👩\u{FE0F}"),
            ("a \u{FE0F}b", "a b"),
            ("a\u{E0061}\u{E007F}b", "ab"),
        ] {
            assert_eq!(without_invisible(name), shown, "{name:?}");
            assert_eq!(without_invisible(shown), shown, "{name:?}");
        }
        let long = "\u{E0061}".repeat(40);
        assert_eq!(without_invisible(&format!("🏴{long}x")).chars().count(), 8, "a flag, the longest region, and what follows");
    }
}
