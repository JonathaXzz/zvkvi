//! Replacement shaders of VODKA's that this program carries itself, for Radeon cards.
//!
//! These thirteen read a ray query's committed hit (its instance, geometry, primitive, front face, barycentrics)
//! before they know that there is one. DXR leaves that undefined, and on RDNA 4 it can end the device: on an RX 9070 XT 14 of
//! 100 world loads were lost with the stock shaders, none of 100 with two of them guarded (LiquidChrist, on
//! skuza-oss/vodka #3699). Ours (`shaders/replace`) are VODKA v0.7.7's with each such read behind the hit test; the
//! values were only used on a hit, so the picture is the same. The thirteenth, `02737aba304c298a`
//! (ComputeClosestDepth, its front face), is upstream VODKA v0.8.x's, guarded there.
//!
//! They are built in because the launcher keeps the `shader-replace` folder as VODKA's release has it. On
//! another card, or with `LARP_GUARDED_SHADERS=0`, the folder's are used (`larp_gpu::shader_replace`).
//!
//! ZvkVI: two more ([`CORRECTED`]) put a fault of the title's own right: CS_DenoiseShadowMaskPoissonDisc and
//! CS_DenoiseShadowMaskPoissonDiscPacked, the denoisers of the local lights' shadows. Where a pixel
//! lies in a wide half-shadow they add up nine samples of the light seen, each 0 to 1, and pack the root of that sum
//! in six bits that hold 1 at most; the rest ran into the two bits of the shadow's class, so a lit pixel could read
//! back almost black. Upstream VODKA v0.9.0's take the samples' mean (@Zedjones, VODKA #4057).
//!
//! ZvkVI 1.1.1: and the five that trace those shadows into their atlas, `07c93bfb77fecebb` and its siblings, from
//! upstream VODKA v0.9.1 (VODKA #1601, adapted there from @hodenbaer's #2460; GPL-3.0-or-later). They decide once for
//! a tile of 8 x 8 pixels whether its shadow is one value or needs a place in the atlas, but on the host the tile runs
//! as two waves of 32: each half decided for itself, and the other lanes read the tile's place before it was sure to
//! be written. Tiles came out dark and flickered. Sources, not the release's files; the programs do not translate, so
//! they bring their `.interface` too.
//!
//! The rest of that version's programs are not for this port: they go with its own form of the light tiles
//! (`launcher`'s `SHADER_PACK_TAG`).

use larp_hle::modules::d3d12x::shader_replace;

// GUARDED and CORRECTED: (`<hash>.<stage>`, the container, its `.views`, its `.interface`), made by build.rs.
include!(concat!(env!("OUT_DIR"), "/guarded.rs"));

/// Opens the replacement shaders: these, and the folder's.
pub fn open() -> anyhow::Result<()> {
    shader_replace::built_in(&[GUARDED, CORRECTED].concat());
    shader_replace::open().map_err(anyhow::Error::msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_built_in_replacement_is_usable() {
        assert_eq!((GUARDED.len(), CORRECTED.len()), (13, 7));
        assert_eq!(shader_replace::built_in(&[GUARDED, CORRECTED].concat()), 20);
        // Those of the shadows' atlas do not translate: each brings its interface and the structures it traces.
        assert!(GUARDED.iter().chain(&CORRECTED[..2]).all(|(_, _, _, interface)| interface.is_empty()));
        assert!(CORRECTED[2..].iter().all(|(_, _, views, interface)| !views.is_empty() && !interface.is_empty()));
    }

    #[test]
    fn the_local_shadows_denoisers_take_the_mean_of_their_nine_samples() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
        for (name, _, views, _) in &CORRECTED[..2] {
            let text = std::fs::read_to_string(dir.join(format!("{name}.hlsl"))).unwrap();
            assert_eq!(text.matches("* (1.0f / 9.0f);").count(), 1, "{name}");
            assert!(views.is_empty(), "{name}");
        }
    }

    /// What only a committed triangle has (`CommittedRayT` is the ray's end without one).
    const HIT_ONLY: [&str; 8] = [
        "CommittedInstance", "CommittedGeometryIndex", "CommittedPrimitiveIndex", "CommittedTriangle",
        "CommittedObjectRay", "CommittedObjectToWorld", "CommittedWorldToObject", "CommittedInstanceContribution",
    ];

    #[test]
    fn hit_data_is_read_only_behind_the_hit_test() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
        for (name, _, _, _) in GUARDED {
            let text = std::fs::read_to_string(dir.join(format!("{name}.hlsl"))).unwrap();
            let lines: Vec<&str> = text.lines().map(str::trim).collect();
            let reads = |l: &str| !l.starts_with("//") && HIT_ONLY.iter().any(|g| l.contains(&format!(".{g}")));
            let mut found = 0;
            for (n, _) in lines.iter().enumerate().filter(|(_, l)| reads(l)) {
                let before = lines[..n].iter().rposition(|l| !reads(l)).unwrap();
                assert_eq!(lines[before], "{", "{name}:{}", n + 1);
                assert!(lines[before - 1].starts_with("[branch] if ("), "{name}:{}", n + 1);
                found += 1;
            }
            assert!(found > 0, "{name}");
        }
    }
}
