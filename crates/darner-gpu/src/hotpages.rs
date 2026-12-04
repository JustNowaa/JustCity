//! Hot pages on the card (`DARNER_PAGE_BUFFERS=4`; off by default; modes 1 to 3 are as they
//! were): mode 3, and the 64 KiB pages of windows written straight into their tiles in the PC's
//! memory that shaders read most get tiles on the card.
//!
//! In mode 3 a window outside buffers that the card has no room for whole is a reserved buffer
//! whose tiles lie in the PC's memory, written by the CPU straight in (`crate::pagebuf`
//! `Paged::write_direct`): shaders read every byte of it over the bus. Here, every
//! [`every`] frames, the pages read most (bytes a frame, `crate::winreads`, less a share of
//! the bytes the CPU writes into them a frame: a page on the card costs a send of what is
//! written) move to tiles on the card, while the card has room under the line
//! ([`room_tiles`]: the budget less `DARNER_HOT_PAGES_HEADROOM_MB`, 500, and at most
//! `DARNER_HOT_PAGES_MB`, 1024), with hysteresis ([`select`]): a page goes to the card when it
//! is read at least `DARNER_HOT_PAGES_MIN_KB` (16) a frame and stays while it is read half that;
//! a page waiting takes a hot page's place only when it is read twice as much. When the texture
//! queue says it has no room, the coldest hot pages go back first: textures are never left
//! waiting for these.
//!
//! The room follows the card by whole heaps of the pool (64 MiB, [`heaps_off`]; Nowa). The
//! card's memory is held by heaps, not by tiles: pages let go one here, one there leave every
//! heap in use and the card as full as before, so a look that sheds the coldest pages for being
//! over the line sheds again at the next look, and again (seen on a 6 GB card: 390 MB of hot
//! pages gone and back twice a minute for a budget that moved by 40 MB, with 700 MB a frame read
//! over the bus meanwhile). So: the line is taken from the mean budget of the last looks
//! ([`steady`]: the system's budget moves by tens of MB from one reading to the next); past it,
//! the heaps whose pages are read least are closed ([`victims`]) and all their pages go back, so
//! that the heap itself goes; under it by a heap and [`SLACK`] or more, heaps may be made; between, the pages
//! keep the heaps there are.
//!
//! Another order (`DARNER_HOT_PAGES_DRAWS=1`; off: by the bytes read alone; Nowa): the
//! bytes read of a page a frame times how often each byte read of its window was asked for
//! (`crate::winreads` `Reads::asks_a_read`: the bytes asked, every draw counted, over a frame's
//! union), less the write cost. A root view gives no length, so a window one names is read "to
//! its end" by the count of a frame's union whether one draw names it or thirty: nearly every
//! page of such a window scores a full 64 KiB a frame, the pages tie, and with less room than
//! pages the ones that came first stay (a tie goes by the window's place in the list, and a page
//! waiting needs twice a hot one's score). Seen on a 6 GB card in the title's most crowded city
//! (2026-12-04, 720 scene, full textures): 27,000 to 34,000 pages (1.7 to 2.1 GB) wanted, room
//! for 10,000 to 12,000, 900 to 1,280 MB a frame left to the bus by that count, the card 99 %
//! busy at 44 W of 95, and the windows read whole asked 3 to 31 times their length a frame. The
//! asks are of wide ranges, upper bounds: how often a window is named, not what is read of it.
//! The lines in and out still go by the bytes read; the report gives the share of the asks that
//! is of pages on the card, with the order on or off.
//!
//! Measured there the same day (the order flipped every 60 s by `DARNER_AB`, three phases each
//! way, 46 samples, the scene not still: 2,200 to 9,100 draws): the share of the asks on the
//! card rose from 59-78 % to 84-89 %, and the card's time did not follow: fitted against the
//! draws, +0.9 ms with the order on (standard error 0.9), the frame -2.1 ms (2.6). The fit
//! itself: the card's time 38 ms + 2.0 ms a thousand draws at a 720 scene, so most of it does
//! not go by the draws, and which of these pages are on the card is not what holds it there.
//! Hence off.
//!
//! A hot page keeps its tile in the PC's memory as the CPU's side: the CPU goes on writing title
//! bytes there, and what it writes is sent (copied on the card's queue from that tile to the
//! tile on the card) by the next submission's sends, ahead of the title's list
//! (`Paged::take_hot`, `crate::host` `card_record`). A move either way is a change of the
//! buffer's tile mapping put on the queue ahead of that list (`Paged::map`); a tile on the card
//! that is let go waits for the submissions in the air before it goes back to the pool.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use crate::pagebuf::{HEAP_BYTES, HEAP_TILES, HOT, TILE};

/// Whether hot pages are on: [`crate::pagebuf::four`].
pub(crate) fn on() -> bool {
    crate::pagebuf::four()
}

fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(default)
}

/// Frames between looks (`DARNER_HOT_PAGES_FRAMES`; 30).
fn every() -> u64 {
    static N: OnceLock<u64> = OnceLock::new();
    *N.get_or_init(|| env_u64("DARNER_HOT_PAGES_FRAMES", 30).max(1))
}

/// The most bytes of hot pages (`DARNER_HOT_PAGES_MB`; 1024, on a small card 1536: there the
/// pages read most cover 95 % of a frame's reads with about 1100 MB).
fn cap() -> u64 {
    static N: OnceLock<u64> = OnceLock::new();
    *N.get_or_init(|| env_u64("DARNER_HOT_PAGES_MB", if crate::host::small_card() { 1536 } else { 1024 }) << 20)
}

/// What the card's use stays under the budget by (`DARNER_HOT_PAGES_HEADROOM_MB`; 500, on a
/// small card 16: its budget is planned under the system's already, `DARNER_SMALL_CARD_HEADROOM_MB`).
fn headroom() -> u64 {
    static N: OnceLock<u64> = OnceLock::new();
    *N.get_or_init(|| env_u64("DARNER_HOT_PAGES_HEADROOM_MB", if crate::host::small_card() { 16 } else { 500 }) << 20)
}

/// Bytes a frame a page must be read to go to the card (`DARNER_HOT_PAGES_MIN_KB`; 16).
fn min_read() -> f64 {
    static N: OnceLock<u64> = OnceLock::new();
    *N.get_or_init(|| env_u64("DARNER_HOT_PAGES_MIN_KB", 16) << 10) as f64
}

/// What a byte the CPU writes into a page costs against a byte shaders read of it
/// (`DARNER_HOT_PAGES_WRITE_PERCENT`; 25: a send is a copy on the card's queue, several times
/// the rate of shaders' reads over the bus).
fn write_cost() -> f64 {
    static N: OnceLock<u64> = OnceLock::new();
    *N.get_or_init(|| env_u64("DARNER_HOT_PAGES_WRITE_PERCENT", 25)) as f64 / 100.0
}

/// The most pages moved to the card a look (`DARNER_HOT_PAGES_MOVES`; 512, 32 MiB; on a small
/// card 2048, where the pages are most of what the card's time goes by).
fn most_moves() -> usize {
    static N: OnceLock<u64> = OnceLock::new();
    *N.get_or_init(|| env_u64("DARNER_HOT_PAGES_MOVES", if crate::host::small_card() { 2048 } else { 512 })) as usize
}

/// Pages let go a look while the texture queue has no room (`DARNER_HOT_PAGES_SHED_MB`; 64).
fn shed() -> u64 {
    static N: OnceLock<u64> = OnceLock::new();
    *N.get_or_init(|| env_u64("DARNER_HOT_PAGES_SHED_MB", 64) << 20) / TILE
}

/// `DARNER_HOT_PAGES_FIRST` (Nowa; `1`: on, `0`: off, not given: on a small card,
/// `crate::host::small_card`): hot pages keep their room while the texture queue has none, held
/// only by the card's budget less the headroom. For a small card, where that queue never has
/// room (a 6 GB card stands past its line from the first minute, so no page ever went to the
/// card): the textures that find no room are parked (`DARNER_TEX_PARK=1`).
fn first() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = match std::env::var("DARNER_HOT_PAGES_FIRST").ok().as_deref().map(str::trim) {
            Some("0") => false,
            Some("1") => true,
            _ => crate::host::small_card(),
        };
        if on {
            tracing::info!("hot pages keep their room ahead of the texture queue (DARNER_HOT_PAGES_FIRST=0: not)");
        }
        on
    })
}

/// `DARNER_HOT_PAGES_DRAWS=1` (Nowa; off): the pages are ordered by how often they are asked
/// for, not only by the bytes read of them (the module's note: no gain measured).
fn by_draws() -> bool {
    crate::asked_for!("DARNER_HOT_PAGES_DRAWS")
}

/// A hot page stays while its score is this share of [`min_read`].
const KEEP: f64 = 0.5;
/// A page waiting takes a hot page's place when its rank is this many times that page's.
const SWAP: f64 = 2.0;

/// Whether a new heap may be made on the card for hot pages (`crate::pagebuf` `take_hot`): as
/// the last look found the card ([`sweep`]). Before any look, yes (only the tests ask then).
static HEAPS: AtomicBool = AtomicBool::new(true);

/// For `crate::pagebuf`'s pool: whether a heap of 64 MiB more may be made on the card for hot pages.
pub(crate) fn heap_room() -> bool {
    HEAPS.load(Ordering::Relaxed)
}

