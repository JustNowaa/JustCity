//! The title's own texture events, told to the layer (JustCity).
//!
//! The layer learns that a placed texture's bytes changed from what the
//! runtime sees: a mapping made or taken away, a write through the kernel
//! (`crate::watch::writing`, `stream_written`), a descriptor written. A
//! texture uploaded between two of those holds what the memory held then,
//! and nothing says so afterwards (`crate::draw`: "changed after its upload
//! with nothing to tell of it", found by the pass that looks again every so
//! many frames).
//!
//! The title itself knows the moment: its mip streaming swaps a job's
//! levels in (`tex_mip_swap_in_levels`) when every read of them has
//! completed. `darner_hle::texevents` hooks that function and names the
//! memory here; the textures placed there are due again from the next
//! frame, as after a mapping. The event's place in the title and the
//! layout of its structures are after larp (GPL-3.0-or-later), a fork of
//! VIctory that replaces the title's mip functions whole.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Events told, their bytes, and the other views of their pages told too.
static TOLD: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The title says the levels in `[at, at + len)` of its memory are whole
/// now. Every title view of those pages is told of, since a placed view may
/// name another than the one the title's texture holds
/// (`crate::watch::stream_written`). Locks the invalidation queue once and
/// calls nothing of the title's: any thread, the title's locks held.
pub fn levels_arrived(at: usize, len: usize) {
    if len == 0 {
        return;
    }
    let page = crate::watch::PAGE;
    let end = at.saturating_add(len);
    let mut spans = vec![(at, len)];
    for block in at / page..end.div_ceil(page) {
        let start = block * page;
        let offset = at.saturating_sub(start);
        let bytes = (end - start).min(page) - offset;
        for other in crate::inplace::pages_of(start) {
            if other != start {
                spans.push((other + offset, bytes));
            }
        }
    }
    TOLD[0].fetch_add(1, Relaxed);
    TOLD[1].fetch_add(len as u64, Relaxed);
    TOLD[2].fetch_add(spans.len() as u64 - 1, Relaxed);
    crate::descriptor::host::remapped_ranges(spans);
}

/// Where textures moved (`moved`): slots of (the new address, the address before), found by
/// the new address's hash. A slot written over is a move forgotten.
const MOVES: usize = 1 << 14;
static MOVED: [[AtomicU64; 2]; MOVES] = [const { [const { AtomicU64::new(0) }; 2] }; MOVES];
static MOVES_NOTED: AtomicU64 = AtomicU64::new(0);

fn move_slot(new: u64) -> usize {
    ((new >> 12).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 50) as usize & (MOVES - 1)
}

/// The title's streaming gives a texture the memory at `new` in place of that at `old`
/// (a whole set of levels swapped in). Only noted: nothing is made due
/// (`DARNER_PRIOR_MOVED=1`, `darner_hle::texevents`). Two stores, no lock, nothing of the
/// title's called: any thread.
pub fn moved(new: usize, old: usize) {
    if new == old || new < 0x1_0000 || old < 0x1_0000 {
        return;
    }
    let slot = &MOVED[move_slot(new as u64)];
    slot[0].store(0, Relaxed);
    slot[1].store(old as u64, Relaxed);
    slot[0].store(new as u64, Relaxed);
    MOVES_NOTED.fetch_add(1, Relaxed);
}

/// The address the texture now at `new` had before, if its move is still noted. (Read
/// beside a writer it may name another texture's old address: the asker checks what it
/// finds there against the texture's shape, `crate::resource::prior_copy`.)
pub(crate) fn moved_from(new: u64) -> Option<u64> {
    let slot = &MOVED[move_slot(new)];
    (new != 0 && slot[0].load(Relaxed) == new).then(|| slot[1].load(Relaxed)).filter(|&old| old != 0)
}

/// Moves noted since the start.
pub(crate) fn moves() -> u64 {
    MOVES_NOTED.load(Relaxed)
}

