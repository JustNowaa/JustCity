//! The title's texture streaming, heard and steered at its own functions
//! (JustCity; the supported Series image only, each place checked first).
//!
//! 1. **Levels swapped in** (`DARNER_TEX_EVENTS=1`; off unless asked for: it
//!    made the texture pass late, see [`install`]). The title's
//!    `tex_mip_swap_in_levels(texinfo, entry)` runs on its stream tick when
//!    every read of a mip job's levels has completed: from then on the
//!    texture's memory holds them. The layer is told the memory
//!    (`darner_gpu::texevents::levels_arrived`), so a copy it uploaded
//!    earlier, from bytes that were still arriving, is made again.
//! 2. **The stream budget** (`DARNER_STREAM_BUDGET_MB=<MB>`; off unless
//!    asked for). The title's budget for streamed textures and geometry is
//!    a constant sized for the console's memory (6,236 MB as a Series X,
//!    3,977 MB as a Series S), with ten category budgets beside it. Asked
//!    for less, the pool's budget and the categories (in its ratio) are
//!    lowered right before the title's pager starts, and the title thins
//!    texture detail itself to fit: for a card whose memory fills. Only
//!    lower; too low and textures load and drop in turn.
//!
//! Where the functions and globals are, what their structures hold and the
//! budget's rule are after larp (GPL-3.0-or-later, a fork of VIctory):
//! `apps/larp/src/mips.rs`, `crates/larp-game/src/{mips,hooks}.rs`,
//! `crates/larp-gpu/src/pager.rs`. larp replaces these functions whole; here
//! they stand and are listened to.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};

use darner_loader::callhook::{self, Regs};

/// `tex_mip_swap_in_levels` 0x1443C4BF0: push rsi, rdi, rbp, rbx; movzx
/// eax, word [rcx+6].
const SWAP_IN: usize = 0x43C_4BF0;
const SWAP_IN_PROLOGUE: [u8; 8] = [0x56, 0x57, 0x55, 0x53, 0x0F, 0xB7, 0x41, 0x06];
/// `xmem_pager_init` 0x141E6C110: push r15, r14, r13, r12. Its one caller
/// has just set the budgets; no hand-out comes before it.
const PAGER_INIT: usize = 0x1E6_C110;
const PAGER_INIT_PROLOGUE: [u8; 8] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54];
/// `g_tex_mip_class_table` (56-byte classes) and `g_tex_mip_slots` (a
/// pointer to 16-byte slots).
const CLASSES: usize = 0x9C3_E1D0;
const SLOTS: usize = 0x9C3_E108;
/// `g_mem_stream_pool_budget` (u64) and `g_mem_stream_category_budgets`
/// (ten u64).
const BUDGET: usize = 0x9C3_E060;
const CATEGORIES: usize = 0x98D_26E0;

static BASE: AtomicUsize = AtomicUsize::new(0);
static ASKED: AtomicU64 = AtomicU64::new(0);
/// Swap-ins seen, and those of them told to the layer.
static SEEN: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// What the swap-in hook does: tells the layer the memory to make again
/// (`DARNER_TEX_EVENTS=1`), notes where a texture moved from (`DARNER_PRIOR_MOVED=1`).
/// And (`DARNER_LARP_MIPS=1`, `darner_gpu::texevents::larp_mips`) names the texture whose
/// levels arrived, for the slots waiting there.
static DOES: [std::sync::atomic::AtomicBool; 3] = [const { std::sync::atomic::AtomicBool::new(false) }; 3];

/// `tex_mip_residency_update_q(job)` 0x140122CE0: push r15, r14, r13, r12 (after larp's
/// `crates/larp-game/src/mips.rs`, which replaces it whole). The job's ring of 16-byte
/// entries: `[job+0x60]` the ring (`[ring]` the entries, `ring+0x10` its capacity),
/// `job+0x68` and `job+0x6C` where it is read from and written to; an entry's first qword
/// holds the levels the texture has (bits 0-2), those wanted (bits 61-63) and the texinfo.
const RESIDENCY: usize = 0x12_2CE0;
const RESIDENCY_PROLOGUE: [u8; 8] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54];
const TEXINFO: u64 = 0x1FFF_FFFF_FFFF_FFF8;