/// A page that may be hot, for [`select`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Candidate {
    /// Bytes read a frame less the write cost (bytes a frame): what the lines in and out weigh.
    pub(crate) score: f64,
    /// What the pages are ordered by, the hottest first: the score, or with [`by_draws`] the
    /// bytes read a frame times how often each was asked for, less the write cost.
    pub(crate) rank: f64,
    /// On the card now.
    pub(crate) hot: bool,
}

/// Which pages move: of `pages`, the indices to go to the card and those to go back, with at most
/// `room` hot after, at most `moves` going to the card, a page going there with a score of
/// `min_in` or more, a hot page staying while its score is `keep` × `min_in` or more, and a page
/// waiting taking a hot page's place when its rank is `swap` times that page's. The pages with
/// the highest rank come first, in and to stay.
pub(crate) fn select(pages: &[Candidate], room: usize, min_in: f64, keep: f64, swap: f64, moves: usize) -> (Vec<usize>, Vec<usize>) {
    let by_score = |a: &usize, b: &usize| pages[*b].rank.total_cmp(&pages[*a].rank).then(a.cmp(b));
    let mut hot: Vec<usize> = (0..pages.len()).filter(|&i| pages[i].hot).collect();
    let mut cold: Vec<usize> = (0..pages.len()).filter(|&i| !pages[i].hot && pages[i].score >= min_in).collect();
    hot.sort_unstable_by(by_score);
    cold.sort_unstable_by(by_score);
    let mut out: Vec<usize> = Vec::new();
    // Hot pages read too little go back; past the room, the coldest go.
    hot.retain(|&i| {
        let stays = pages[i].score >= min_in * keep;
        if !stays {
            out.push(i);
        }
        stays
    });
    while hot.len() > room {
        out.extend(hot.pop());
    }
    // The room left to the hottest waiting.
    let mut ins: Vec<usize> = Vec::new();
    let mut next = cold.into_iter().peekable();
    while hot.len() + ins.len() < room && ins.len() < moves {
        let Some(i) = next.next() else {
            break;
        };
        ins.push(i);
    }
    // Then a page waiting takes the place of the coldest hot one it outranks by `swap`.
    while ins.len() < moves {
        let (Some(&i), Some(&coldest)) = (next.peek(), hot.last()) else {
            break;
        };
        if pages[i].rank < swap * pages[coldest].rank {
            break;
        }
        out.extend(hot.pop());
        ins.push(i);
        next.next();
    }
    (ins, out)
}

/// The pages that may be hot after a look, with `hot` hot now, `spare` free tiles in the pool's
/// heaps on the card, and the card's `memory` ([budget, used, ..]): at most the cap; while the
/// texture queue has no room (`no_room`), [`shed`] fewer than now; past the line (the budget less
/// [`headroom`]), fewer by what is over it; under it, more by what is under it and the spare tiles.
pub(crate) fn room_tiles(hot: u64, spare: u64, memory: Option<[u64; 4]>, no_room: bool, cap: u64, headroom: u64, shed: u64) -> u64 {
    let cap = cap / TILE;
    let room = match memory {
        None => cap,
        Some(_) if no_room => hot.saturating_sub(shed),
        Some([budget, used, ..]) => {
            let line = budget.saturating_sub(headroom);
            if used > line { hot.saturating_sub((used - line).div_ceil(TILE)) } else { hot + spare + (line - used) / TILE }
        }
    };
    room.min(cap)
}

/// Whether the texture queue says it has no room (`crate::resource::room_terms`, as its line in
/// the log weighs it).
fn textures_wait(memory: Option<[u64; 4]>) -> bool {
    match crate::resource::room_terms(memory) {
        Some([_, used, blocks, buffers, targets, _, effective, _]) => used.saturating_sub(blocks) + buffers + targets >= effective,
        None => memory.is_some_and(|[budget, used, ..]| !crate::resource::card_copy_fits(budget, used, 0)),
    }
}

/// The looks whose budgets [`steady`] keeps.
const LOOKS: usize = 32;

/// The budgets of the last [`LOOKS`] looks.
static BUDGETS: Mutex<Vec<u64>> = Mutex::new(Vec::new());

/// The mean of the budgets of the last [`LOOKS`] looks, `budget` among them. (Not the lowest:
/// that kept 100 to 150 MB of the card empty, a tenth of the pages read; a budget that reads
/// 45 MB under the mean for a moment is still far over the card's use, which is planned under
/// the system's budget. Not the middle one: the readings come in steps of 16 to 49 MB, and the
/// middle one of two steps read as often jumps from one to the other, a heap's worth nearly.)
fn steady(budget: u64) -> u64 {
    let mut last = BUDGETS.lock().unwrap_or_else(|e| e.into_inner());
    if last.len() >= LOOKS {
        last.remove(0);
    }
    last.push(budget);
    last.iter().sum::<u64>() / last.len() as u64
}

/// What the card's use stays under the line by after a heap was made: a heap is made only with
/// this much room over its own size, so that the line may come down by as much without a heap
/// having to go again.
const SLACK: u64 = 24 << 20;

