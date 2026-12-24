//! What the title's sound asked of us and did not get in time, told every few seconds while
//! something is off. A cut in the sound leaves no trace otherwise: the title mixes on, with
//! silence where the missing part was to be.
//!
//! The clock is the title's own: its sound thread asks for the Opus results once in every
//! round of its mixer, about every five milliseconds ([`mixer_round`]).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// How often the line can come.
const EVERY: Duration = Duration::from_secs(5);
/// Rounds of the mixer further apart than this count as late.
const LATE_ROUND_US: u64 = 30_000;
/// An Opus packet is worth telling about from here on: the title asks for one 20 ms packet
/// at a time and has one in hand.
const LATE_PACKET_US: u64 = 12_000;

struct Counts {
    rounds: AtomicU64,
    late_rounds: AtomicU64,
    worst_round_us: AtomicU64,
    packets: AtomicU64,
    worst_packet_us: AtomicU64,
    lost_packets: AtomicU64,
    short_voices: AtomicU64,
    silence: AtomicU64,
    bad_frames: AtomicU64,
    dry_rings: AtomicU64,
    held_blocks: AtomicU64,
    not_numbers: AtomicU64,
}

static NOW: Counts = Counts {
    rounds: AtomicU64::new(0),
    late_rounds: AtomicU64::new(0),
    worst_round_us: AtomicU64::new(0),
    packets: AtomicU64::new(0),
    worst_packet_us: AtomicU64::new(0),
    lost_packets: AtomicU64::new(0),
    short_voices: AtomicU64::new(0),
    silence: AtomicU64::new(0),
    bad_frames: AtomicU64::new(0),
    dry_rings: AtomicU64::new(0),
    held_blocks: AtomicU64::new(0),
    not_numbers: AtomicU64::new(0),
};

/// One interval's counts, taken out of [`NOW`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Told {
    rounds: u64,
    late_rounds: u64,
    worst_round_us: u64,
    packets: u64,
    worst_packet_us: u64,
    lost_packets: u64,
    short_voices: u64,
    silence: u64,
    bad_frames: u64,
    dry_rings: u64,
    held_blocks: u64,
    not_numbers: u64,
}

impl Counts {
    fn take(&self) -> Told {
        let take = |n: &AtomicU64| n.swap(0, Relaxed);
        Told {
            rounds: take(&self.rounds),
            late_rounds: take(&self.late_rounds),
            worst_round_us: take(&self.worst_round_us),
            packets: take(&self.packets),
            worst_packet_us: take(&self.worst_packet_us),
            lost_packets: take(&self.lost_packets),
            short_voices: take(&self.short_voices),
            silence: take(&self.silence),
            bad_frames: take(&self.bad_frames),
            dry_rings: take(&self.dry_rings),
            held_blocks: take(&self.held_blocks),
            not_numbers: take(&self.not_numbers),
        }
    }
}

impl Told {
    fn off(&self) -> bool {
        self.late_rounds
            + self.lost_packets
            + self.short_voices
            + self.bad_frames
            + self.held_blocks
            + self.not_numbers
            != 0
            || self.worst_packet_us >= LATE_PACKET_US
    }
}

/// The title's sound thread begins a round of its mixer.
pub(super) fn mixer_round() {
    static BEGAN: OnceLock<Instant> = OnceLock::new();
    static LAST_US: AtomicU64 = AtomicU64::new(0);
    // (Never 0, which stands for "none yet".)
    let now = BEGAN.get_or_init(Instant::now).elapsed().as_micros() as u64 + 1;
    let last = LAST_US.swap(now, Relaxed);
    NOW.rounds.fetch_add(1, Relaxed);
    if last == 0 {
        watch();
        return;
    }
    let apart = now.saturating_sub(last);
    NOW.worst_round_us.fetch_max(apart, Relaxed);
    if apart >= LATE_ROUND_US {
        NOW.late_rounds.fetch_add(1, Relaxed);
    }
}

/// An Opus packet's sound is there, this long after the title asked.
pub(super) fn packet_ready(after: Duration) {
    NOW.packets.fetch_add(1, Relaxed);
    NOW.worst_packet_us.fetch_max(after.as_micros() as u64, Relaxed);
}

/// An Opus packet that did not decode; its time was filled in.
pub(super) fn packet_lost() {
    NOW.lost_packets.fetch_add(1, Relaxed);
}

