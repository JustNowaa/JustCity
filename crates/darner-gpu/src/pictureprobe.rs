//! What a run's log needs to say why the picture is stair-stepped or soft
//! with DLSS or FSR in place of the title's upscaler: one line about every
//! ten seconds each, counted from what passes anyway.
//!
//! - The jitter the title passes with each upscale dispatch
//!   ([`note_jitter`], from `crate::streamline::upscale`): how many
//!   dispatches, how many with a zero jitter, the range and the number of
//!   different offsets. A temporal upscaler resolves detail only from frames
//!   rendered at different sub-pixel offsets; every dispatch at (0, 0) is a
//!   plain enlargement of the render size, whatever else is right. The idea
//!   of the range per report is larp's (GPL-3.0-or-later,
//!   `crates/larp-gpu/src/dlss.rs`, `JITTER` and its report's "jitter passed
//!   x a..b, y c..d"); the zero and distinct counts and the verdict are ours.
//! - `DARNER_JITTER_PROBE=1` (off by default: a pipeline lookup for each
//!   three-vertex draw): the sub-pixel offset in the projection the title's
//!   fullscreen velocity pass is given ([`note_projection`], from
//!   `crate::streamline::fsr::camera`), in render pixels. It says whether the
//!   scene was rendered with the jitter the dispatch names.
//! - The level bias in the sampler descriptions the title makes
//!   ([`note_sampler`], from `crate::sampler::console`): the host sampler
//!   gets that word as it is, so this is both what the title asks for and
//!   what the host filters with. The title's global bias itself is logged by
//!   `darner_hle::texevents` (`DARNER_TEX_TIMES=1`).
//! - The stretch between the swap chain and the window ([`shown_scale`],
//!   said by `crate::host` when either size changes).

use std::sync::Mutex;
use std::sync::atomic::{AtomicI32, AtomicU32, AtomicU64, Ordering::Relaxed};

/// Offsets seen since the last line.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Offsets {
    pub count: u64,
    /// Both parts within a thousandth of a pixel of 0.
    pub zero: u64,
    /// The same offset as the one before.
    pub repeated: u64,
    /// Least and most, x then y.
    pub x: [f32; 2],
    pub y: [f32; 2],
    /// Different offsets (to 1/1024 pixel), at most [`DISTINCT`] kept.
    distinct: Vec<[i32; 2]>,
    last: Option<[i32; 2]>,
}

/// More different offsets than this are not told apart (FSR's sequence at
/// the ultra performance ratio has 72).
const DISTINCT: usize = 96;

impl Offsets {
    pub(crate) const NEW: Self =
        Self { count: 0, zero: 0, repeated: 0, x: [f32::MAX, f32::MIN], y: [f32::MAX, f32::MIN], distinct: Vec::new(), last: None };

    pub(crate) fn add(&mut self, offset: [f32; 2]) {
        if !offset[0].is_finite() || !offset[1].is_finite() {
            return;
        }
        let key = offset.map(|v| (v * 1024.0).round() as i32);
        self.count += 1;
        self.zero += u64::from(key == [0, 0]);
        self.repeated += u64::from(self.last == Some(key));
        self.last = Some(key);
        self.x = [self.x[0].min(offset[0]), self.x[1].max(offset[0])];
        self.y = [self.y[0].min(offset[1]), self.y[1].max(offset[1])];
        if self.distinct.len() < DISTINCT && !self.distinct.contains(&key) {
            self.distinct.push(key);
        }
    }

    pub(crate) fn distinct(&self) -> usize {
        self.distinct.len()
    }

    /// What the offsets say (`None`: too few to say).
    pub(crate) fn verdict(&self) -> Option<Verdict> {
        if self.count < 30 {
            return None;
        }
        Some(if self.zero == self.count {
            Verdict::None
        } else if self.distinct.len() == 1 {
            Verdict::Stuck
        } else if self.distinct.len() < 4 {
            Verdict::Few
        } else {
            Verdict::Moves
        })
    }