/// The measure of `DARNER_TEX_TIMES=1` (see [`install`]).
static TIMES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[derive(Default)]
struct Times {
    /// Texinfos whose job asked for more levels: the clock and the frame then.
    asked: std::collections::HashMap<usize, (u64, u64)>,
    /// From the asking to the swap-in, of those swapped in since the last line: ms, frames.
    waits: Vec<(u32, u32)>,
    /// Since the last line: askings, askings of a texinfo still waiting, swap-ins with no
    /// asking seen (drops, and what was asked before the measure).
    counts: [u64; 3],
    said_ms: u64,
    /// Since the start: how often each texinfo was asked more levels of.
    often: std::collections::HashMap<usize, u32>,
    /// Since the last line: entries that drop levels, jobs seen, jobs entered while the
    /// title's `g_mem_stream_starved` was set, and while its `g_mem_stream_pressure` was.
    more: [u64; 4],
}

/// `g_mem_stream_pool_used` (u64), `g_mem_stream_starved` (byte: a job's page budget
/// refused an entry this frame), `g_mem_stream_pressure` (byte: 1 while frames are
/// starved); after larp's `crates/larp-game/src/hooks.rs`.
const USED: usize = 0x98D_26D8;
const STARVED: usize = 0x98D_26D0;
const PRESSURE: usize = 0x98C_C2A6;
/// The streaming tick's viewport (f32 field of view, f32 aspect, u32 width), its four
/// scales (the projected scale at 3840x2160, the current viewport's, s = exp2(-mip bias)
/// and s squared) and the samplers' global mip bias the upscaler sets (f32); after larp.
const VIEW: usize = 0x712_8818;
const SCALES: usize = 0x712_8834;
const MIP_BIAS: usize = 0x75B_3120;

static TIMES_OF: std::sync::Mutex<Option<Times>> = std::sync::Mutex::new(None);

/// The middle, the 90th percentile and the most of `values` (sorted here).
fn spread(values: &mut [u32]) -> (u32, u32, u32) {
    if values.is_empty() {
        return (0, 0, 0);
    }
    values.sort_unstable();
    (values[values.len() / 2], values[values.len() * 9 / 10], values[values.len() - 1])
}

unsafe extern "C" fn residency_entered(regs: *mut Regs) {
    // SAFETY: the thunk's saved registers; rcx is the function's argument.
    heard_residency(unsafe { (*regs).rcx as usize });
}

/// The title's residency update of `job` is about to run (its entry's hook, or the function
/// in its place, `crate::larpmips`): clocked for `DARNER_TEX_TIMES`, nothing without it.
pub(crate) fn heard_residency(job: usize) {
    if !TIMES.load(Relaxed) {
        return;
    }
    if job < 0x1_0000 {
        return;
    }
    let (now, frame) = darner_gpu::texevents::clock();
    // SAFETY: the title's job, as its own function is about to read it (under its lock).
    unsafe {
        let (read_at, write_at) = (get::<u32>(job + 0x68), get::<u32>(job + 0x6C));
        let ring = get::<usize>(job + 0x60);
        if write_at == read_at || ring < 0x1_0000 {
            return;
        }
        let (capacity, entries) = (get::<u32>(ring + 0x10), get::<usize>(ring));
        if entries < 0x1_0000 || capacity == 0 || capacity > 1 << 20 || read_at >= capacity || write_at >= capacity {
            return;
        }
        let mut times = TIMES_OF.lock().unwrap_or_else(|e| e.into_inner());
        let times = times.get_or_insert_with(Times::default);
        let base = BASE.load(Relaxed);
        times.more[1] += 1;
        times.more[2] += u64::from(get::<u8>(base + STARVED) != 0);
        times.more[3] += u64::from(get::<u8>(base + PRESSURE) != 0);
        let mut i = read_at;
        while i != write_at {
            let levels = get::<u64>(entries + 16 * i as usize);
            if (levels >> 61) < (levels & 7) {
                times.more[0] += 1;
            }
            if (levels >> 61) > (levels & 7) && times.asked.len() < 200_000 {
                times.counts[0] += 1;
                if times.often.len() < 400_000 || times.often.contains_key(&((levels & TEXINFO) as usize)) {
                    *times.often.entry((levels & TEXINFO) as usize).or_insert(0) += 1;
                }
                if times.asked.insert((levels & TEXINFO) as usize, (now, frame)).is_some() {
                    times.counts[1] += 1;
                }
            }
            i += 1;
            if i == capacity {
                i = 0;
            }
        }
    }
}