/// An XMA voice whose data gave less sound than the title expects of it.
pub(super) fn voice_short() -> u64 {
    static EVER: AtomicU64 = AtomicU64::new(0);
    NOW.short_voices.fetch_add(1, Relaxed);
    EVER.fetch_add(1, Relaxed) + 1
}

/// Samples of silence given in place of what a short voice lacked.
pub(super) fn silence(samples: usize) {
    NOW.silence.fetch_add(samples as u64, Relaxed);
}

pub(super) fn bad_frame() {
    NOW.bad_frames.fetch_add(1, Relaxed);
}

/// The title emptied a voice's ring while the voice still had data to decode.
pub(super) fn ring_dry() {
    NOW.dry_rings.fetch_add(1, Relaxed);
}

/// The title's sound thread waited for room in a reverb stream.
pub(super) fn block_held() {
    NOW.held_blocks.fetch_add(1, Relaxed);
}

/// Samples that were no numbers (or infinite) reached the reverb.
pub(super) fn not_numbers(samples: u64) {
    if samples != 0 {
        NOW.not_numbers.fetch_add(samples, Relaxed);
    }
}

/// Writes the line, on a thread of its own: the log must not hold the sound up.
fn watch() {
    if cfg!(test) {
        return;
    }
    let began = std::thread::Builder::new().name("larp-audio-health".into()).spawn(|| {
        let mut since = Instant::now();
        loop {
            std::thread::sleep(EVERY);
            let told = NOW.take();
            let seconds = since.elapsed().as_secs_f32();
            since = Instant::now();
            if told.off() {
                tracing::info!("{}", line(&told, seconds));
            }
        }
    });
    if let Err(error) = began {
        tracing::debug!(%error, "sound: nobody to watch over it");
    }
}

fn line(told: &Told, seconds: f32) -> String {
    let ms = |us: u64| us as f32 / 1000.0;
    format!(
        "sound: in the last {seconds:.0} s the title's mixer went {} rounds, {} of them late (at worst {:.0} ms after \
         the one before); Opus: {} packets, the slowest ready after {:.1} ms, {} lost; XMA: {} voices with less sound \
         than the title expects ({} samples of silence given), {} bad frames, {} rings dry; reverb: {} blocks held the \
         mixer up, {} samples were no numbers",
        told.rounds,
        told.late_rounds,
        ms(told.worst_round_us),
        told.packets,
        ms(told.worst_packet_us),
        told.lost_packets,
        told.short_voices,
        told.silence,
        told.bad_frames,
        told.dry_rings,
        told.held_blocks,
        told.not_numbers,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quiet_interval_says_nothing_and_every_fault_does() {
        let fine = Told { rounds: 940, worst_round_us: 9_000, packets: 80, worst_packet_us: 900, dry_rings: 3, silence: 0, ..Told::default() };
        assert!(!fine.off());
        for told in [
            Told { late_rounds: 1, ..fine },
            Told { worst_packet_us: LATE_PACKET_US, ..fine },
            Told { lost_packets: 1, ..fine },
            Told { short_voices: 1, ..fine },
            Told { bad_frames: 1, ..fine },
            Told { held_blocks: 1, ..fine },
            Told { not_numbers: 1, ..fine },
        ] {
            assert!(told.off(), "{told:?}");
        }
    }

    #[test]
    fn counts_are_taken_once() {
        let counts = Counts {
            rounds: AtomicU64::new(7),
            late_rounds: AtomicU64::new(1),
            worst_round_us: AtomicU64::new(31_000),
            packets: AtomicU64::new(5),
            worst_packet_us: AtomicU64::new(400),
            lost_packets: AtomicU64::new(2),
            short_voices: AtomicU64::new(3),
            silence: AtomicU64::new(256),
            bad_frames: AtomicU64::new(4),
            dry_rings: AtomicU64::new(6),
            held_blocks: AtomicU64::new(8),
            not_numbers: AtomicU64::new(9),
        };
        let told = counts.take();
        assert_eq!((told.rounds, told.short_voices, told.silence, told.not_numbers), (7, 3, 256, 9));
        assert_eq!(counts.take(), Told::default());
        let line = line(&told, 5.0);
        assert!(line.contains("7 rounds, 1 of them late (at worst 31 ms"), "{line}");
        assert!(line.contains("3 voices with less sound than the title expects (256 samples"), "{line}");
    }
}
