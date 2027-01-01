//! The pairing code as dots, for a screen to draw.
use qrcode::{Color, EcLevel, QrCode};

/// Which dots of a QR code are dark.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Dots {
    /// How many there are in a row, and how many rows.
    pub count: u32,
    /// 1 for a dark one, row after row. The three corner markers are left out, as they look different.
    pub dark: Vec<u8>,
}

/// The dots for what a code says. `None` if that's too long for one.
#[uniffi::export]
pub fn dots(text: String) -> Option<Dots> {
    let code = QrCode::with_error_correction_level(text, EcLevel::M).ok()?;
    let count = code.width();
    let is_marker = |x: usize, y: usize| (x < 7 && (y < 7 || y >= count - 7)) || (x >= count - 7 && y < 7);
    let dark = code.to_colors().into_iter().enumerate();
    let dark = dark.map(|(at, color)| u8::from(color == Color::Dark && !is_marker(at % count, at / count))).collect();
    Some(Dots { count: count as u32, dark })
}

#[cfg(test)]
#[expect(clippy::indexing_slicing, clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn leaves_out_the_markers() {
        let Dots { count, dark } = dots("BOUND".into()).unwrap();
        let rows: Vec<_> = dark.chunks(count as usize).collect();
        assert_eq!((rows.len(), count), (21, 21));
        assert!(rows[..7].iter().all(|row| row[..7] == [0; 7] && row[14..] == [0; 7]));
        assert!(rows[14..].iter().all(|row| row[..7] == [0; 7]));
        // The line of every other dot between two markers.
        assert_eq!(rows[6][7..14], [0, 1, 0, 1, 0, 1, 0]);
        assert_eq!(dots("a".repeat(3000)), None);
    }
}