/// The title swaps levels in for `texinfo`; `at`: the memory they arrived at, if any.
fn times_swapped(texinfo: usize, at: Option<usize>) {
    let (now, frame) = darner_gpu::texevents::clock();
    let mut times = TIMES_OF.lock().unwrap_or_else(|e| e.into_inner());
    let times = times.get_or_insert_with(Times::default);
    match times.asked.remove(&texinfo) {
        Some((ms, since)) => {
            times.waits.push((now.saturating_sub(ms) as u32, frame.saturating_sub(since) as u32));
            if let Some(at) = at {
                darner_gpu::texevents::swap_noted(at);
            }
        }
        None => times.counts[2] += 1,
    }
    if times.said_ms == 0 {
        times.said_ms = now;
    }
    if now.saturating_sub(times.said_ms) < 10_000 {
        return;
    }
    times.said_ms = now;
    let (layer, stale) = darner_gpu::texevents::layer_times_take(10_000);
    let waits = std::mem::take(&mut times.waits);
    let counts = std::mem::take(&mut times.counts);
    let waiting = times.asked.len();
    let (mut ms, mut frames): (Vec<u32>, Vec<u32>) = waits.iter().copied().unzip();
    let (mut layer_ms, mut layer_frames): (Vec<u32>, Vec<u32>) = layer.iter().copied().unzip();
    let (a, b, c) = (spread(&mut ms), spread(&mut frames), spread(&mut layer_ms));
    let d = spread(&mut layer_frames);
    let more = std::mem::take(&mut times.more);
    let base = BASE.load(Relaxed);
    // SAFETY: the title's counters in its mapped image; read only.
    let (used, budget) = unsafe { (get::<u64>(base + USED), get::<u64>(base + BUDGET)) };
    let (askings, twice, ten, most) = times.often.values().fold((0u64, 0u64, 0u64, 0u32), |(a, t, x, m), &n| {
        (a + u64::from(n), t + u64::from(n >= 2), x + u64::from(n >= 10), m.max(n))
    });
    tracing::info!(
        "texture times, the title's pool (DARNER_TEX_TIMES=1): {} MB used of a budget of {} MB; in the last 10 s {} jobs, {} entered while the title was starved of pages, {} while under pressure; {} entries dropped levels; since the start more levels were asked {} times of {} textures, {} of them twice or more, {} ten times or more, one at most {} times",
        used >> 20,
        budget >> 20,
        more[1],
        more[2],
        more[3],
        more[0],
        askings,
        times.often.len(),
        twice,
        ten,
        most
    );
    let (by_band, finer) = bands();
    if by_band.iter().any(|&n| n != 0) {
        tracing::info!(
            "texture times, the bands asked (DARNER_STREAM_WIDTH), since the start: {by_band:?} from the coarsest to the finest, {finer} of them finer than the title's own choice"
        );
    }
    // SAFETY: the title's globals in its mapped image; read only.
    let (view, width, scales, bias) = unsafe {
        (get::<[f32; 2]>(base + VIEW), get::<u32>(base + VIEW + 8), get::<[f32; 4]>(base + SCALES), get::<f32>(base + MIP_BIAS))
    };
    tracing::info!(
        "texture times, the title's stream scales (DARNER_TEX_TIMES=1): viewport {width} wide, aspect {:.3}, field of view {:.2}; projected scale {:.4} against {:.4} at 3840x2160 (the scan's distance scale {:.3}); the samplers' global mip bias {bias:.3}, so the bands' scale {:.3} (squared {:.3})",
        view[1],
        view[0],
        scales[1],
        scales[0],
        if scales[0] != 0.0 { scales[1] / scales[0] } else { 0.0 },
        scales[2],
        scales[3]
    );
    tracing::info!(
        "texture times (DARNER_TEX_TIMES=1), in the last 10 s: the title asked for more levels of {} textures ({} of them asked again while waiting; {} wait now); {} swapped in, from the asking {} ms in the middle, {} at the 90th percentile, {} at most ({}, {}, {} frames); {} swap-ins with no asking seen; the layer after the swap-in: {} uploads that read all of the texture's memory, {} ms in the middle, {} at the 90th percentile, {} at most ({}, {}, {} frames); {} swap-ins no such upload answered within 10 s",
        counts[0],
        counts[1],
        waiting,
        ms.len(),
        a.0,
        a.1,
        a.2,
        b.0,
        b.1,
        b.2,
        counts[2],
        layer_ms.len(),
        c.0,
        c.1,
        c.2,
        d.0,
        d.1,
        d.2,
        stale
    );
}