    fn text(&self) -> String {
        if self.count == 0 {
            return "none".to_owned();
        }
        format!(
            "{} of them, {} at (0, 0), {} the same as the one before; x {:.3}..{:.3}, y {:.3}..{:.3} render pixels; {}{} different offsets",
            self.count,
            self.zero,
            self.repeated,
            self.x[0],
            self.x[1],
            self.y[0],
            self.y[1],
            self.distinct(),
            if self.distinct.len() == DISTINCT { " or more" } else { "" }
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// Every offset is (0, 0).
    None,
    /// One offset, not zero, every time.
    Stuck,
    /// Two or three offsets.
    Few,
    Moves,
}

struct Jitter {
    offsets: Offsets,
    render: [u32; 2],
    output: [u32; 2],
}

static JITTER: Mutex<Jitter> = Mutex::new(Jitter { offsets: Offsets::NEW, render: [0; 2], output: [0; 2] });
static PROJECTION: Mutex<Offsets> = Mutex::new(Offsets::NEW);
/// The last dispatch's render size, for [`note_projection`].
static RENDER: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
/// Velocity-pass cameras at another viewport than the render size.
static PROJECTION_ELSEWHERE: AtomicU64 = AtomicU64::new(0);

/// FSR's jitter phase count for a ratio (`ffxFsr3GetJitterPhaseCount`: 8
/// times the ratio of the pixel areas), what DLSS's guide asks for too.
pub(crate) fn phases(render: u32, output: u32) -> u32 {
    if render == 0 {
        return 0;
    }
    (8.0 * (output as f32 / render as f32).powi(2)) as u32
}

/// An upscale dispatch of the title's: its jitter (render pixels, as the
/// title passes it, before `DARNER_DLSS_JITTER`) and sizes.
pub(crate) fn note_jitter(jitter: [f32; 2], render: [u32; 2], output: [u32; 2]) {
    RENDER[0].store(render[0], Relaxed);
    RENDER[1].store(render[1], Relaxed);
    let mut j = JITTER.lock().unwrap_or_else(|e| e.into_inner());
    j.offsets.add(jitter);
    (j.render, j.output) = (render, output);
}

/// `DARNER_JITTER_PROBE=1`, read once.
pub(crate) fn projection_probe() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("DARNER_JITTER_PROBE").is_some_and(|v| v == "1"))
}

/// The velocity pass's camera: its viewport and the projection's offset in
/// clip space (2 is the whole viewport).
pub(crate) fn note_projection(viewport: [f32; 2], offset: [f32; 2]) {
    let render = [RENDER[0].load(Relaxed), RENDER[1].load(Relaxed)];
    if (0..2).any(|i| (viewport[i] - render[i] as f32).abs() >= 0.5) {
        PROJECTION_ELSEWHERE.fetch_add(1, Relaxed);
        return;
    }
    let pixels = [0, 1].map(|i| offset[i] * render[i] as f32 * 0.5);
    PROJECTION.lock().unwrap_or_else(|e| e.into_inner()).add(pixels);
}

/// Sampler descriptions by their level bias in tenths, -4.0 to 4.0 (the
/// ends take what lies beyond).
const BUCKETS: usize = 81;
static SAMPLER_BIAS: [AtomicU32; BUCKETS] = [const { AtomicU32::new(0) }; BUCKETS];
/// Least and most bias, in thousandths.
static SAMPLER_RANGE: [AtomicI32; 2] = [AtomicI32::new(i32::MAX), AtomicI32::new(i32::MIN)];
/// Descriptions whose secondary bias (word 12) is not 0, and its range in
/// thousandths: the host sampler is not given it.
static SAMPLER_SECOND: AtomicU32 = AtomicU32::new(0);
static SAMPLER_SECOND_RANGE: [AtomicI32; 2] = [AtomicI32::new(i32::MAX), AtomicI32::new(i32::MIN)];

fn bucket(bias: f32) -> usize {
    ((bias * 10.0).round() as i32 + 40).clamp(0, BUCKETS as i32 - 1) as usize
}

fn thousandths(v: f32) -> i32 {
    (v.clamp(-1000.0, 1000.0) * 1000.0).round() as i32
}

/// A sampler description of the title's: its level bias and its secondary
/// bias (`crate::sampler::console`'s words 11 and 12).
pub(crate) fn note_sampler(bias: f32, second: f32) {
    if bias.is_finite() {
        SAMPLER_BIAS[bucket(bias)].fetch_add(1, Relaxed);
        SAMPLER_RANGE[0].fetch_min(thousandths(bias), Relaxed);
        SAMPLER_RANGE[1].fetch_max(thousandths(bias), Relaxed);
    }
    if second.is_finite() && second != 0.0 {
        SAMPLER_SECOND.fetch_add(1, Relaxed);
        SAMPLER_SECOND_RANGE[0].fetch_min(thousandths(second), Relaxed);
        SAMPLER_SECOND_RANGE[1].fetch_max(thousandths(second), Relaxed);
    }
}

