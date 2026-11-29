//! The flight panel's flying shells (`tools/overlay/flight_shells_bin.py`): one per shell type,
//! drawn in the game's icon style with the nose to the right, premultiplied BGRA with a soft dark
//! edge, at `STORE` pixels per card pixel.

use std::sync::OnceLock;

pub struct Sprite {
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// The shell body's centre (sprite px): the point that follows the path.
    pub anchor: (f32, f32),
    pub bgra: Vec<u8>,
}

/// Every sprite and the pixels stored per card pixel.
fn sprites() -> &'static (f32, Vec<Sprite>) {
    static SPRITES: OnceLock<(f32, Vec<Sprite>)> = OnceLock::new();
    SPRITES.get_or_init(|| {
        let bytes: &[u8] = include_bytes!("../assets/flight_shells.bin");
        assert_eq!(&bytes[..4], b"MTCF", "flight shell asset");
        let count = usize::from(u16::from_le_bytes([bytes[4], bytes[5]]));
        let f32_at = |at: usize| f32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
        let store = f32_at(6);
        let mut at = 10;
        let list = (0..count)
            .map(|_| {
                let len = usize::from(bytes[at]);
                let name = String::from_utf8(bytes[at + 1..at + 1 + len].to_vec()).expect("sprite name");
                at += 1 + len;
                let width = u32::from(u16::from_le_bytes([bytes[at], bytes[at + 1]]));
                let height = u32::from(u16::from_le_bytes([bytes[at + 2], bytes[at + 3]]));
                let anchor = (f32_at(at + 4), f32_at(at + 8));
                at += 12;
                let size = (width * height * 4) as usize;
                let bgra = bytes[at..at + size].to_vec();
                at += size;
                Sprite { name, width, height, anchor, bgra }
            })
            .collect();
        (store, list)
    })
}

/// Pixels stored per card pixel.
pub fn store() -> f32 {
    sprites().0
}

/// The flying shell of a shell data `type` ("HE" -> "he"); `None` for types without one (tank
/// rounds, missiles), which fly as a dot.
pub fn for_kind(kind: &str) -> Option<&'static Sprite> {
    let name = match kind {
        "HE" => "he",
        "TIME FUZE" => "time-fuze",
        "PROXIMITY FUZE" => "proximity-fuze",
        "SMOKE" => "smoke",
        "CLUSTER" => "cluster",
        "INCENDIARY" => "incendiary",
        "HESH" => "hesh",
        "Top Attack Shell" => "top-attack",
        "ROCKET" => "rocket",
        "THERMOBARIC" => "thermobaric",
        _ => return None,
    };
    sprites().1.iter().find(|s| s.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_artillery_type_has_its_flying_shell() {
        for kind in ["HE", "TIME FUZE", "PROXIMITY FUZE", "SMOKE", "CLUSTER", "INCENDIARY", "HESH", "Top Attack Shell", "ROCKET", "THERMOBARIC"] {
            let s = for_kind(kind).unwrap_or_else(|| panic!("{kind}"));
            assert_eq!(s.bgra.len(), (s.width * s.height * 4) as usize, "{kind}");
            assert!(s.anchor.0 > 0.0 && s.anchor.0 < s.width as f32 && s.anchor.1 > 0.0 && s.anchor.1 < s.height as f32, "{kind}");
        }
        assert!(for_kind("APFSDS").is_none());
        assert!(store() > 1.0);
    }
}
