//! Names that end up in questions to the user.
#![allow(clippy::unwrap_used)]

use bound_domain::*;

#[test]
fn ordinary_names_are_kept() {
    for name in ["My Mac", "Kitchen iPad", "Zoë’s iPhone", "李的手机", "👩‍💻 laptop", "a"] {
        assert_eq!(DeviceName::new(name).unwrap().as_str(), name);
        assert_eq!(DeviceName::new(name).unwrap().shown(), name);
    }
}

#[test]
fn misleading_names_are_refused_or_cleaned() {
    let cases = [
        ("  My Mac ", Some("My Mac")),
        ("My\nMac", Some("MyMac")),
        // Would show the text after it backwards.
        ("My \u{202e}caM", Some("My caM")),
        ("My\u{200b} Mac", Some("My Mac")),
        ("My\u{2028}Mac", Some("MyMac")),
        ("", None),
        (" \u{200b}\t", None),
    ];
    for (name, clean) in cases {
        assert_eq!(DeviceName::new(name), None, "{name:?}");
        assert_eq!(DeviceName::cleaned(name).as_ref().map(DeviceName::as_str), clean, "{name:?}");
    }
    // Older versions let these through, so they're only left out where somebody reads them.
    for (name, shown) in [("Sam\u{200C}", "Sam"), ("Sam\u{2800}", "Sam"), ("S\u{E0061}am", "Sam"), ("\u{2800}", "?")] {
        assert_eq!(DeviceName::new(name).unwrap().as_str(), name);
        assert_eq!(DeviceName::new(name).unwrap().shown(), shown, "{name:?}");
        assert_eq!(DeviceName::cleaned(name).map_or("?".into(), |name| name.shown()), shown, "{name:?}");
    }
    let long = "é".repeat(65);
    assert_eq!(DeviceName::new(&long), None);
    assert_eq!(DeviceName::cleaned(&long).unwrap().as_str(), "é".repeat(64));
}

#[test]
fn owner_secrets_are_never_printed() {
    assert_eq!(format!("{:?}", OwnerSecret([7; 32])), "OwnerSecret(hidden)");
}
