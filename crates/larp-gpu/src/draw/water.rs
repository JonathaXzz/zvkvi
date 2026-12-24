//! The water's reflections traced at the screen's resolution: their temporal
//! resolve, CS_TemporalResolve2_Water, run over the whole of each tile.
//!
//! From VODKA (#533, aqu1nex), after Nerr/larp-nerr f73e22b; GPL-3.0-or-later.
//! The console traces them at half resolution only, and the title's dispatch
//! of this resolve (title+0x4d79fa, build 1.0.2.1) names the record for half
//! resolution (64 bytes into the arguments) whatever the resolution, where
//! its other reflection passes ask for theirs (title+0x55beff0). The tile
//! classification fills the record of the resolution in use, so at full
//! resolution the resolve ran on nothing or on a quarter of each tile, and
//! the water kept a smeared picture of frames before. The translation's part
//! is in larp-shader's `by_hash/code.rs` (four groups to a tile).

use super::*;

/// CS_TemporalResolve2_Water, by its program's hash.
const RESOLVE: &str = "9a33a94e28209a2f";

/// From the record for full resolution to the one for half.
const RECORD_DISTANCE: u64 = 64;

type Extent = (u64, u32);

/// The title's arguments of an indirect dispatch.
#[derive(Clone, Copy)]
pub(super) struct Records {
    pub address: u64,
    pub bytes: u64,
    /// The start of the title's buffer that holds them.
    pub buffer: u64,
}

/// The record for full resolution, to run in place of the title's.
pub(super) struct FullRecord {
    pub address: u64,
    pub needs_split: bool,
}

/// The record counts four groups of 8x8 for each 16x16 tile with water. Only
/// the grid is known here, not how many tiles have water: the dispatch goes in
/// parts only if the whole grid could pass the host's limit of groups.
fn needs_split((width, height): Extent) -> bool {
    let tiles = width.div_ceil(16).saturating_mul(u64::from(height.div_ceil(16)));
    tiles > u64::from(crate::indirect::PART / 4)
}

/// The sizes seen (traced, written) and whether the record was replaced. The
/// quality and the resolution can change during play: each is said once, up
/// to the length of the list.
type Layout = (Extent, Extent, bool);

fn first_layout(seen: &[std::sync::OnceLock<Layout>], layout: Layout) -> bool {
    for slot in seen {
        let mut first = false;
        let saved = slot.get_or_init(|| {
            first = true;
            layout
        });
        if *saved == layout {
            return first;
        }
    }
    false
}

/// Where the record for full resolution is, if the reflections are traced at
/// the size they are resolved at and it lies in the title's own buffer (a
/// shadow may hold others beside it) and in the shadow (`start`, `bytes`).
fn full_record(records: Records, (start, bytes): (u64, u64), traced: Extent, written: Extent) -> Option<u64> {
    if traced != written || traced.0 == 0 || traced.1 == 0 || records.bytes < 12 {
        return None;
    }
    let offset = records.address.checked_sub(start)?;
    if !offset.is_multiple_of(4) || offset.checked_add(records.bytes)? > bytes {
        return None;
    }
    let at = records.address.checked_sub(RECORD_DISTANCE)?;
    (at >= start && at >= records.buffer).then_some(at)
}

/// The handle `offset_dwords` into `table`, if a whole descriptor of `heap`
/// starts there ([`crate::descriptor::Heap::index`] takes any byte of one).
fn view_handle(heap: &crate::descriptor::Heap, table: u64, offset_dwords: u32) -> Option<u64> {
    let handle = table.checked_add(u64::from(offset_dwords) * 4)?;
    (heap.handle(heap.index(handle)?)? == handle).then_some(handle)
}