/// JustCity: how often each texture picked by index was uploaded (`DARNER_UPLOAD_COUNTS=0`:
/// not counted). 170,000 uploads stood against some 21,000 textures on the card in one run
/// (RTX 4050, 2026-12-05): whether the same textures are uploaded over and over, and how
/// many bytes that is, is what this says. A count only; a resource the title released and
/// another made at its place count as one.
pub(crate) fn uploaded(resource: usize, bytes: u64) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| std::env::var_os("DARNER_UPLOAD_COUNTS").is_none_or(|v| v != "0")) {
        return;
    }
    static TIMES: std::sync::Mutex<Option<std::collections::HashMap<usize, u32>>> = std::sync::Mutex::new(None);
    // Uploads, those of a texture uploaded before, their bytes, the most of one texture.
    static SUMS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
    let (times, distinct) = {
        let mut map = TIMES.lock().unwrap_or_else(|e| e.into_inner());
        let map = map.get_or_insert_with(Default::default);
        if map.len() >= 400_000 && !map.contains_key(&resource) {
            return;
        }
        let n = map.entry(resource).or_insert(0);
        *n += 1;
        (*n, map.len())
    };
    let all = SUMS[0].fetch_add(1, Relaxed) + 1;
    if times > 1 {
        SUMS[1].fetch_add(1, Relaxed);
        SUMS[2].fetch_add(bytes, Relaxed);
        SUMS[3].fetch_max(u64::from(times), Relaxed);
    }
    if all.is_multiple_of(20_000) {
        tracing::info!(
            "upload counts (DARNER_UPLOAD_COUNTS), since the start: {all} uploads of textures picked by index, of {distinct} textures; {} of them of a texture uploaded before ({} MB), one texture at most {} times",
            SUMS[1].load(Relaxed),
            SUMS[2].load(Relaxed) >> 20,
            SUMS[3].load(Relaxed)
        );
    }
}

/// JustCity, stage 1 of larp's mip streaming here (`DARNER_LARP_MIPS=1`; off unless asked
/// for). larp (GPL-3.0-or-later, `apps/larp/src/mips.rs`, `crates/larp-gpu/src/mips.rs`,
/// `texevents.rs`) replaces the title's mip functions whole: a texture's levels live under
/// a handle on the card, are uploaded the moment their reads end, and a slot shows the
/// levels it had until the new ones are there; nothing is looked for. Here the title's
/// functions stand and its swap-in of levels (`darner_hle::texevents`) is heard: the
/// address a texture moved from is noted ([`moved`], so its old copy stands in), and the
/// slots waiting at the address the levels arrived at are looked at by the next texture
/// pass rather than when their wait is over ([`swapped_in`]).
pub fn larp_mips() -> bool {
    larp_mips_stage() != 0
}

/// The stage of larp's mip streaming asked for (`DARNER_LARP_MIPS`): 0 none, 1 the title's
/// swap-in heard ([`larp_mips`]), 2 that and the title's mip functions that name memory
/// replaced whole (`darner_hle::larpmips`), their ranges the layer's and those given back
/// kept (`crate::larpmips`). Of the 111 names larp's four mip modules use of its GPU crate,
/// 85 have no counterpart in this one (its card memory layer `cardmem`/`hostmem`/`texheap`,
/// `texlevels`, `streamed`, `slotfree`, and the placed-texture and view-making functions of
/// its `resource` and `descriptor`); it stands on another resource model. So stage 2 here is
/// larp's replacement of the functions with this crate's placed textures under it, not
/// larp's handles on the card (`crate::larpmips` says what differs). An image whose
/// functions are not the ones named runs as stage 1 and says so (`darner_hle::texevents`).
pub fn larp_mips_stage() -> u8 {
    static STAGE: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *STAGE.get_or_init(|| {
        let stage = match std::env::var("DARNER_LARP_MIPS").ok().as_deref().map(str::trim) {
            Some("1") => 1,
            Some("2") => 2,
            _ => 0,
        };
        if stage != 0 {
            tracing::info!(
                "larp mips, stage 1 (DARNER_LARP_MIPS=1; of stage 2 too): the title's swap-in of levels names the texture; slots waiting there are looked at at once, and a moved texture's old copy stands in"
            );
        }
        stage
    })
}

