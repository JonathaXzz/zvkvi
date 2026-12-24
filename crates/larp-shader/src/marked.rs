//! Code that the translations of a few programs run, and no other's.
//!
//! A translation kept on disk is served as long as the translator that made it is this one, which is told by the text
//! of [`crate::sources`]: a change there translates the whole library again (half an hour on a 5700X3D). Code that runs
//! only for programs named by hash need not cost that. It stands in one of [`FILES`], or in one of the sources between
//! a line `//~ by program` and a line `//~ end`: [`shared`] leaves it out of the text the library is known by, and the
//! programs it runs for have it in their own key ([`code_for`], through `emit::rules_for`).
//!
//! What stands between such lines must change nothing for any other program.

use std::borrow::Cow;
use std::sync::OnceLock;

/// `CS_ScreenProbes_ActivateRays` (`emit::bitcode::opt::values`).
pub(crate) const ACTIVATE_RAYS: u64 = 0x39f0_e9ae_b156_a61c;
/// `CS_IrradianceCache_Shade` and `CS_IrradianceCache_ShadeVerify`.
const IRRADIANCE_CACHE: [u64; 2] = [0xa53a_7977_fe76_2268, 0x5a51_983c_7d66_607b];

const OPEN: &str = "//~ by program";
const CLOSE: &str = "//~ end";

/// The files that are such code from end to end, by their paths under `src/`.
pub const FILES: &[(&str, &str)] = &[
    ("emit/bitcode/opt/values.rs", include_str!("emit/bitcode/opt/values.rs")),
    ("marked.rs", include_str!("marked.rs")),
];

/// The lines of `text`, line ends included, each with whether it is marked (the marks are).
fn lines(text: &str) -> impl Iterator<Item = (bool, &str)> {
    let mut inside = false;
    text.split_inclusive('\n').map(move |line| match line.trim() {
        OPEN => {
            inside = true;
            (true, line)
        }
        CLOSE => {
            inside = false;
            (true, line)
        }
        _ => (inside, line),
    })
}

/// A source without what is marked in it: what every program's translation may run.
pub fn shared(text: &str) -> Cow<'_, str> {
    if text.contains(OPEN) {
        Cow::Owned(lines(text).filter(|(marked, _)| !marked).map(|(_, line)| line).collect())
    } else {
        Cow::Borrowed(text)
    }
}

/// Everything that is marked and [`FILES`], whatever their line ends and indentation.
fn code() -> &'static [u8; 32] {
    static CODE: OnceLock<[u8; 32]> = OnceLock::new();
    CODE.get_or_init(|| {
        let mut hash = blake3::Hasher::new();
        let marked = crate::sources().iter().flat_map(|text| lines(text)).filter(|(marked, _)| *marked);
        let whole = FILES.iter().flat_map(|(_, text)| text.lines());
        for line in marked.map(|(_, line)| line).chain(whole) {
            hash.update(line.trim().as_bytes());
            hash.update(b"\n");
        }
        *hash.finalize().as_bytes()
    })
}

/// `LARP_PLACE_VALUES=0`: these programs as every other, from the translations made before.
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_PLACE_VALUES").map_or(true, |v| !matches!(v.trim(), "0" | "off" | "false")))
}

/// Whether the program makes its repeated values once (`emit::bitcode::opt::values`), on Radeon cards.
pub(crate) fn places_values(hash: u64) -> bool {
    hash == ACTIVATE_RAYS && crate::emit::host_is_amd() && on()
}

/// Whether the program makes its lane masks again in each block that reads them. On RDNA 2, one made in another block
/// can make the irradiance cache's `ShadeVerify` turn too many probes away and `Shade` take much longer at night
/// (VODKA 0.9.2, `emit/by_hash.rs`, GPL-3.0-or-later).
pub(crate) fn keeps_masks_local(hash: u64) -> bool {
    IRRADIANCE_CACHE.contains(&hash) && crate::emit::host_is_amd() && crate::emit::host_is_rdna2() && on()
}

/// What the key of a program such code runs for has besides: that code.
pub(crate) fn code_for(hash: u64) -> Option<&'static [u8; 32]> {
    (places_values(hash) || keeps_masks_local(hash)).then(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_marked_is_left_out_and_the_rest_is_as_it_was() {
        let plain = "fn a() {\r\n    b();\r\n}\r\n";
        assert!(matches!(shared(plain), Cow::Borrowed(text) if text == plain));
        let marked = "fn a() {\r\n    //~ by program\r\n    c();\r\n    //~ end\r\n    b();\r\n}\r\n";
        assert_eq!(shared(marked), plain);
        assert_eq!(lines(marked).filter(|(marked, _)| *marked).count(), 3);
    }

    #[test]
    fn every_mark_opened_is_closed_before_the_next() {
        let mut found = 0;
        for text in crate::sources() {
            let mut inside = false;
            for line in text.lines().map(str::trim).filter(|line| line.starts_with("//~")) {
                assert!(line == if inside { CLOSE } else { OPEN }, "{line}");
                inside = !inside;
                found += usize::from(inside);
            }
            assert!(!inside, "a mark is left open");
        }
        assert!(found > 0);
    }

    #[test]
    fn the_files_are_not_among_the_sources() {
        for (path, text) in FILES {
            assert!(!crate::sources().contains(text), "{path}");
        }
    }
}