/// How far the card's use is from the line (`budget` less `headroom`), in heaps of the pool:
/// the heaps it is over by (rounded up: what has to go for the use to come under), and the heaps
/// it is under by (rounded down: what may be made and still be under).
pub(crate) fn heaps_off(budget: u64, used: u64, headroom: u64) -> (u64, u64) {
    let line = budget.saturating_sub(headroom);
    if used > line { ((used - line).div_ceil(HEAP_BYTES), 0) } else { (0, (line - used) / HEAP_BYTES) }
}

/// The heaps to close, at most `most`: of the card's open heaps (`heaps`: place, free tiles,
/// closing), first those with no tile but hot pages' and free ones (a heap with other tiles does
/// not go back whatever leaves it), and of them the ones whose pages are read least (`pages`
/// with the heap each hot one is in, `heap_of`). One open heap always stays.
pub(crate) fn victims(heaps: &[(usize, u32, bool)], pages: &[Candidate], heap_of: &[Option<usize>], most: usize) -> Vec<usize> {
    // (place, free tiles, hot pages, their ranks' sum)
    let mut open: Vec<(usize, u32, u32, f64)> = heaps.iter().filter(|h| !h.2).map(|&(place, free, _)| (place, free, 0, 0.0)).collect();
    for (page, at) in pages.iter().zip(heap_of) {
        if let Some(o) = at.and_then(|place| open.iter_mut().find(|o| o.0 == place)) {
            o.2 += 1;
            o.3 += page.rank.max(0.0);
        }
    }
    let others = |o: &(usize, u32, u32, f64)| HEAP_TILES.saturating_sub(o.1 + o.2);
    open.sort_by(|a, b| others(a).cmp(&others(b)).then(a.3.total_cmp(&b.3)).then(a.0.cmp(&b.0)));
    let most = most.min(open.len().saturating_sub(1));
    open.iter().take(most).map(|o| o.0).collect()
}

/// The frame from which heaps may be closed again: a closed heap's memory is the system's a
/// moment after its last tile is free, and the card's use says so only then.
static SETTLE: AtomicU64 = AtomicU64::new(0);

/// What the last look found, for [`report`]: hot pages it wanted, room (tiles), whether textures
/// waited, candidates, pages asked to move in and out, heaps closing, the line (MB).
static LOOK: Mutex<[u64; 8]> = Mutex::new([0; 8]);

/// What the last look found, for [`report`]: the bytes a frame asked of the pages with memory,
/// every range counted (bytes read times `Reads::asks_a_read` of their window), of those on the
/// card as the look found them, and of all.
static ASKED: Mutex<[f64; 2]> = Mutex::new([0.0; 2]);

/// JustCity: the bytes of the card hot pages give up to textures now ([`yield_after`]).
static YIELD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The bytes of the card hot pages give up to textures now: more than none while textures
/// find no room on the card and none in the PC's memory either.
pub(crate) fn yielded() -> u64 {
    YIELD.load(Ordering::Relaxed)
}

/// JustCity: what hot pages give up after a look, having given up `was`: a heap more while
/// textures are `starved`, up to `most`; a quarter of a heap less when they are not.
///
/// Hot pages keep their room ahead of the texture queue on a small card ([`first`]) because the
/// textures that find no room are parked in the PC's memory. On a PC whose memory has no room
/// for a parked block either (commit near its limit: a small page file), those textures were
/// made nowhere: an RTX 4060 8 GB stood at 1.1 GB of textures with 1.6 GB of hot page heaps and
/// 985 parked blocks refused in ten seconds, its textures gray or small for minutes
/// (2026-12-04). There the pages go back: the line they stay under comes down by this.
fn yield_after(starved: bool, was: u64, most: u64) -> u64 {
    if starved { (was + HEAP_BYTES).min(most) } else { was.saturating_sub(HEAP_BYTES / 4) }
}

