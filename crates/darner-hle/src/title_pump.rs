//! Code of ours at the start of the title's texture level pump
//! (`darner_loader::stream_pump`): looks at the title's ring of read batches
//! before the pump issues job lists, and once a frame on the main thread.
//!
//! Ported for JustCity from ReVIctory (https://github.com/ReTerryDavis/ReVIctory,
//! GPL-3.0-or-later, commit a6b5a99 of 2026-12-05),
//! `crates/victory-hle/src/title_pump.rs`: the poll, the wait for the ring's
//! lock and the main thread's poll. Its counts of why a list waits
//! (`VICTORY_TITLE_PUMP_WHY`, diagnostics builds) are not here.
//!
//! Why (ReVIctory's measurement of 2026-11-28): with the retire alone the
//! title's streaming queue stalled for minutes, 33 to 53 of its 64 job lists
//! waiting, the workers idle. What told the stalled 5 s windows apart was how
//! long a batch that was done went unseen: 243 ms in the middle against 36
//! to 54. The title's own retire at the pump's start does not look when no
//! list is issued, or when another thread has the ring's lock at that moment
//! (it tries once; the ring's third user holds it 3 to 4 ms in the middle
//! while it applies page mappings).
//!
//! - `DARNER_TITLE_PUMP_POLL` (on unless `0`, as ReVIctory's launcher sets
//!   it): the ring is polled under its lock before the retire, whether a list
//!   is issued or not.
//! - `DARNER_TITLE_PUMP_WAIT_US=n` (1500, as ReVIctory's launcher; at most
//!   5,000; `0`: none): if another thread has the lock and the first list is
//!   due, the lock is tried for up to `n` microseconds. The render thread
//!   waits that long at worst a frame.
//! - `DARNER_TITLE_POLL_MID` (on unless `0`): the ring is also polled once a
//!   frame on the main thread, when the title makes its job list.
//!
//! What is called (game_scarlett_master.exe 1.0.2.1, image offsets; the
//! functions' first bytes are compared by `darner_loader::stream_pump` before
//! anything is patched, the globals' instructions here, [`SITES`]): the
//! ring's scope begin (+0x54df0; with no request slots and not blocking it
//! only tries the lock) and end (+0x50498a0), its poll (+0x65c0), the retire
//! (+0x121f20). Everything runs where the title runs the same: the pump's
//! lock is held, and the ring's is taken after it, as the pump does.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

// Functions.
const SCOPE_BEGIN: usize = 0x5_4df0;
const RING_POLL: usize = 0x65c0;
const SCOPE_END: usize = 0x504_98a0;
const RETIRE: usize = 0x12_1f20;

// Globals: the ring's oldest batch's index (ffh: none in flight), how many
// batches were retired, the first waiting job list, the title's frame.
const RING_OLDEST: usize = 0x9c3_e0be;
const RING_RETIRED: usize = 0x9c3_e0a0;
const LISTS_WAITING: usize = 0x9c3_d808;
const FRAME: usize = 0xa94_37ac;
/// The frame a job list is due at.
const LIST_DUE: usize = 0x88;

const MOST_WAIT_US: u64 = 5_000;

/// An instruction that addresses a global RIP-relative: its offset in the
/// image, its bytes, where its displacement lies in them, and the global's
/// offset it names.
struct Site {
    at: usize,
    bytes: &'static [u8],
    disp: usize,
    global: usize,
}

impl Site {
    fn target(&self) -> Option<usize> {
        let disp = i32::from_le_bytes(self.bytes.get(self.disp..self.disp + 4)?.try_into().ok()?);
        usize::try_from((self.at + self.bytes.len()) as i64 + i64::from(disp)).ok()
    }
}

const SITES: [Site; 4] = [
    // +0x65c0 (the ring's poll): mov al, [oldest] ... mov rax, [retired].
    Site { at: 0x65c4, bytes: &[0x8a, 0x05, 0xf4, 0x7a, 0xc3, 0x09], disp: 2, global: RING_OLDEST },
    Site { at: 0x65f4, bytes: &[0x48, 0x8b, 0x05, 0xa5, 0x7a, 0xc3, 0x09], disp: 3, global: RING_RETIRED },
    // +0x4fd22d0 (the issuing), its end: or rax, [waiting]; its frame test:
    // mov ecx, [frame].
    Site { at: 0x4fd_25b1, bytes: &[0x48, 0x0b, 0x05, 0x50, 0xb2, 0xc6, 0x04], disp: 3, global: LISTS_WAITING },
    Site { at: 0x4fd_2321, bytes: &[0x8b, 0x0d, 0x85, 0x14, 0x97, 0x05], disp: 2, global: FRAME },
];