/// # Safety
/// `at` is readable for `T`.
unsafe fn get<T: Copy>(at: usize) -> T {
    unsafe { (at as *const T).read_unaligned() }
}

/// What a swap-in of `entry` for `texinfo` leaves whole in memory: the
/// address and the bytes, or none (a drop, an empty slot, a value that is
/// no address).
///
/// # Safety
/// `base` is the supported image, mapped; `texinfo` and `entry` are the
/// arguments of `tex_mip_swap_in_levels`.
unsafe fn arrived(base: usize, texinfo: usize, entry: usize) -> Option<(usize, usize, usize)> {
    if texinfo < 0x1_0000 || entry < 0x1_0000 {
        return None;
    }
    // SAFETY: the title's structures, as its own function is about to read them.
    unsafe {
        let slot = get::<usize>(base + SLOTS) + 16 * usize::from(get::<u16>(texinfo + 6));
        let texture = get::<usize>(slot);
        if texture == 0 {
            return None;
        }
        let levels = get::<u64>(entry);
        let (cur, w) = ((levels & 7) as u32, (levels >> 61) as u32);
        let class = base + CLASSES + 56 * (get::<u32>(texinfo) as usize & 0xFFF);
        let d1 = get::<u32>(class + 4);
        let n = (d1 >> 24) & 7;
        // The class's level entries; a count of `k` levels starts at `entries - k`.
        let entries = (d1 & 7) + u32::from(get::<u32>(class) >= 0x1000_0000);
        let pages = |k: u32| -> usize {
            let first = entries.wrapping_sub(k) as usize & 7;
            usize::from(get::<u16>(class + 32 + 2 * first)) << 12
        };
        let size = get::<u32>(class + 44) as usize;
        // The address the texture had, where the job's memory takes its place (else 0).
        let mut before = 0;
        let (at, bytes) = if cur != 0 && (n >= cur || n >= w) {
            // A whole set, or a switch to or from one: the job's memory
            // becomes the texture's.
            let bytes = if n >= w { pages(w) } else { size.saturating_sub(usize::from(get::<u16>(class + 48))) };
            before = get::<usize>(texture + 0x18);
            (get::<usize>(entry + 8), bytes)
        } else {
            // The first residency, or in place to in place: more levels in
            // the texture's own range. Fewer: nothing arrived.
            if w <= cur {
                return None;
            }
            (get::<usize>(texture + 0x18), size)
        };
        (at >= 0x1_0000 && bytes != 0 && bytes <= 1 << 30).then_some((at, bytes, before))
    }
}

