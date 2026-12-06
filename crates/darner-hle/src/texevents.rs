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
    let base = BASE.load(Relaxed);
    // SAFETY: the thunk's saved registers; rcx and rdx are the function's arguments.
    let (texinfo, entry) = unsafe { ((*regs).rcx as usize, (*regs).rdx as usize) };
    let seen = SEEN[0].fetch_add(1, Relaxed) + 1;
    // SAFETY: installed for the supported image only.
    if let Some((at, len, before)) = unsafe { arrived(base, texinfo, entry) } {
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
    if !events && !moves {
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