/// The title swapped levels in for the texture whose memory starts at `at` (every read of
/// them has ended): the slots that wait for a texture at exactly that address are due at
/// the next texture pass. Slots whose texture was served whole are left as they are (a
/// texture given more levels gets a new description and with it a descriptor write, which
/// makes it due by itself; making every slot there due again was what `DARNER_TEX_EVENTS`
/// did, 299,000 slots where 71,000 had been). One short lock, nothing of the title's
/// called: any thread, the title's locks held.
pub fn swapped_in(at: usize) {
    if at >= 0x1_0000 {
        crate::descriptor::host::arrived(at as u64);
    }
}

/// JustCity (2026-12-07, `DARNER_TEX_TIMES=1`; off unless asked for): the layer's half of
/// the time a streamed texture's new levels take. `darner_hle::texevents` clocks the title's
/// half (from its asking for more levels to its swap-in of them); here the swap-in is noted
/// by the address the levels arrived at ([`swap_noted`]) and the first upload after it that
/// read all of that texture's memory ends the wait ([`filled`]). A measure only.
static TIMES_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Swap-ins waiting for their upload: the address, the clock and the frame then.
static SWAPS: std::sync::Mutex<Option<std::collections::HashMap<u64, (u64, u64)>>> = std::sync::Mutex::new(None);
/// Waits ended since the last [`layer_times_take`]: milliseconds and frames each.
static WAITS: std::sync::Mutex<Vec<(u32, u32)>> = std::sync::Mutex::new(Vec::new());

/// The layer's clock and frame count, for the title's half of the measure.
pub fn clock() -> (u64, u64) {
    (crate::host::now_ms(), crate::frame::current())
}

/// Turns the measure on (before any title thread runs).
pub fn times_on() {
    TIMES_ON.store(true, Relaxed);
}

/// The title swapped levels in for the texture whose memory starts at `at`. One short lock,
/// nothing of the title's called: any thread, the title's locks held.
pub fn swap_noted(at: usize) {
    if !TIMES_ON.load(Relaxed) || at < 0x1_0000 {
        return;
    }
    let mut swaps = SWAPS.lock().unwrap_or_else(|e| e.into_inner());
    let swaps = swaps.get_or_insert_with(Default::default);
    if swaps.len() < 200_000 {
        swaps.insert(at as u64, clock());
    }
}

/// An upload read all of the placed texture's memory at `start`.
pub(crate) fn filled(start: u64) {
    if !TIMES_ON.load(Relaxed) {
        return;
    }
    let noted = SWAPS.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|s| s.remove(&start));
    if let Some((ms, frame)) = noted {
        let (now, at) = clock();
        let mut waits = WAITS.lock().unwrap_or_else(|e| e.into_inner());
        if waits.len() < 400_000 {
            waits.push((now.saturating_sub(ms) as u32, at.saturating_sub(frame) as u32));
        }
    }
}

/// The waits ended since the last call (milliseconds, frames), and the swap-ins older than
/// `stale_ms` no upload has answered, which are forgotten here.
pub fn layer_times_take(stale_ms: u64) -> (Vec<(u32, u32)>, usize) {
    let waits = std::mem::take(&mut *WAITS.lock().unwrap_or_else(|e| e.into_inner()));
    let now = crate::host::now_ms();
    let mut stale = 0;
    if let Some(swaps) = SWAPS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        swaps.retain(|_, (ms, _)| {
            let keep = now.saturating_sub(*ms) < stale_ms;
            stale += usize::from(!keep);
            keep
        });
    }
    (waits, stale)
}

/// Events told since the start: how many, their MB, and the other views
/// told with them.
pub fn told() -> [u64; 3] {
    [TOLD[0].load(Relaxed), TOLD[1].load(Relaxed) >> 20, TOLD[2].load(Relaxed)]
}