unsafe extern "C" fn swap_in_entered(regs: *mut Regs) {
    // SAFETY: the thunk's saved registers; rcx and rdx are the function's arguments.
    let (texinfo, entry) = unsafe { ((*regs).rcx as usize, (*regs).rdx as usize) };
    heard_swap_in(texinfo, entry);
}

/// The title's swap-in of `entry`'s levels for `texinfo` is about to run (its entry's hook,
/// or the function in its place, `crate::larpmips`): what [`install`] turned on is told.
pub(crate) fn heard_swap_in(texinfo: usize, entry: usize) {
    let base = BASE.load(Relaxed);
    // (Not installed: there is no image to read. Never so from the hook.)
    if base == 0 {
        return;
    }
    let seen = SEEN[0].fetch_add(1, Relaxed) + 1;
    // SAFETY: installed for the supported image only.
    let arrived = unsafe { arrived(base, texinfo, entry) };
    if TIMES.load(Relaxed) {
        times_swapped(texinfo, arrived.map(|a| a.0));
    }
    if let Some((at, len, before)) = arrived {
        if DOES[1].load(Relaxed) {
            darner_gpu::texevents::moved(at, before);
        }
        if DOES[2].load(Relaxed) {
            darner_gpu::texevents::swapped_in(at);
        }
        if DOES[0].load(Relaxed) {
            SEEN[1].fetch_add(1, Relaxed);
            darner_gpu::texevents::levels_arrived(at, len);
        }
    }
    if DOES[0].load(Relaxed) && (seen.is_power_of_two() && seen >= 256 || seen % 20_000 == 0) {
        let [told, mb, views] = darner_gpu::texevents::told();
        tracing::info!(
            "texture events (DARNER_TEX_EVENTS=1), since the start: the title swapped levels in {seen} times; {told} of them named memory to make again, {mb} MB, and {views} other views of it"
        );
    }
}

unsafe extern "C" fn pager_init_entered(_regs: *mut Regs) {
    let asked = ASKED.swap(0, Relaxed) & !0xFFFF;
    let base = BASE.load(Relaxed);
    if asked == 0 || base == 0 {
        return;
    }
    // SAFETY: the title's budgets in its mapped image; its init thread is
    // entering the pager's init and nothing reads them before a hand-out.
    unsafe {
        let budget = (base + BUDGET) as *mut u64;
        let own = budget.read_volatile();
        if own == 0 || asked >= own {
            tracing::warn!(
                asked_mb = asked >> 20,
                title_mb = own >> 20,
                "stream budget: the one asked for (DARNER_STREAM_BUDGET_MB) is not below the title's, which stays"
            );
            return;
        }
        let mut was = Vec::new();
        let mut now = Vec::new();
        for i in 0..10 {
            let at = (base + CATEGORIES + 8 * i) as *mut u64;
            let old = at.read_volatile();
            let new = ((u128::from(old) * u128::from(asked) / u128::from(own)) as u64) & !0xFFFF;
            at.write_volatile(new);
            was.push(old >> 20);
            now.push(new >> 20);
        }
        budget.write_volatile(asked);
        tracing::info!(
            "stream budget: the title's pool budget lowered from {} MB to {} MB (DARNER_STREAM_BUDGET_MB), its category budgets from {was:?} MB to {now:?} MB",
            own >> 20,
            asked >> 20
        );
    }
}