/// The biases with the most descriptions, at most `most`: (bias, count).
fn top(counts: &[u32], most: usize) -> Vec<(f32, u32)> {
    let mut all: Vec<(f32, u32)> =
        counts.iter().enumerate().filter(|(_, c)| **c > 0).map(|(i, c)| ((i as f32 - 40.0) / 10.0, *c)).collect();
    all.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.total_cmp(&b.0)));
    all.truncate(most);
    all
}

/// The stretch between a swap chain of `chain` pixels and the window's
/// client area: `None` where a pixel of one is a pixel of the other.
pub(crate) fn shown_scale(chain: [u32; 2], client: [u32; 2]) -> Option<[f32; 2]> {
    if chain == client || chain.contains(&0) || client.contains(&0) {
        return None;
    }
    Some([0, 1].map(|i| client[i] as f32 / chain[i] as f32))
}

/// With the frame-rate line (about once a second): every tenth, the lines.
pub(crate) fn line() {
    static LINES: AtomicU32 = AtomicU32::new(0);
    if LINES.fetch_add(1, Relaxed) % 10 != 9 {
        return;
    }
    let (offsets, render, output) = {
        let mut j = JITTER.lock().unwrap_or_else(|e| e.into_inner());
        (std::mem::replace(&mut j.offsets, Offsets::NEW), j.render, j.output)
    };
    if offsets.count > 0 {
        let head = format!(
            "upscaler jitter, the title's dispatches of the last ten lines ({}x{} to {}x{}; FSR's sequence at this ratio has {} offsets): {}",
            render[0],
            render[1],
            output[0],
            output[1],
            phases(render[0], output[0]),
            offsets.text()
        );
        match offsets.verdict() {
            Some(Verdict::None) => tracing::warn!(
                "{head}. NO JITTER: the title renders every frame at the same sample positions, so DLSS or FSR has nothing to resolve detail from (stair-stepped edges, crawling textures). If DARNER_TITLE_QUALITY has taa=0, the title's TAA switch took its jitter with it: DARNER_KEEP_GAME_TAA=1 brings it back"
            ),
            Some(Verdict::Stuck) => tracing::warn!("{head}. One offset every frame: as good as no jitter"),
            Some(Verdict::Few) => tracing::warn!("{head}. Fewer offsets than a temporal upscaler is made for"),
            Some(Verdict::Moves) => tracing::info!("{head}. The jitter moves"),
            None => tracing::info!("{head}"),
        }
    }
    if projection_probe() {
        let projection = std::mem::replace(&mut *PROJECTION.lock().unwrap_or_else(|e| e.into_inner()), Offsets::NEW);
        let elsewhere = PROJECTION_ELSEWHERE.swap(0, Relaxed);
        let said = match (offsets.verdict(), projection.verdict()) {
            (Some(Verdict::Moves), Some(Verdict::None)) => {
                ". The dispatch names a jitter the scene is not rendered with: the upscaler is told of offsets that are not there"
            }
            (Some(Verdict::None), Some(Verdict::Moves | Verdict::Few)) => {
                ". The scene is rendered with a jitter the dispatch does not name: the upscaler takes it for motion"
            }
            _ => "",
        };
        tracing::info!(
            "upscaler jitter, the projection offset of the title's velocity pass in the last ten lines (DARNER_JITTER_PROBE=1): {}; {elsewhere} more at another viewport than the render size{said}",
            projection.text()
        );
    }
    let counts: Vec<u32> = SAMPLER_BIAS.iter().map(|c| c.swap(0, Relaxed)).collect();
    let made: u64 = counts.iter().map(|c| u64::from(*c)).sum();
    if made > 0 {
        let [least, most] = [0, 1].map(|i| SAMPLER_RANGE[i].swap(if i == 0 { i32::MAX } else { i32::MIN }, Relaxed) as f32 / 1000.0);
        let second = SAMPLER_SECOND.swap(0, Relaxed);
        let [second_least, second_most] =
            [0, 1].map(|i| SAMPLER_SECOND_RANGE[i].swap(if i == 0 { i32::MAX } else { i32::MIN }, Relaxed) as f32 / 1000.0);
        let by: Vec<String> = top(&counts, 6).iter().map(|(bias, count)| format!("{bias:.1} in {count}")).collect();
        let second = if second == 0 {
            "their secondary bias is 0 in all".to_owned()
        } else {
            format!("their secondary bias (not given to the host) is not 0 in {second}, {second_least:.3}..{second_most:.3}")
        };
        tracing::info!(
            "sampler descriptions the title made in the last ten lines: {made}; level bias {least:.3}..{most:.3}, by tenths: {}; {second}. The host sampler gets the level bias as it is (DARNER_TEX_TIMES=1 says the title's global bias)",
            by.join(", ")
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn halton(mut index: u32, base: u32) -> f32 {
        let (mut f, mut result) = (1.0f32, 0.0f32);
        while index > 0 {
            f /= base as f32;
            result += f * (index % base) as f32;
            index /= base;
        }
        result
    }

    #[test]
    fn a_still_projection_is_told_from_a_jittered_one() {
        let mut still = Offsets::NEW;
        let mut moving = Offsets::NEW;
        let mut stuck = Offsets::NEW;
        for i in 0..29 {
            still.add([-0.0, -0.0]);
            moving.add([halton(i % 18 + 1, 2) - 0.5, halton(i % 18 + 1, 3) - 0.5]);
            stuck.add([0.25, -0.125]);
        }
        // Too few dispatches say nothing.
        assert_eq!(still.verdict(), None);
        for i in 29..600 {
            still.add([-0.0, 0.0]);
            moving.add([halton(i % 18 + 1, 2) - 0.5, halton(i % 18 + 1, 3) - 0.5]);
            stuck.add([0.25, -0.125]);
        }
        assert_eq!(still.verdict(), Some(Verdict::None));
        assert_eq!((still.zero, still.count, still.distinct(), still.repeated), (600, 600, 1, 599));
        assert_eq!(moving.verdict(), Some(Verdict::Moves));
        assert_eq!(moving.distinct(), 18);
        assert_eq!(moving.repeated, 0);
        assert!(moving.x[0] >= -0.5 && moving.x[1] < 0.5 && moving.x[0] < -0.4 && moving.x[1] > 0.4);
        assert_eq!(stuck.verdict(), Some(Verdict::Stuck));
        assert_eq!(stuck.zero, 0);
        let mut two = Offsets::NEW;
        for i in 0..60 {
            two.add(if i % 2 == 0 { [0.25, 0.25] } else { [-0.25, -0.25] });
        }
        assert_eq!(two.verdict(), Some(Verdict::Few));
        // What is not a number is not counted.
        two.add([f32::NAN, 0.0]);
        assert_eq!(two.count, 60);
        assert!(still.text().contains("600 at (0, 0)"));
        assert_eq!(Offsets::NEW.text(), "none");
    }

    #[test]
    fn phases_are_fsrs() {
        // The run of 2026-12-07: 1267 to 1920 wide; and 1689 to 2560.
        assert_eq!(phases(1267, 1920), 18);
        assert_eq!(phases(1689, 2560), 18);
        assert_eq!(phases(1280, 2560), 32);
        assert_eq!(phases(1920, 1920), 8);
        assert_eq!(phases(0, 1920), 0);
    }

    #[test]
    fn sampler_biases_fall_into_tenths() {
        assert_eq!(bucket(0.0), 40);
        assert_eq!(bucket(-1.6), 24);
        assert_eq!(bucket(-1.5995), 24);
        assert_eq!(bucket(-0.6), 34);
        assert_eq!(bucket(-9.0), 0);
        assert_eq!(bucket(15.99), 80);
        let mut counts = [0u32; BUCKETS];
        counts[24] = 500;
        counts[40] = 20;
        counts[34] = 20;
        assert_eq!(top(&counts, 2), vec![(-1.6, 500), (-0.6, 20)]);
        assert_eq!(top(&counts, 6).len(), 3);
    }

    #[test]
    fn a_stretched_swap_chain_is_told() {
        assert_eq!(shown_scale([2560, 1440], [2560, 1440]), None);
        assert_eq!(shown_scale([1920, 1080], [0, 0]), None, "a minimised window");
        let s = shown_scale([1920, 1080], [2560, 1440]).unwrap();
        assert!((s[0] - 1.3333).abs() < 0.001 && (s[1] - 1.3333).abs() < 0.001);
        // The Series X window fitted to the work area of a 2560x1440 screen (2026-12-07).
        let s = shown_scale([2560, 1440], [2458, 1353]).unwrap();
        assert!(s[0] < 1.0 && s[1] < 1.0);
    }
}