/// Whether every site's bytes are the title's (the first that is not, if one).
///
/// # Safety
/// The title's image is mapped at `base`, past the sites.
unsafe fn verify(base: usize) -> Result<(), usize> {
    for site in &SITES {
        // SAFETY: as the caller says.
        let there = unsafe { std::slice::from_raw_parts((base + site.at) as *const u8, site.bytes.len()) };
        if there != site.bytes || site.target() != Some(site.global) {
            return Err(site.at);
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Switches {
    poll: bool,
    wait_us: u64,
    mid: bool,
    why: bool,
    retire: bool,
}

fn switches() -> Switches {
    static SWITCHES: OnceLock<Switches> = OnceLock::new();
    *SWITCHES.get_or_init(|| {
        let var = |name: &str| std::env::var(name).ok().map(|v| v.trim().to_owned());
        let on = |name: &str| var(name).is_none_or(|v| v != "0");
        Switches {
            poll: on("DARNER_TITLE_PUMP_POLL"),
            wait_us: var("DARNER_TITLE_PUMP_WAIT_US").and_then(|v| v.parse().ok()).unwrap_or(1500).min(MOST_WAIT_US),
            mid: on("DARNER_TITLE_POLL_MID"),
            why: on("DARNER_TITLE_PUMP_WHY"),
            retire: darner_loader::stream_pump::retire_asked(),
        }
    })
}

/// Whether the globals were found where they are expected ([`verify`]).
static KNOWN: AtomicBool = AtomicBool::new(false);

/// What is to be patched into the title at `base`; nothing with the switches
/// off, or where the globals' instructions are not the ones expected (the
/// retire alone is then left to `darner_loader::stream_pump`).
///
/// # Safety
/// The title's image is mapped at `base` and nothing of it runs yet.
pub unsafe fn asked(base: usize) -> darner_loader::stream_pump::Asked {
    let s = switches();
    if !(s.poll || s.mid) {
        return darner_loader::stream_pump::Asked::default();
    }
    // SAFETY: as the caller says.
    if let Err(at) = unsafe { verify(base) } {
        let site = format_args!("{at:#x}");
        tracing::warn!(%site, "texture streaming: the batch ring is not polled by code of ours (DARNER_TITLE_PUMP_POLL, DARNER_TITLE_POLL_MID), the title's bytes at title+site are not the ones expected (another build?)");
        return darner_loader::stream_pump::Asked::default();
    }
    KNOWN.store(true, Relaxed);
    // SAFETY: as the caller says.
    let why = s.why && s.poll && unsafe { WHY_SITES.iter().all(|site| {
        let there = std::slice::from_raw_parts((base + site.at) as *const u8, site.bytes.len());
        there == site.bytes && site.target() == Some(site.global)
    }) };
    WHY_KNOWN.store(why, Relaxed);
    darner_loader::stream_pump::Asked {
        issued: why.then_some(issued_point as extern "system" fn()),
        pump: s.poll.then_some(pump_point as extern "system" fn()),
        maker: s.mid.then_some(maker_point as extern "system" fn()),
    }
}

/// # Safety
/// The bytes are mapped.
unsafe fn u64_at(at: usize) -> u64 {
    // SAFETY: as the caller says.
    unsafe { (at as *const u64).read_volatile() }
}
/// # Safety
/// As [`u64_at`].
unsafe fn u32_at(at: usize) -> u32 {
    // SAFETY: as the caller says.
    unsafe { (at as *const u32).read_volatile() }
}
/// # Safety
/// As [`u64_at`].
unsafe fn u8_at(at: usize) -> u8 {
    // SAFETY: as the caller says.
    unsafe { (at as *const u8).read_volatile() }
}

static PASSES: AtomicU64 = AtomicU64::new(0);
/// The ring's lock: got at the first try, after a wait, not at all; the
/// waits' microseconds, the longest.
static LOCK: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
/// Batches our poll found done in the pump; in the list maker; the maker's
/// tries that found the lock taken.
static POLLED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

type Scope = [u32; 4];
type ScopeBegin = unsafe extern "system" fn(*mut Scope, u32, u64, u32, u32) -> usize;

/// The ring's scope, no slots asked: its lock, tried once.
///
/// # Safety
/// On a thread of the title's; the functions' bytes were compared.
unsafe fn try_lock(base: usize, scope: &mut Scope) -> bool {
    // SAFETY: as the caller says.
    unsafe {
        let begin: ScopeBegin = std::mem::transmute(base + SCOPE_BEGIN);
        begin(scope, 0, 0, 0, 0);
    }
    scope[1] & 0xff == 1
}

/// # Safety
/// As [`try_lock`], which gave `scope` the lock.
unsafe fn unlock(base: usize, scope: &mut Scope) {
    // SAFETY: as the caller says.
    unsafe {
        let end: unsafe extern "system" fn(*mut Scope) = std::mem::transmute(base + SCOPE_END);
        end(scope);
    }
}

/// How many batches the title's poll of the ring found done.
///
/// # Safety
/// The ring's lock is held by this thread.
unsafe fn poll(base: usize) -> u64 {
    // SAFETY: as the caller says.
    unsafe {
        let before = u64_at(base + RING_RETIRED);
        let poll: unsafe extern "system" fn() -> u64 = std::mem::transmute(base + RING_POLL);
        poll().wrapping_sub(before)
    }
}

// ---- Why the first waiting list is not issued (`DARNER_TITLE_PUMP_WHY`, on unless `0`).
//
// Ported for JustCity from ReVIctory's `VICTORY_TITLE_PUMP_WHY` (GPL-3.0-or-later, commit
// a6b5a99, `crates/victory-hle/src/title_pump.rs`: `Why`, `why`, `tested`, `marked_by`,
// `issued_of`, the reasons and what ends a pass). Not here: who holds the ring's lock and
// in which call (its watcher thread). It only reads: the title's busy test (+0x4fd26e0)
// and first-level address (+0x4fd2940) are the ones the pump calls itself for each list,
// their first bytes compared by the loader (`stream_pump::CALLED`); ReVIctory calls them
// the same way.

const NOT_BUSY: usize = 0x4fd_26e0;
const FIRST_LEVEL: usize = 0x4fd_2940;
const RING_BATCHES: usize = 0x9c3_e088;
const RING_FILLING: usize = 0x9c3_e090;
const RING_SEQS: usize = 0x9c3_e098;
const RING_BATCH_BYTES: usize = 0x9c3_e070;
const RING_SUBMITTED: usize = 0x9c3_e078;
const RING_RESERVED: usize = 0x78f_6970;
const RING_SLOTS: usize = 0x78f_6968;
const RING_FILLED: usize = 0x9c3_e0b0;
const RING_OPS: usize = 0x9c3_e0b4;
const RING_BATCH_SLOTS: usize = 0x9c3_e0b8;
const RING_CAPACITY: usize = 0x9c3_e0bf;
const RING_IN_FLIGHT: usize = 0x9c3_e0c0;
const RING_FREE: usize = 0x9c3_e0c1;
const TEXTURES: usize = 0x9c3_e108;
const CLASSES: usize = 0x9c3_e1d0;
const POOL_CPU: usize = 0x9e1_dac0;
const POOL_BYTES: usize = 0x9e1_dac8;
const POOL_GPU: usize = 0x9e1_dad0;
const LISTS_ISSUED: usize = 0x9c3_d818;
const LISTS: usize = 64;
const LIST_SEQ: usize = 0x58;
const LIST_ENTRIES: usize = 0x60;
const LIST_FIRST: usize = 0x68;
const LIST_END: usize = 0x6c;
const LIST_SLOTS: usize = 0x8c;
const BATCH_STATUS: usize = 0x30;
const BATCH_REQUESTS: usize = 0x64;
const BATCH_RANGES: usize = 0x6c;
const BATCH_PAGES: usize = 0x70;

/// The instructions that name the globals the reasons read (ReVIctory's, of its
/// `title_pump` and `title_stream`); the others lie between them in the same block.
const WHY_SITES: [Site; 9] = [
    Site { at: 0x65ce, bytes: &[0x48, 0x8b, 0x0d, 0xb3, 0x7a, 0xc3, 0x09], disp: 3, global: RING_BATCHES },
    Site { at: 0x4fd_26ff, bytes: &[0x48, 0x8d, 0x1d, 0xca, 0xba, 0xc6, 0x04], disp: 3, global: CLASSES },
    Site { at: 0x4fd_2750, bytes: &[0x48, 0x8b, 0x05, 0xb1, 0xb9, 0xc6, 0x04], disp: 3, global: TEXTURES },
    Site { at: 0x4fd_287c, bytes: &[0x48, 0x8b, 0x05, 0x3d, 0xb2, 0xe4, 0x04], disp: 3, global: POOL_CPU },
    Site { at: 0x4fd_2883, bytes: &[0x48, 0x8b, 0x0d, 0x3e, 0xb2, 0xe4, 0x04], disp: 3, global: POOL_BYTES },
    Site { at: 0x4f2_a45d, bytes: &[0x48, 0x8b, 0x05, 0x14, 0x3c, 0xd1, 0x04], disp: 3, global: RING_SUBMITTED },
    Site { at: 0x4f2_a476, bytes: &[0x48, 0x8b, 0x15, 0xf3, 0xc4, 0x9c, 0x02], disp: 3, global: RING_RESERVED },
    Site { at: 0x4f2_a48c, bytes: &[0xf0, 0x01, 0x3d, 0xd5, 0xc4, 0x9c, 0x02], disp: 3, global: RING_SLOTS },
    Site { at: 0x4fd_25aa, bytes: &[0x48, 0x8b, 0x05, 0x67, 0xb2, 0xc6, 0x04], disp: 3, global: LISTS_ISSUED },
];

/// Whether the reasons' globals were found where expected.
static WHY_KNOWN: AtomicBool = AtomicBool::new(false);

/// # Safety
/// As [`u64_at`].
unsafe fn u16_at(at: usize) -> u16 {
    // SAFETY: as the caller says.
    unsafe { (at as *const u16).read_volatile() }
}

/// What a batch that keeps the first list's page busy is at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Holder {
    /// Its reads run.
    Running,
    /// Done, not seen, and an older batch in the ring still runs (the ring is looked at
    /// oldest first).
    Behind,
    /// Done, all older ones too: nobody has looked since.
    Unseen,
}

/// Why the first waiting list is not issued at this pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Why {
    Nothing,
    NotDue,
    /// Nothing is in its way.
    Free,
    /// A page of an entry's texture is marked by a batch: whether an issued texture
    /// list's, what it is at.
    Busy { texture: bool, holder: Holder },
    /// The title says busy and no batch in flight has the page.
    BusyUnknown,
    /// The ring has not the request slots, or the bytes, for it.
    Slots { wants: u32, left: u32 },
    Bytes,
}

/// The pages (64 KiB, from the pool's start) the title tests for a job entry that lowers
/// a texture's level (+0x4fd26e0): one range a slice.
///
/// # Safety
/// `entry` is one of a waiting list, under the pump's lock.
unsafe fn tested(base: usize, entry: u64) -> Vec<(u64, u64)> {
    let texture = (entry & 0x1fff_ffff_ffff_fff8) as usize;
    let (now, target) = ((entry & 7) as u32, (entry >> 61) as u32);
    // SAFETY: as the caller says; the same reads the title makes.
    unsafe {
        let class = base + CLASSES + (u32_at(texture) & 0xfff) as usize * 0x38;
        let record = u64_at(u64_at(base + TEXTURES) as usize + usize::from(u16_at(texture + 6)) * 0x10) as usize;
        if record == 0 {
            return Vec::new();
        }
        let packed = u32_at(class + 4);
        let levels = (packed & 7) + 1 - u32::from(u32_at(class) < 0x1000_0000);
        let small = packed >> 24 & 7;
        let (cpu, bytes, gpu) = (u64_at(base + POOL_CPU), u64_at(base + POOL_BYTES), u64_at(base + POOL_GPU));
        let range = |at: u64, len: u64| {
            let from = if at >= cpu && at < cpu.wrapping_add(bytes) { cpu } else { gpu };
            let first = at.wrapping_sub(from) >> 16;
            (first, (at.wrapping_sub(from).wrapping_add(len)).wrapping_sub(1) >> 16)
        };
        // Offsets in the texture and sizes by level, in 4 KiB.
        let offset = |level: u32| u32::from(u16_at(class + 0x18 + level as usize * 2));
        let size = |level: u32| u32::from(u16_at(class + 0x20 + level as usize * 2));
        let up = |pages: u32| u64::from((pages.wrapping_mul(0x1000).wrapping_add(0xffff)) & 0x1fff_0000);
        if small < now {
            let level = levels.wrapping_sub(now) & 7;
            let left = offset(levels.wrapping_sub(1 + target) & 7);
            let start = up(left);
            let len = up(u32::from(((offset(level).wrapping_sub(if target == 0 { 0 } else { left })).wrapping_add(size(level))) as u16));
            let first_level: unsafe extern "system" fn(u64, u64) -> u64 = std::mem::transmute(base + FIRST_LEVEL);
            let first = first_level(u64_at(record + 0x18), u64_at(record + 0x20)) & !0xffff;
            let stride = u64::from(u16_at(class + 0x2a)) << 12;
            (0..u64::from(u16_at(class + 0x28)).min(64)).map(|slice| range(first.wrapping_add(start).wrapping_add(slice * stride), len)).collect()
        } else if target == 0 {
            vec![range(u64_at(record + 0x18), u64::from(size(levels.wrapping_sub(now) & 7)) << 12)]
        } else {
            Vec::new()
        }
    }
}

/// Which batch in flight marked a page of `ranges`.
///
/// # Safety
/// Under the pump's lock and the ring's.
unsafe fn marked_by(base: usize, ranges: &[(u64, u64)]) -> Option<Why> {
    // SAFETY: as the caller says; the ring's own arrays.
    unsafe {
        let g = |offset: usize| base + offset;
        let (oldest, capacity) = (usize::from(u8_at(g(RING_OLDEST))), usize::from(u8_at(g(RING_CAPACITY))));
        if oldest == 0xff || capacity == 0 {
            return None;
        }
        let (batches, seqs) = (u64_at(g(RING_BATCHES)) as usize, u64_at(g(RING_SEQS)) as usize);
        if batches < 0x1_0000 || seqs < 0x1_0000 {
            return None;
        }
        let mut older_runs = false;
        for n in 0..usize::from(u8_at(g(RING_IN_FLIGHT))).min(capacity) {
            let index = (oldest + n) % capacity;
            let batch = u64_at(batches + index * 8) as usize;
            if batch < 0x1_0000 {
                continue;
            }
            let running = u32_at(batch + BATCH_REQUESTS) != 0
                && crate::modules::dstorage::status_done(u64_at(batch + BATCH_STATUS) as usize).is_some_and(|done| !done);
            let pages = u64_at(batch + BATCH_PAGES) as usize;
            let count = if pages < 0x1_0000 { 0 } else { (u32_at(batch + BATCH_RANGES) as usize).min(1 << 16) };
            for i in 0..count {
                let packed = u64::from(u32_at(pages + i * 4));
                let (first, count) = (packed & 0x1f_ffff, packed >> 21);
                if !ranges.iter().any(|&(from, to)| first <= to && first + count > from) {
                    continue;
                }
                let seq = u64_at(seqs + index * 8);
                let mut list = u64_at(g(LISTS_ISSUED)) as usize;
                let mut texture = false;
                for _ in 0..LISTS {
                    if list < 0x1_0000 {
                        break;
                    }
                    texture |= u64_at(list + LIST_SEQ) == seq;
                    list = u64_at(list) as usize;
                }
                let holder = match (running, older_runs) {
                    (true, _) => Holder::Running,
                    (false, true) => Holder::Behind,
                    (false, false) => Holder::Unseen,
                };
                return Some(Why::Busy { texture, holder });
            }
            older_runs |= running;
        }
        None
    }
}

/// The waiting lists in order, as they can be told apart later: where each lies, its
/// entries' end and the frame it is due at.
///
/// # Safety
/// Under the pump's lock.
unsafe fn waiting(base: usize) -> Vec<(usize, u32, u32)> {
    let mut all = Vec::with_capacity(LISTS);
    // SAFETY: as the caller says; the title's own chain.
    unsafe {
        let mut list = u64_at(base + LISTS_WAITING) as usize;
        while list >= 0x1_0000 && all.len() < LISTS {
            all.push((list, u32_at(list + LIST_END), u32_at(list + LIST_DUE)));
            list = u64_at(list) as usize;
        }
    }
    all
}

/// How many of `before` are gone from the front of `now`.
fn issued_of(before: &[(usize, u32, u32)], now: &[(usize, u32, u32)]) -> usize {
    match now.first() {
        Some(first) => before.iter().position(|l| l == first).unwrap_or(before.len()),
        None => before.len(),
    }
}

/// The ring's bytes when a reason was looked for: their sum, the most, how often.
static RING_BYTES: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
/// Batches in flight then: their sum, the most.
static IN_FLIGHT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Why the first waiting list would not be issued now.
///
/// # Safety
/// Under the pump's lock and the ring's.
unsafe fn why(base: usize) -> Why {
    // SAFETY: as the caller says; the reads the pump makes itself.
    unsafe {
        let g = |offset: usize| base + offset;
        let oldest = usize::from(u8_at(g(RING_OLDEST)));
        let sizes = u64_at(g(RING_BATCH_BYTES)) as usize;
        let first = if oldest == 0xff || sizes < 0x1_0000 { 0 } else { u64_at(sizes + oldest * 8) };
        let bytes = u64_at(g(RING_SUBMITTED)).wrapping_add(u64_at(g(RING_RESERVED))).wrapping_add(first);
        RING_BYTES[0].fetch_add(bytes, Relaxed);
        RING_BYTES[1].fetch_max(bytes, Relaxed);
        RING_BYTES[2].fetch_add(1, Relaxed);
        let flying = u64::from(u8_at(g(RING_IN_FLIGHT)));
        IN_FLIGHT[0].fetch_add(flying, Relaxed);
        IN_FLIGHT[1].fetch_max(flying, Relaxed);
        let list = u64_at(g(LISTS_WAITING)) as usize;
        if list < 0x1_0000 {
            return Why::Nothing;
        }
        if u32_at(g(FRAME)) < u32_at(list + LIST_DUE) {
            return Why::NotDue;
        }
        let ring = u64_at(list + LIST_ENTRIES) as usize;
        let (mut at, end) = (u32_at(list + LIST_FIRST), u32_at(list + LIST_END));
        if ring >= 0x1_0000 {
            let (entries, capacity) = (u64_at(ring) as usize, u32_at(ring + 0x10));
            let not_busy: unsafe extern "system" fn(usize, u64) -> u8 = std::mem::transmute(base + NOT_BUSY);
            for _ in 0..capacity.min(4096) {
                if at == end || entries < 0x1_0000 {
                    break;
                }
                let entry = u64_at(entries + at as usize * 0x10);
                let (now, target) = (entry & 7, entry >> 61);
                if target < now {
                    let texture = (entry & 0x1fff_ffff_ffff_fff8) as usize;
                    if texture >= 0x1_0000 {
                        let small = u32_at(g(CLASSES) + (u32_at(texture) & 0xfff) as usize * 0x38 + 4) >> 24 & 7;
                        if (target == 0 || u64::from(small) < target) && not_busy(texture, entry) == 0 {
                            return marked_by(base, &tested(base, entry)).unwrap_or(Why::BusyUnknown);
                        }
                    }
                }
                at += 1;
                if at == capacity {
                    at = 0;
                }
            }
        }
        let filling = if u64_at(g(RING_FILLING)) == 0 {
            0
        } else {
            u32_at(g(RING_BATCH_SLOTS)).wrapping_sub(u32_at(g(RING_FILLED)).max(u32_at(g(RING_OPS))))
        };
        let slots = u32_at(g(RING_BATCH_SLOTS)).wrapping_mul(u32::from(u8_at(g(RING_FREE)))).wrapping_add(filling);
        let left = (slots.wrapping_sub(u32_at(g(RING_SLOTS))) as i32).max(0x10) as u32 - 0x10;
        let wants = u32_at(list + LIST_SLOTS);
        if wants != 0 && wants >= left {
            return Why::Slots { wants, left };
        }
        if wants != 0 && bytes > 512 << 20 {
            return Why::Bytes;
        }
        Why::Free
    }
}

const REASON_NAMES: [&str; 14] = [
    "nothing waiting",
    "not due",
    "free to issue",
    "busy: a texture batch's reads run",
    "busy: a texture batch done behind an older one",
    "busy: a texture batch done, not looked at",
    "busy: another batch's reads run",
    "busy: another batch done behind an older one",
    "busy: another batch done, not looked at",
    "busy: no batch in flight has the page",
    "no request slots",
    "no bytes of the ring's budget",
    "the ring's lock held by another thread",
    "the ring's lock, free again when looked at",
];
const LOCK_HELD: usize = 12;
const LOCK_GONE: usize = 13;

fn slot(why: &Why) -> usize {
    match *why {
        Why::Nothing => 0,
        Why::NotDue => 1,
        Why::Free => 2,
        Why::Busy { texture, holder } => {
            (if texture { 3 } else { 6 })
                + match holder {
                    Holder::Running => 0,
                    Holder::Behind => 1,
                    Holder::Unseen => 2,
                }
        }
        Why::BusyUnknown => 9,
        Why::Slots { .. } => 10,
        Why::Bytes => 11,
    }
}

/// [`Why`] at the pump's start, in [`slot`]'s order; whether the list was the first at
/// the pass before too ([0] no, [1] yes).
static REASONS: [[AtomicU64; 14]; 2] = [const { [const { AtomicU64::new(0) }; 14] }; 2];
/// The waiting list that was first at the last pass, how many passes it has been, the
/// most of any since the line.
static FIRST: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static STAYED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// Passes that issued none, one, two or more lists; the most a pass issued.
static BY_ISSUED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static LISTS_MADE: AtomicU64 = AtomicU64::new(0);
static LISTS_OUT: AtomicU64 = AtomicU64::new(0);
/// What ended the passes, in [`slot`]'s order; the same of those that issued some.
static ENDS: [AtomicU64; 14] = [const { AtomicU64::new(0) }; 14];
static ENDS_AFTER: [AtomicU64; 14] = [const { AtomicU64::new(0) }; 14];
/// "No request slots": how often, the slots wanted and left together, the last.
static SHORT: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
/// The waiting lists as the pass under way found them, and as the last one left them.
static CHAIN: std::sync::Mutex<[Vec<(usize, u32, u32)>; 2]> = std::sync::Mutex::new([Vec::new(), Vec::new()]);

fn note_short(why: &Why) {
    if let Why::Slots { wants, left } = *why {
        SHORT[0].fetch_add(1, Relaxed);
        SHORT[1].fetch_add(u64::from(wants), Relaxed);
        SHORT[2].fetch_add(u64::from(left), Relaxed);
        SHORT[3].store(u64::from(wants), Relaxed);
        SHORT[4].store(u64::from(left), Relaxed);
    }
}

/// What the pump calls where its issuing has ended, its lock held.
extern "system" fn issued_point() {
    let Some(base) = crate::runtime::main_image() else { return };
    if !WHY_KNOWN.load(Relaxed) {
        return;
    }
    // SAFETY: as in `pump_point`.
    unsafe {
        let now = waiting(base);
        let mut chain = CHAIN.lock().unwrap_or_else(|e| e.into_inner());
        let issued = issued_of(&chain[0], &now);
        LISTS_OUT.fetch_add(issued as u64, Relaxed);
        BY_ISSUED[issued.min(2)].fetch_add(1, Relaxed);
        BY_ISSUED[3].fetch_max(issued as u64, Relaxed);
        let end = match now.first() {
            None => 0,
            Some(first) if u32_at(base + FRAME) < first.2 => 1,
            Some(_) => {
                let mut scope: Scope = [0; 4];
                if try_lock(base, &mut scope) {
                    let why = why(base);
                    unlock(base, &mut scope);
                    note_short(&why);
                    if why == Why::Free { LOCK_GONE } else { slot(&why) }
                } else {
                    LOCK_HELD
                }
            }
        };
        ENDS[end].fetch_add(1, Relaxed);
        if issued > 0 {
            ENDS_AFTER[end].fetch_add(1, Relaxed);
        }
        chain[1] = now;
    }
}

/// The reasons' line, with the pump's.
fn why_line() {
    let take = |n: &AtomicU64| n.swap(0, Relaxed);
    if !switches().why {
        return;
    }
    if !WHY_KNOWN.load(Relaxed) {
        tracing::info!("texture streaming, why the title's first waiting job list is not issued (DARNER_TITLE_PUMP_WHY): unknown, the title's bytes are not the ones expected");
        return;
    }
    let list = |of: &[AtomicU64; 14]| {
        let all: Vec<String> = of.iter().map(take).zip(REASON_NAMES).filter(|r| r.0 > 0).map(|(n, name)| format!("{name} {n}")).collect();
        if all.is_empty() { "-".to_owned() } else { all.join(", ") }
    };
    let by: [u64; 4] = std::array::from_fn(|i| take(&BY_ISSUED[i]));
    let (bytes, most, looks) = (take(&RING_BYTES[0]), take(&RING_BYTES[1]), take(&RING_BYTES[2]).max(1));
    let (flying, flying_most) = (take(&IN_FLIGHT[0]), take(&IN_FLIGHT[1]));
    let (short, wants, left) = (take(&SHORT[0]), take(&SHORT[1]), take(&SHORT[2]));
    tracing::info!(
        "texture streaming, why the title's first waiting job list is not issued, in the last 10 s (DARNER_TITLE_PUMP_WHY): at the pump's start, a list new at the front: {}; a list that was first at the pass before too: {} (the longest a list stayed first: {} passes); job lists made {}, issued {}; passes that issued none {}, one {}, two or more {} (most {}); what ended the passes: {}; those that had issued some: {}; short of request slots {} times (wanted {:.0}, left {:.0} on average; last {} of {}); the ring's bytes {:.0} MB on average, {} MB at most, of 512; batches in flight {:.1} on average, {} at most",
        list(&REASONS[0]),
        list(&REASONS[1]),
        take(&STAYED[1]),
        take(&LISTS_MADE),
        take(&LISTS_OUT),
        by[0],
        by[1],
        by[2],
        by[3],
        list(&ENDS),
        list(&ENDS_AFTER),
        short,
        wants as f64 / short.max(1) as f64,
        left as f64 / short.max(1) as f64,
        SHORT[3].load(Relaxed),
        SHORT[4].load(Relaxed),
        bytes as f64 / looks as f64 / 1048576.0,
        most >> 20,
        flying as f64 / looks as f64,
        flying_most,
    );
}

/// JustCity: waiting job lists seen at the pump's start, those of them not due yet, the
/// frames they were still to wait (sum, most), and those made due sooner.
static DUE: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// `DARNER_TITLE_LIST_DUE_MAX=n` (off unless set; 0 to 8): a waiting job list is due at
/// most `n` frames from now. The title stamps a list with the frame it may be issued at
/// and counts in its own frames; at 20 frames a second here a wait meant for a console's
/// 30 or 60 lasts two or three times as long, while the world streams past at the same
/// speed (textures stay coarse when driving fast, RTX 4050, 2026-12-05). Not known: why
/// the title waits at all; if a list's pages must rest that long, `0` shows wrong texels.
/// Tried at `0` on the RTX 4050 on 2026-12-05: the picture was judged "bad" by eye, the
/// numbers stayed the same. It stays off by default, and has no row in the launcher.
fn due_most() -> Option<u32> {
    static MOST: OnceLock<Option<u32>> = OnceLock::new();
    *MOST.get_or_init(|| std::env::var("DARNER_TITLE_LIST_DUE_MAX").ok().and_then(|v| v.trim().parse::<u32>().ok()).map(|n| n.min(8)))
}

/// Counts the waiting lists and, if asked, makes them due sooner.
///
/// # Safety
/// Under the pump's lock, the globals known.
unsafe fn look_at_due(base: usize) {
    // SAFETY: as the caller says; the title's own chain, bounded.
    unsafe {
        let frame = u32_at(base + FRAME);
        let most = due_most();
        let mut list = u64_at(base + LISTS_WAITING) as usize;
        let mut seen = 0;
        while list >= 0x1_0000 && seen < 64 {
            seen += 1;
            let due = u32_at(list + LIST_DUE);
            // A stamp far from the frame is none (wrapped, or not a frame).
            let ahead = due.wrapping_sub(frame);
            if ahead != 0 && ahead < 100_000 {
                DUE[1].fetch_add(1, Relaxed);
                DUE[2].fetch_add(u64::from(ahead), Relaxed);
                DUE[3].fetch_max(u64::from(ahead), Relaxed);
                if let Some(most) = most.filter(|&m| ahead > m) {
                    ((list + LIST_DUE) as *mut u32).write_unaligned(frame.wrapping_add(most));
                    DUE[4].fetch_add(1, Relaxed);
                }
            }
            list = u64_at(list) as usize;
        }
        DUE[0].fetch_add(seen, Relaxed);
    }
}

/// A line every ten seconds while the pump runs.
fn line() {
    static BEGAN: OnceLock<Instant> = OnceLock::new();
    static NEXT_S: AtomicU64 = AtomicU64::new(10);
    let now = BEGAN.get_or_init(Instant::now).elapsed().as_secs();
    let next = NEXT_S.load(Relaxed);
    if now < next || NEXT_S.compare_exchange(next, now + 10, Relaxed, Relaxed).is_err() {
        return;
    }
    why_line();
    let take = |n: &AtomicU64| n.swap(0, Relaxed);
    tracing::info!(
        "texture streaming, the title's waiting job lists in the last 10 s (DARNER_TITLE_LIST_DUE_MAX={:?}): {} seen at the pump's starts, {} of them not due yet, by {} frames together and {} at most; {} made due sooner",
        due_most(),
        take(&DUE[0]),
        take(&DUE[1]),
        take(&DUE[2]),
        take(&DUE[3]),
        take(&DUE[4]),
    );
    tracing::info!(
        "texture streaming, the title's level pump in the last 10 s (DARNER_TITLE_PUMP_POLL, DARNER_TITLE_PUMP_WAIT_US, DARNER_TITLE_POLL_MID): {} passes; the batch ring's lock got at the first try {}, after a wait {}, not at all {} (waits {} us, longest {}); batches found done by our poll {}, by the main thread's {} ({} of its tries found the lock held)",
        take(&PASSES),
        take(&LOCK[0]),
        take(&LOCK[1]),
        take(&LOCK[2]),
        take(&LOCK[3]),
        take(&LOCK[4]),
        take(&POLLED[0]),
        take(&POLLED[1]),
        take(&POLLED[2]),
    );
}

/// What the pump's site calls, its lock held.
extern "system" fn pump_point() {
    let Some(base) = crate::runtime::main_image() else { return };
    let s = switches();
    // SAFETY: on the render thread (or the one that flushes), inside the
    // pump, whose site and callees were compared before it was patched.
    unsafe {
        let asks = s.why && WHY_KNOWN.load(Relaxed);
        let mut seen = None;
        if KNOWN.load(Relaxed) {
            PASSES.fetch_add(1, Relaxed);
            look_at_due(base);
            if asks {
                let now = waiting(base);
                let mut chain = CHAIN.lock().unwrap_or_else(|e| e.into_inner());
                let left = chain[1].len() - issued_of(&chain[1], &now);
                LISTS_MADE.fetch_add(now.len().saturating_sub(left) as u64, Relaxed);
                chain[0] = now;
            }
            let first = u64_at(base + LISTS_WAITING) as usize;
            let due = first != 0 && u32_at(base + FRAME) >= u32_at(first + LIST_DUE);
            if asks {
                let stays = first != 0 && FIRST.swap(first, Relaxed) == first;
                let stayed = if stays { STAYED[0].fetch_add(1, Relaxed) + 1 } else { STAYED[0].store(0, Relaxed); 0 };
                STAYED[1].fetch_max(stayed, Relaxed);
                seen = Some((first, due, stays));
            }
            let mut scope: Scope = [0; 4];
            let mut locked = try_lock(base, &mut scope);
            if locked {
                LOCK[0].fetch_add(1, Relaxed);
            } else {
                if s.wait_us > 0 && due {
                    let began = Instant::now();
                    let limit = Duration::from_micros(s.wait_us);
                    while !locked && began.elapsed() < limit {
                        for _ in 0..200 {
                            std::hint::spin_loop();
                        }
                        locked = try_lock(base, &mut scope);
                    }
                    let us = began.elapsed().as_micros() as u64;
                    LOCK[3].fetch_add(us, Relaxed);
                    LOCK[4].fetch_max(us, Relaxed);
                }
                LOCK[if locked { 1 } else { 2 }].fetch_add(1, Relaxed);
            }
            if locked {
                POLLED[0].fetch_add(poll(base), Relaxed);
                unlock(base, &mut scope);
            }
        }
        if s.retire {
            let retire: unsafe extern "system" fn() = std::mem::transmute(base + RETIRE);
            retire();
        }
        if let Some((first, due, stays)) = seen {
            // What the issuing meets in a moment.
            let mut scope: Scope = [0; 4];
            let slot = if try_lock(base, &mut scope) {
                let why = why(base);
                unlock(base, &mut scope);
                note_short(&why);
                slot(&why)
            } else {
                match (first, due) {
                    (0, _) => 0,
                    (_, false) => 1,
                    _ => LOCK_HELD,
                }
            };
            REASONS[usize::from(stays)][slot].fetch_add(1, Relaxed);
        }
    }
    line();
}

/// What the job list maker calls first, on the main thread.
extern "system" fn maker_point() {
    let Some(base) = crate::runtime::main_image() else { return };
    if !KNOWN.load(Relaxed) {
        return;
    }
    // SAFETY: on a thread of the title's; what is called was compared before
    // the maker was patched.
    unsafe {
        // Nothing in flight: nothing to look at.
        if u8_at(base + RING_OLDEST) == 0xff {
            return;
        }
        let mut scope: Scope = [0; 4];
        if try_lock(base, &mut scope) {
            POLLED[1].fetch_add(poll(base), Relaxed);
            unlock(base, &mut scope);
        } else {
            POLLED[2].fetch_add(1, Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sites_name_their_globals() {
        for site in &SITES {
            assert_eq!(site.target(), Some(site.global), "{:#x}", site.at);
        }
    }

    #[test]
    fn the_functions_are_the_ones_the_loader_compares() {
        let called = darner_loader::stream_pump::CALLED.map(|c| c.0);
        assert!(called.contains(&SCOPE_BEGIN) && called.contains(&RING_POLL) && called.contains(&SCOPE_END));
        assert_eq!(RETIRE, darner_loader::stream_pump::TITLE.retire_at);
    }
}