/// Installs the hooks (see the module).
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub unsafe fn install(base: usize) {
    BASE.store(base, Relaxed);
    // Off unless asked for: on an RTX 4050 6 GB (2026-12-05) it made 299,000 slots due again
    // in a run where 71,000 were without it, and the texture pass served new textures 30
    // frames after they were due where it had been 0.9.
    // JustCity (`DARNER_PRIOR_MOVED=1`; off unless asked for: where the texture's address
    // lies in the title's structure is after larp's reading and not measured here): the
    // same hook only notes the address a texture moved from, and makes nothing due, for
    // `darner_gpu`'s prior levels.
    let events = std::env::var_os("DARNER_TEX_EVENTS").is_some_and(|v| v == "1");
    // JustCity (`DARNER_LARP_MIPS=1`): stage 1 of larp's mip streaming, which notes the
    // moves too.
    let larp = darner_gpu::texevents::larp_mips();
    let moves = larp || std::env::var_os("DARNER_PRIOR_MOVED").is_some_and(|v| v == "1");
    DOES[0].store(events, Relaxed);
    DOES[1].store(moves, Relaxed);
    DOES[2].store(larp, Relaxed);
    // JustCity (2026-12-07, `DARNER_TEX_TIMES=1`; off unless asked for): a measure only.
    // The title's asking for more levels of a texture (its residency update of a job) and
    // its swap-in of them are clocked, and the layer's first whole upload after the
    // swap-in: where a streamed level's time goes, the title's loop or the layer.
    // JustCity (`DARNER_LARP_MIPS=2`): the title's mip functions that name memory replaced
    // whole (`crate::larpmips`), all or none. Replaced, the two functions hooked below are
    // ours and say what the hooks said (`heard_residency`, `heard_swap_in`); refused (another
    // image), nothing was changed and the run goes on as stage 1.
    // SAFETY: the caller's promise; every entry is compared before the first is written.
    let replaced = darner_gpu::texevents::larp_mips_stage() == 2
        && match unsafe { crate::larpmips::install(base) } {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!("larp mips (DARNER_LARP_MIPS=2): the title's mip functions are not replaced ({e}); running as stage 1 (the same as DARNER_LARP_MIPS=1)");
                false
            }
        };
    let times = std::env::var_os("DARNER_TEX_TIMES").is_some_and(|v| v == "1");
    if times && replaced {
        TIMES.store(true, Relaxed);
        darner_gpu::texevents::times_on();
        tracing::info!("texture times (DARNER_TEX_TIMES=1): the title's asking for levels and its swap-in of them are clocked (in the functions that replace the title's)");
    } else if times {
        // SAFETY: the caller's promise; the prologue is compared first.
        match unsafe { callhook::hook_entry(base + RESIDENCY, &RESIDENCY_PROLOGUE, residency_entered) } {
            Ok(()) => {
                TIMES.store(true, Relaxed);
                darner_gpu::texevents::times_on();
                tracing::info!("texture times (DARNER_TEX_TIMES=1): the title's asking for levels and its swap-in of them are clocked");
            }
            Err(e) => tracing::warn!(error = %e, "texture times not installed: another title or build?"),
        }
    }
    let times = TIMES.load(Relaxed);
    // SAFETY: the caller's promise.
    unsafe { band_install(base) };
    if replaced {
        tracing::info!(
            "texture events: the swap-in of mip levels is the layer's own function (DARNER_LARP_MIPS=2); tells the layer their memory {events} (DARNER_TEX_EVENTS=1), notes where textures moved from {moves}"
        );
    } else if !events && !moves && !times {
        tracing::info!("texture events off (DARNER_TEX_EVENTS=1: on; DARNER_PRIOR_MOVED=1: moves noted only)");
    } else {
        // SAFETY: the caller's promise; the prologue is compared first.
        match unsafe { callhook::hook_entry(base + SWAP_IN, &SWAP_IN_PROLOGUE, swap_in_entered) } {
            Ok(()) => tracing::info!(
                "texture events: the title's swap-in of mip levels is heard; tells the layer their memory {events} (DARNER_TEX_EVENTS=1), notes where textures moved from {moves} (DARNER_PRIOR_MOVED=1)"
            ),
            Err(e) => tracing::warn!(error = %e, "texture events not installed: another title or build?"),
        }
    }
    let asked = std::env::var("DARNER_STREAM_BUDGET_MB").ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(0);
    if asked != 0 {
        ASKED.store(asked << 20, Relaxed);
        // SAFETY: as above.
        if let Err(e) = unsafe { callhook::hook_entry(base + PAGER_INIT, &PAGER_INIT_PROLOGUE, pager_init_entered) } {
            tracing::warn!(error = %e, "stream budget not lowered: another title or build?");
        }
    }
}