impl State {
    /// For an indirect dispatch of the water's temporal resolve with the
    /// reflections traced at full resolution: the record to run in place of
    /// the title's. `span`: of the shadow that holds the title's record.
    pub(super) fn water_arguments(&self, pipeline: &HostPipeline, records: Records, span: (u64, u64)) -> Option<FullRecord> {
        let stage = pipeline.stages.first().filter(|s| s.shader.hash == RESOLVE)?;
        let &Root::Table(table) = self.roots_ref(true).get(1)? else {
            return None;
        };
        let heap = self.heap_of(table).filter(|h| !h.samplers())?;
        let extent = |offset: u32, kind| -> Option<Extent> {
            let used = |u: &UsedResource| {
                u.root == RootType::Table && u.slot == 1 && u.kind == kind && u.table_offset_dwords == offset
            };
            if !stage.translated().used.iter().any(used) {
                return None;
            }
            let view = crate::descriptor::view(view_handle(heap, table, offset)?)?;
            let view = crate::descriptor::host::placed_texture(&view).unwrap_or(view);
            // The first mip is at another place in each kind of description.
            let (resource, mip) = match (kind, view) {
                (ResourceType::Srv, View::Shader(r, None)) | (ResourceType::Uav, View::Unordered(r, _, None)) => (r, 0),
                (ResourceType::Srv, View::Shader(r, Some(d))) if d[1] == D3D12_SRV_DIMENSION_TEXTURE2D.0 as u32 => (r, d[4]),
                (ResourceType::Uav, View::Unordered(r, _, Some(d))) if d[1] == D3D12_UAV_DIMENSION_TEXTURE2D.0 as u32 => {
                    (r, d[2])
                }
                _ => return None,
            };
            let copy = crate::resource::host_copy(resource as This)?;
            // SAFETY: the shared copy holds the texture over the call.
            let desc = unsafe { copy.texture.GetDesc() };
            if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || mip >= u32::from(desc.MipLevels) {
                return None;
            }
            Some((desc.Width.checked_shr(mip)?.max(1), desc.Height.checked_shr(mip)?.max(1)))
        };
        // The traced radiance (t at 0x1a0 of the table) and the resolved one (u at 0x200).
        let traced = extent(104, ResourceType::Srv)?;
        let written = extent(128, ResourceType::Uav)?;
        let record = full_record(records, span, traced, written);
        static SEEN: [std::sync::OnceLock<Layout>; 16] = [const { std::sync::OnceLock::new() }; 16];
        if first_layout(&SEEN, (traced, written, record.is_some())) {
            tracing::info!(
                "water reflections: traced at {}x{}, resolved at {}x{}: {}",
                traced.0,
                traced.1,
                written.0,
                written.1,
                match &record {
                    Some(_) if needs_split(written) => "the title's record for full resolution runs, in parts",
                    Some(_) => "the title's record for full resolution runs",
                    None if traced == written => "the title's own record runs (no record for full resolution before it)",
                    None => "the title's own record runs",
                }
            );
        }
        record.map(|address| FullRecord { address, needs_split: needs_split(written) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dispatch_in_parts_keeps_every_quarter_of_every_tile() {
        let part = crate::indirect::PART;
        assert!(!needs_split((127 * 16, 129 * 16))); // 16,383 tiles
        assert!(needs_split((2048, 2048))); // 16,384 tiles
        assert!(!needs_split((1920, 1080)));
        assert!(!needs_split((2560, 1440)));
        assert!(needs_split((3840, 2160)));
        for tiles in [16_383, 16_384, 240 * 135, 240 * 136] {
            let groups = tiles * 4;
            assert!(groups <= crate::indirect::SPLIT * part);
            let mut seen = vec![0u8; tiles as usize];
            for base in (0..groups).step_by(part as usize) {
                for local in 0..part.min(groups - base) {
                    // The group base is added before the shift and the mask:
                    // the second part can begin on a tile's fourth quarter.
                    let group = local + base;
                    let mask = &mut seen[(group >> 2) as usize];
                    let quarter = 1 << (group & 3);
                    assert_eq!(*mask & quarter, 0);
                    *mask |= quarter;
                }
            }
            assert!(seen.iter().all(|&mask| mask == 0xf));
        }
    }

    #[test]
    fn a_view_is_read_only_where_a_whole_descriptor_starts() {
        let heap = crate::descriptor::test_view_heap();
        let table = heap.end() - 32 - 128 * 4;
        for offset in [48, 104, 128] {
            assert_eq!(view_handle(&heap, table, offset), Some(table + u64::from(offset) * 4));
        }
        // Four bytes from the end still index the last descriptor.
        assert!(heap.index(heap.end() - 4).is_some());
        assert_eq!(view_handle(&heap, table + 28, 128), None);
        assert_eq!(view_handle(&heap, table + 32, 128), None);
        assert_eq!(view_handle(&heap, u64::MAX - 3, 104), None);
    }

    #[test]
    fn each_layout_is_said_once_up_to_a_limit() {
        let seen = [const { std::sync::OnceLock::new() }; 3];
        let full = (1280, 720);
        let half = (640, 360);
        assert!(first_layout(&seen, (half, full, false)));
        assert!(!first_layout(&seen, (half, full, false)));
        assert!(first_layout(&seen, (full, full, false)));
        assert!(first_layout(&seen, (full, full, true)));
        assert!(!first_layout(&seen, (half, full, false)));
        assert!(!first_layout(&seen, ((960, 540), (1920, 1080), false)));
    }

    #[test]
    fn the_full_record_is_used_only_at_equal_sizes_and_inside_the_titles_buffer() {
        let full = (1920, 1080);
        let args = |address, bytes, buffer| Records { address, bytes, buffer };
        let record = |offset: u64, traced| full_record(args(4096 + offset, 12, 4096), (4096, 96), traced, full);
        assert_eq!(record(64, full), Some(4096));
        assert_eq!(record(84, full), Some(4116));
        for offset in [0, 60, 65, 88] {
            assert_eq!(record(offset, full), None);
        }
        // Half resolution, on both axes or on one, stays with the title's.
        for traced in [(960, 540), (960, 1080), (1920, 540)] {
            assert_eq!(record(64, traced), None);
        }
        // The shadow holds both records, the title's buffer only the second.
        assert_eq!(full_record(args(4160, 12, 4160), (4096, 96), full, full), None);
        assert_eq!(full_record(args(64, 12, 0), (0, 96), (0, 0), (0, 0)), None);
        assert_eq!(full_record(args(32, 12, 0), (0, 96), full, full), None);
        assert_eq!(full_record(args(64, 8, 0), (0, 96), full, full), None);
        assert_eq!(full_record(args(u64::MAX - 3, 12, 0), (0, u64::MAX), full, full), None);
    }
}