/// Once a frame (the host's present): every [`every`] frames, the look.
pub(crate) fn sweep(frame: u64) {
    if !on() || frame == 0 || !frame.is_multiple_of(every()) {
        return;
    }
    let frames = every() as f64;
    let memory = crate::host::host().and_then(|h| h.video_memory());
    let wait = textures_wait(memory) && !first();
    let starved = first() && crate::pool::park_on() && !crate::pool::park_shared_room() && textures_wait(memory);
    let given = yield_after(starved, YIELD.load(Ordering::Relaxed), cap() + 2 * HEAP_BYTES);
    if (given == 0) != (YIELD.swap(given, Ordering::Relaxed) == 0) {
        if given == 0 {
            tracing::info!("hot pages: the PC's memory has room for parked textures again, the pages take their room back");
        } else {
            tracing::warn!("hot pages give their room to textures: textures find no room on the card and the PC's memory has none for parked ones (a larger page file helps)");
        }
    }
    let hot_now = HOT[0].load(Ordering::Relaxed);
    // Every page of the windows written straight in that has memory: its score.
    let windows: Vec<(Arc<crate::shadow::Shadow>, Arc<crate::pagebuf::Paged>)> = crate::shadow::direct_windows();
    let mut pages: Vec<Candidate> = Vec::new();
    let mut which: Vec<(usize, u32)> = Vec::new();
    // The heap of the pool each hot one's tile on the card is in.
    let mut heap_of: Vec<Option<usize>> = Vec::new();
    let (min_in, cost) = (min_read(), write_cost());
    let draws = by_draws();
    let mut asked = [0.0f64; 2];
    for (w, (shadow, paged)) in windows.iter().enumerate() {
        let Some(view) = paged.hot_view() else {
            continue;
        };
        let reads = shadow.window_reads_now();
        // The window's pages among `pages`, each one's bytes read a frame beside it; the bytes
        // read of the window since the last look; of its pages with memory, the bytes read a
        // frame of those on the card and of all.
        let first = pages.len();
        let mut read_of: Vec<f64> = Vec::new();
        let (mut since, mut read_hot, mut read_all) = (0u64, 0.0f64, 0.0f64);
        for (tile, &(has, heap)) in view.iter().enumerate() {
            let tile = tile as u32;
            let hot = heap.is_some();
            let taken = reads.map_or(0, |r| r.take_since(tile));
            since += u64::from(taken);
            let read = f64::from(taken) / frames;
            let wrote = f64::from(paged.take_wrote(tile)) / frames;
            let Some(heat) = paged.heat(tile) else {
                continue;
            };
            // Half the last look's, half this one's.
            let mean = |at: usize, now: f64| {
                let was = f64::from(f32::from_bits(heat[at].load(Ordering::Relaxed)));
                let mean = 0.5 * was + 0.5 * now;
                heat[at].store((mean as f32).to_bits(), Ordering::Relaxed);
                mean
            };
            let (read, wrote) = (mean(0, read), mean(1, wrote));
            let score = read - cost * wrote;
            if has {
                read_all += read;
                if hot {
                    read_hot += read;
                }
            }
            if has && (hot || score >= min_in) {
                pages.push(Candidate { score, rank: score, hot });
                read_of.push(read);
                which.push((w, tile));
                heap_of.push(heap);
            }
        }
        // How often each byte read of the window was asked for (kept up whether the pages are
        // ordered by it or not, so that the report weighs both ways alike, and a switch flipped
        // while the title runs finds it current).
        let asks = reads.map_or(1.0, |r| r.asks_a_read(since));
        asked[0] += read_hot * asks;
        asked[1] += read_all * asks;
        if draws {
            for (page, read) in pages[first..].iter_mut().zip(&read_of) {
                page.rank = page.score + read * (asks - 1.0);
            }
        }
    }
    *ASKED.lock().unwrap_or_else(|e| e.into_inner()) = asked;
    // The room, by whole heaps; `leaves`: the pages of heaps that close, which go back whatever
    // their score (they wait as any page from the next look).
    let mut leaves = vec![false; pages.len()];
    // The order by asks switched off while the title runs (`DARNER_AB` names it; never
    // otherwise): every hot page goes back and the room fills again in the old order. Alike in
    // score, the pages the other order chose would all stay, and the phase would measure them.
    static ORDERED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
    if ORDERED.swap(if draws { 2 } else { 1 }, Ordering::Relaxed) == 2 && !draws {
        for (leave, page) in leaves.iter_mut().zip(&pages) {
            *leave = page.hot;
        }
    }
    let (mut closing, mut line) = (0u64, 0u64);
    let room = match memory {
        Some([budget, used, ..]) if !wait => {
            let budget = steady(budget);
            let headroom = headroom() + given;
            line = budget.saturating_sub(headroom);
            let (over, _) = heaps_off(budget, used, headroom);
            let (_, under) = heaps_off(budget, used + SLACK, headroom);
            let heaps = crate::pagebuf::card_heaps_now();
            let mut closed: Vec<usize> = heaps.iter().filter(|h| h.2).map(|h| h.0).collect();
            if over == 0 {
                // Under the line: the heaps that were closing give tiles again.
                if !closed.is_empty() {
                    crate::pagebuf::card_heaps_close(&closed, false);
                }
                HEAPS.store(under >= 1, Ordering::Relaxed);
                let spare: u64 = heaps.iter().map(|h| u64::from(h.1)).sum();
                hot_now + spare + under.saturating_mul(u64::from(HEAP_TILES))
            } else {
                HEAPS.store(false, Ordering::Relaxed);
                let more = usize::try_from(over).unwrap_or(usize::MAX).saturating_sub(closed.len());
                if more > 0 && frame >= SETTLE.load(Ordering::Relaxed) {
                    let new = victims(&heaps, &pages, &heap_of, more);
                    if !new.is_empty() {
                        crate::pagebuf::card_heaps_close(&new, true);
                        SETTLE.store(frame + 2 * every(), Ordering::Relaxed);
                        closed.extend(new);
                    }
                }
                closing = closed.len() as u64;
                let mut gone = 0u64;
                for (leave, at) in leaves.iter_mut().zip(&heap_of) {
                    if at.is_some_and(|place| closed.contains(&place)) {
                        *leave = true;
                        gone += 1;
                    }
                }
                let spare: u64 = heaps.iter().filter(|h| !closed.contains(&h.0)).map(|h| u64::from(h.1)).sum();
                hot_now.saturating_sub(gone) + spare
            }
        }
        _ => {
            HEAPS.store(!wait, Ordering::Relaxed);
            let spare = u64::from(crate::pagebuf::card_tiles_spare());
            room_tiles(hot_now, spare, memory, wait, cap(), headroom(), shed())
        }
    };
    let room = room.min(cap() / TILE);
    let kept: Vec<usize> = (0..pages.len()).filter(|&i| !leaves[i]).collect();
    let list: Vec<Candidate> = kept.iter().map(|&i| pages[i]).collect();
    let (ins, outs) = select(&list, usize::try_from(room).unwrap_or(usize::MAX), min_in, KEEP, SWAP, most_moves());
    let ins: Vec<usize> = ins.into_iter().map(|i| kept[i]).collect();
    let mut outs: Vec<usize> = outs.into_iter().map(|i| kept[i]).collect();
    outs.extend((0..pages.len()).filter(|&i| leaves[i]));
    *LOOK.lock().unwrap_or_else(|e| e.into_inner()) =
        [hot_now, room, u64::from(wait), pages.len() as u64, ins.len() as u64, outs.len() as u64, closing, line >> 20];
    // By window, asked of each, and the window put on the next take's list.
    let mut by: Vec<(usize, Vec<u32>, Vec<u32>)> = Vec::new();
    let mut put = |i: usize, hot: bool| {
        let (w, tile) = which[i];
        let at = match by.iter().position(|b| b.0 == w) {
            Some(at) => at,
            None => {
                by.push((w, Vec::new(), Vec::new()));
                by.len() - 1
            }
        };
        if hot { by[at].1.push(tile) } else { by[at].2.push(tile) }
    };
    for &i in &ins {
        put(i, true);
    }
    for &i in &outs {
        put(i, false);
    }
    for (w, hot, cold) in by {
        let (shadow, paged) = &windows[w];
        paged.want_cold(&cold);
        paged.want_hot(&hot);
        shadow.hot_touch();
    }
}