/// `tex_stream_band_from_thresholds(d2, thresholds, n, scale) -> band` 0x144F50520: test
/// r8d, r8d; jz (after larp's `crates/larp-game/src/hooks.rs` and `apps/larp/src/hooks.rs`,
/// GPL-3.0-or-later, which replaces it to lower texture detail).
const BAND: usize = 0x4F5_0520;
const BAND_PROLOGUE: [u8; 5] = [0x45, 0x85, 0xC0, 0x74, 0x2C];
/// The factor on the squared distance (`f32` bits), and bands asked since the start by band.
static BAND_FACTOR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static BANDS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// Those of them the factor made finer.
static BANDS_FINER: AtomicU64 = AtomicU64::new(0);

/// In place of the title's band choice (JustCity, `DARNER_STREAM_WIDTH`). The title asks
/// for a streamed texture's levels by band, one mip level a band, 3 the finest, from its
/// squared distance times a scale against thresholds four times apart; the scale holds the
/// viewport's projected size, so a title that renders 1267 wide for an upscaler asks for the
/// levels of a 1267-wide picture. Here the squared distance is first multiplied by
/// (render width / the width asked for) squared: the levels of a picture that wide.
extern "system" fn band(d2: f32, thresholds: *const f32, n: u32, scale: f32) -> u32 {
    let of = |x: f32| -> u32 {
        let i = if n == 0 {
            0
        } else {
            // SAFETY: the title's `n` thresholds, as the function replaced reads them.
            let thresholds = unsafe { std::slice::from_raw_parts(thresholds, n as usize) };
            thresholds.iter().position(|&t| t > x).unwrap_or(n as usize)
        };
        3u32.saturating_sub(i as u32)
    };
    let own = of(d2 * scale);
    let asked = of(d2 * scale * f32::from_bits(BAND_FACTOR.load(Relaxed)));
    BANDS[asked.min(3) as usize].fetch_add(1, Relaxed);
    if asked > own {
        BANDS_FINER.fetch_add(1, Relaxed);
    }
    asked
}

/// Bands asked since the start (coarsest to finest) and how many the factor made finer.
pub fn bands() -> ([u64; 4], u64) {
    (std::array::from_fn(|i| BANDS[i].load(Relaxed)), BANDS_FINER.load(Relaxed))
}

/// `DARNER_STREAM_WIDTH=<render width>:<width to stream for>` (off unless asked for; a
/// trial of 2026-12-07): replaces the title's band choice with [`band`].
///
/// # Safety
/// As [`install`].
unsafe fn band_install(base: usize) {
    let Ok(asked) = std::env::var("DARNER_STREAM_WIDTH") else {
        return;
    };
    let widths: Vec<f32> = asked.split(':').filter_map(|w| w.trim().parse().ok()).collect();
    let [render, wide] = widths[..] else {
        tracing::warn!(%asked, "stream width: not <render width>:<width to stream for>; the title's bands stand");
        return;
    };
    if !(render >= 320.0 && wide >= render && wide <= 7680.0) {
        tracing::warn!(%asked, "stream width: the width to stream for must be the render width or more, up to 7680; the title's bands stand");
        return;
    }
    let factor = (render / wide) * (render / wide);
    BAND_FACTOR.store(factor.to_bits(), Relaxed);
    // SAFETY: the caller's promise; the prologue is compared first.
    match unsafe { callhook::replace_entries(&[(base + BAND, &BAND_PROLOGUE[..], band as *const () as usize)]) } {
        Ok(()) => tracing::info!(
            "stream width (DARNER_STREAM_WIDTH={asked}): the title's band choice of streamed textures is replaced; squared distances times {factor:.3}, the levels of a picture {wide} wide where the title renders {render} wide"
        ),
        Err((_, e)) => tracing::warn!(error = %e, "stream width: the title's band choice not replaced: another title or build?"),
    }
}