/// The counts of [`HOT`] at the last [`report`].
static LAST: Mutex<[u64; 8]> = Mutex::new([0; 8]);

/// Every 600 frames, with the window reads' report (`crate::winreads`), over `frames` frames:
/// `hot_read` bytes read of hot pages, `pc_read` of windows in the PC's memory, `card_read` of
/// windows on the card (hot pages among them).
pub(crate) fn report(frames: f64, hot_read: u64, pc_read: u64, card_read: u64) {
    let now: [u64; 8] = std::array::from_fn(|i| HOT[i].load(Ordering::Relaxed));
    let d: [u64; 8] = {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let d = std::array::from_fn(|i| now[i].saturating_sub(last[i]));
        *last = now;
        d
    };
    let look = *LOOK.lock().unwrap_or_else(|e| e.into_inner());
    let asked = *ASKED.lock().unwrap_or_else(|e| e.into_inner());
    let mb = |b: u64| b as f64 / f64::from(1u32 << 20);
    let sent = (d[3] + d[4]) as f64 / frames;
    let saved = hot_read as f64 / frames / crate::winreads::BUS_BYTES_A_MS;
    tracing::info!(
        "hot pages (DARNER_PAGE_BUFFERS=4): {:.0} MB of window pages on tiles on the card ({} tiles; at most {} MB, the card's use under its budget less {} MB); \
         a frame: read from the card {:.1} MB (hot pages {:.1} MB), from the PC's memory {:.1} MB; sent for hot pages {:.2} MB \
         ({:.2} MB of CPU writes + {:.2} MB of pages moved whole); moved to the card {} and back {} over {frames:.0} frames ({} found no room); \
         card time saved about {saved:.2} ms a frame (hot reads at 6.4 GB/s; less the sends {:.2} ms); the last look: {} hot, room {} tiles, \
         textures waiting {}, {} candidates, {} in, {} out, {} heaps closing, the line at {} MB; asked of the pages with memory, every draw \
         counted: {:.0} MB a frame, {:.0} % of it of pages on the card (pages ordered by it: {}, DARNER_HOT_PAGES_DRAWS)",
        mb(now[0] * TILE),
        now[0],
        cap() >> 20,
        headroom() >> 20,
        mb(card_read) / frames,
        mb(hot_read) / frames,
        mb(pc_read) / frames,
        sent / f64::from(1u32 << 20),
        mb(d[3]) / frames,
        mb(d[4]) / frames,
        d[1],
        d[2],
        d[5],
        (hot_read as f64 / frames - sent) / crate::winreads::BUS_BYTES_A_MS,
        look[0],
        look[1],
        look[2] != 0,
        look[3],
        look[4],
        look[5],
        look[6],
        look[7],
        asked[1] / f64::from(1u32 << 20),
        if asked[1] > 0.0 { 100.0 * asked[0] / asked[1] } else { 0.0 },
        by_draws(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(score: f64, hot: bool) -> Candidate {
        Candidate { score, rank: score, hot }
    }

    #[test]
    fn pages_read_alike_go_by_how_often_they_are_asked_for() {
        // Four pages read whole (64 KiB a frame each), asked 1, 30, 3 and 12 times over.
        let page = |asks: f64, hot: bool| Candidate { score: 65536.0, rank: 65536.0 * asks, hot };
        let pages = [page(1.0, false), page(30.0, false), page(3.0, false), page(12.0, false)];
        // Room for two: the two asked most, not the first two.
        let (ins, outs) = select(&pages, 2, 16384.0, KEEP, SWAP, 100);
        assert_eq!(ins, vec![1, 3]);
        assert!(outs.is_empty());
        // The card full of the two asked least: the two asked most take their places (30 against
        // 1, then 12 against 3: each over twice).
        let pages = [page(1.0, true), page(30.0, false), page(3.0, true), page(12.0, false)];
        let (ins, outs) = select(&pages, 2, 16384.0, KEEP, SWAP, 100);
        assert_eq!((ins, outs), (vec![1, 3], vec![0, 2]));
        // Asked 5 times against a hot page's 3: under twice, it waits.
        let pages = [page(3.0, true), page(5.0, false)];
        let (ins, outs) = select(&pages, 1, 16384.0, KEEP, SWAP, 100);
        assert!(ins.is_empty() && outs.is_empty());
        // The lines in and out go by the bytes read, whatever the asks: a page read 2 KiB a frame
        // and asked a thousand times over does not go in, and a hot one read that little goes back.
        let little = |hot: bool| Candidate { score: 2048.0, rank: 2048.0 * 1000.0, hot };
        let (ins, outs) = select(&[little(false)], 4, 16384.0, KEEP, SWAP, 100);
        assert!(ins.is_empty() && outs.is_empty());
        let (ins, outs) = select(&[little(true)], 4, 16384.0, KEEP, SWAP, 100);
        assert!(ins.is_empty());
        assert_eq!(outs, vec![0]);
    }

    #[test]
    fn the_hottest_pages_go_to_the_card_while_there_is_room() {
        let pages = [c(10.0, false), c(50.0, false), c(30.0, false), c(5.0, false)];
        // Room for two, at least 8 a frame: 50 and 30.
        let (ins, outs) = select(&pages, 2, 8.0, KEEP, SWAP, 100);
        assert_eq!(ins, vec![1, 2]);
        assert!(outs.is_empty());
        // Room for all: 5 is under the line in.
        let (ins, _) = select(&pages, 10, 8.0, KEEP, SWAP, 100);
        assert_eq!(ins, vec![1, 2, 0]);
        // At most one move a look.
        let (ins, _) = select(&pages, 10, 8.0, KEEP, SWAP, 1);
        assert_eq!(ins, vec![1]);
    }

    #[test]
    fn a_hot_page_stays_until_it_is_read_half_the_line_in() {
        // Hot at 6 (under the 8 to go in, over the 4 to stay): stays, nothing moves.
        let (ins, outs) = select(&[c(6.0, true)], 4, 8.0, KEEP, SWAP, 100);
        assert!(ins.is_empty() && outs.is_empty());
        // At 3: goes back.
        let (ins, outs) = select(&[c(3.0, true)], 4, 8.0, KEEP, SWAP, 100);
        assert!(ins.is_empty());
        assert_eq!(outs, vec![0]);
        // A page waiting at 6 does not go in (under 8), whatever the room.
        let (ins, _) = select(&[c(6.0, false)], 4, 8.0, KEEP, SWAP, 100);
        assert!(ins.is_empty());
    }

    #[test]
    fn a_waiting_page_takes_a_hot_ones_place_only_at_twice_its_score() {
        // Full (room 1): 15 against a hot 10 stays out; 25 takes its place.
        let (ins, outs) = select(&[c(10.0, true), c(15.0, false)], 1, 8.0, KEEP, SWAP, 100);
        assert!(ins.is_empty() && outs.is_empty(), "no swap under twice");
        let (ins, outs) = select(&[c(10.0, true), c(25.0, false)], 1, 8.0, KEEP, SWAP, 100);
        assert_eq!((ins, outs), (vec![1], vec![0]));
    }

    #[test]
    fn past_the_room_the_coldest_hot_pages_go_back() {
        let pages = [c(10.0, true), c(40.0, true), c(20.0, true), c(90.0, false)];
        // Room for one: 40 stays, 10 and 20 go (the coldest first); then 90 outscores 40 twice
        // (90 >= 80) and takes its place.
        let (ins, outs) = select(&pages, 1, 8.0, KEEP, SWAP, 100);
        assert_eq!(outs, vec![0, 2, 1]);
        assert_eq!(ins, vec![3]);
        // Room 0 (the texture queue waits): every hot page goes, none comes.
        let (ins, outs) = select(&pages, 0, 8.0, KEEP, SWAP, 100);
        assert!(ins.is_empty());
        assert_eq!(outs.len(), 3);
    }

    #[test]
    fn starved_textures_take_the_pages_room_heap_by_heap() {
        let most = 3 * HEAP_BYTES;
        assert_eq!(yield_after(true, 0, most), HEAP_BYTES);
        assert_eq!(yield_after(true, 3 * HEAP_BYTES, most), most);
        assert_eq!(yield_after(false, HEAP_BYTES, most), HEAP_BYTES - HEAP_BYTES / 4);
        assert_eq!(yield_after(false, 0, most), 0);
    }

    #[test]
    fn the_room_follows_the_card_and_the_texture_queue() {
        const MB: u64 = 1 << 20;
        let (cap, headroom, shed) = (1024 * MB, 500 * MB, 1024);
        let memory = |budget: u64, used: u64| Some([budget * MB, used * MB, 0, 0]);
        // 1,000 MB under the line (10,800 - 500 - 9,300): 16,000 tiles more, capped at 16,384 in all.
        assert_eq!(room_tiles(0, 0, memory(10_800, 9_300), false, cap, headroom, shed), 16_000);
        assert_eq!(room_tiles(1000, 0, memory(10_800, 9_300), false, cap, headroom, shed), 16_384);
        // Spare tiles in the pool's heaps count as room.
        assert_eq!(room_tiles(0, 100, memory(10_800, 10_300), false, cap, headroom, shed), 100);
        // 64 MB over the line: 1,024 tiles fewer than the hot ones now.
        assert_eq!(room_tiles(2000, 0, memory(10_800, 10_364), false, cap, headroom, shed), 976);
        // The texture queue waits: the shed step fewer, wherever the line is.
        assert_eq!(room_tiles(2000, 0, memory(10_800, 5_000), true, cap, headroom, shed), 976);
        assert_eq!(room_tiles(500, 0, memory(10_800, 5_000), true, cap, headroom, shed), 0);
    }

    #[test]
    fn the_card_is_over_or_under_the_line_by_whole_heaps() {
        const MB: u64 = 1 << 20;
        // The line at 4,750: 4,740 used is under it by no whole heap, 4,686 by one, 4,600 by two.
        assert_eq!(heaps_off(4_800 * MB, 4_740 * MB, 50 * MB), (0, 0));
        assert_eq!(heaps_off(4_800 * MB, 4_686 * MB, 50 * MB), (0, 1));
        assert_eq!(heaps_off(4_800 * MB, 4_600 * MB, 50 * MB), (0, 2));
        // 1 MB over it: one heap has to go; 65 MB over: two.
        assert_eq!(heaps_off(4_800 * MB, 4_751 * MB, 50 * MB), (1, 0));
        assert_eq!(heaps_off(4_800 * MB, 4_815 * MB, 50 * MB), (2, 0));
    }

    #[test]
    fn the_heap_whose_pages_are_read_least_closes_and_one_always_stays() {
        // Heap 3: two hot pages read 10 and 20, the rest free; heap 5: two read 5 and 6, the
        // rest free; heap 7 has tiles that are neither (2 free, 1 hot of 1,024); heap 9 closes already.
        let heaps = [(3, HEAP_TILES - 2, false), (5, HEAP_TILES - 2, false), (7, 2, false), (9, 0, true)];
        let pages = [c(10.0, true), c(20.0, true), c(5.0, true), c(6.0, true), c(1.0, true), c(99.0, false)];
        let heap_of = [Some(3), Some(3), Some(5), Some(5), Some(7), None];
        assert_eq!(victims(&heaps, &pages, &heap_of, 1), vec![5]);
        assert_eq!(victims(&heaps, &pages, &heap_of, 2), vec![5, 3]);
        // One open heap stays, whatever is asked.
        assert_eq!(victims(&heaps, &pages, &heap_of, 9), vec![5, 3]);
        assert!(victims(&heaps[..1], &pages, &heap_of, 1).is_empty());
    }
}
