//! Streamed mip levels in ranges of the layer's, and the kept ones (JustCity,
//! `DARNER_LARP_MIPS=2`; nothing here runs without it).
//!
//! After larp (GPL-3.0-or-later, a fork of VIctory): `crates/larp-gpu/src/mips.rs`
//! (the calls a replaced mip function makes: [`hand_out`], [`set_levels`],
//! [`wants_reads`], [`read_into`], [`issued`], [`reads_pending`], [`release`]; a read's
//! bytes counted as they land, `cover`; the kept textures and their names) and
//! `crates/larp-gpu/src/texheap.rs`, `cardmem.rs` (a limit on what is kept, dropped least
//! recently kept first). The title's mip functions that name memory are replaced whole
//! (`darner_hle::larpmips`, after `apps/larp/src/mips.rs`) and ask this module for a range
//! where they asked the title's pager.
//!
//! **What is not larp's.** larp hands out a handle that is no address: a read's bytes pass
//! through a buffer, are detiled and copied into a host texture of the handle's, and the
//! title's view writers are replaced too so that no handle reaches the device. That stands
//! on a resource model this crate does not have (a host texture per change of a handle, a
//! registry of the slots showing it, upload ops drained at each submission). Here a placed
//! texture is a host copy found by the address and description its views name
//! (`crate::resource`'s `texture_at`), filled from the memory at that address by the
//! texture pass. So a range handed out here **is memory**: an address the title places its
//! texture at as it did with its own, written by its reads, viewed by its own view
//! writers, which stand. What the replacement gains is who owns that memory:
//!
//! - **Kept ranges.** A range the title gives back is not freed while the budget holds it
//!   ([`KEPT_MB`]): it is kept under its content's name (the hash of its mip file's path
//!   and the texinfo's index in that file, larp's `Content`, with the range's kind) with
//!   its bytes as the reads left them. Asked again for the same content and level set, the
//!   title gets the same range back and is told to make no read ([`wants_reads`]): the
//!   address and the description of its views are the ones the host copy was made under,
//!   so the copy on the card, if this crate still has it, is shown with no read, no decode
//!   and no upload; if the card's sweep let it go, it is filled again from the kept bytes
//!   with no read.
//! - **Kept levels.** An in-place range whose level set shrinks keeps the dropped levels'
//!   pages, under the same budget; a growth back to levels still there makes no read.
//!
//! **Level sets.** A whole range holds the levels from its first entry on, from offset 0.
//! An in-place range is the texture's full layout, of which the levels from an entry on
//! are resident: a prefix of the range ([`in_place_ends`]; the console lays the smallest
//! levels first). The pages past the prefix are reserved and not committed, and one more
//! block of address space after every range is never committed, so that the texture
//! pass's judgement of the levels held (`crate::texture`: a level whose bytes are all
//! mapped) finds no neighbour's pages where larger levels would lie.
//!
//! **Reads.** A read names its bytes in the range ([`read_into`]) and the storage queue
//! says when a request into them has run ([`landed`], before its status is written): the
//! title's question whether a range can be given back ([`reads_pending`]) is whether a
//! read's bytes are still to land. A range given back with reads still to land is neither
//! kept nor freed until they have (a request writes through a plain pointer).
//!
//! **Locks.** One lock over the ranges, taken by the stream tick (the replaced functions,
//! under the title's mip lock) and by the storage workers ([`landed`], holding no lock of
//! the queue's). The memory calls ([`Memory`]) are made under it; nothing they reach calls
//! back here.
//!
//! **Premises.** What is taken from the title and could be wrong is counted and said once
//! per kind: a value given back that is no range of this module's; a read past its range;
//! a read asked of a change answered from what was kept; bytes that never land.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// The host's page and its allocation granularity (a console 64 KiB page).
const PAGE: u64 = 4096;
const BLOCK: u64 = 65536;

/// What may be kept, in MB, unless `DARNER_LARP_MIPS_KEPT_MB` says (0: nothing is kept,
/// every range is freed as the title gives it back). Not measured: a first value, of the
/// order of the repeats seen (4.8 GB of uploads were repeats in 2.5 minutes of driving on
/// an RTX 4050 6 GB, 2026-12-07; the textures asked ten times or more were 629).
pub const KEPT_MB: u64 = 1024;

/// A read whose bytes have not all landed after this long is taken as landed for the
/// title's question ([`reads_pending`]); its range is still not freed under it.
const READ_STALE_MS: u64 = 10_000;

/// The memory the ranges are made of: the layer's own console memory calls
/// (`darner_hle::larpmips`), so that this crate's books of title memory hold every range
/// as they hold the title's own.
pub trait Memory: Send + Sync {
    /// `len` bytes of address space (a multiple of 64 KiB), none committed; 0: refused.
    fn reserve(&self, len: usize) -> usize;
    /// `[at, at + len)` of a reservation committed, zeroed, readable and writable.
    fn commit(&self, at: usize, len: usize) -> bool;
    /// `[at, at + len)` of a reservation given back to the system, still reserved.
    fn decommit(&self, at: usize, len: usize);
    /// The reservation at `at`, all of it.
    fn release(&self, at: usize, len: usize);
}

/// What a range stands for (larp's `Kind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A level set read whole into a range of its own: the levels from `first` on, from
    /// offset 0.
    Whole,
    /// A texture's in-place memory: the full layout, of which the levels from `first` on
    /// are resident.
    InPlace,
}

/// What names a mip texture's content but its level set (larp's `Content`): the hash of
/// its mip file's path and the texinfo's index in that file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Content {
    pub path: u32,
    pub index: u32,
}

/// A range the title asks for.
#[derive(Clone, Debug)]
pub struct Range {
    pub kind: Kind,
    /// The title's texinfo (its address: a name for what is said).
    pub texinfo: usize,
    /// None where the front end found no file record: the range is never kept.
    pub content: Option<Content>,
    /// The first level entry the range holds once its reads have landed.
    pub first: u32,
    /// The bytes the title asked its allocator for.
    pub size: u64,
    /// In place: per level entry, the bytes of the range the level set from that entry on
    /// needs ([`in_place_ends`]). Whole: empty (the range's size).
    pub ends: Vec<u64>,
}

/// Per level entry of an in-place texture, the bytes from the range's start that the level
/// set from that entry on needs: the furthest end of the entries from it on, each at its
/// `offsets` and of its `pages` (4 KiB units, as the title's class table has them: a finer
/// entry lies further), not past `size`. A texture of several slices has every entry at a
/// stride per slice: all of it, whatever the entry. An entry past the tables needs all.
pub fn in_place_ends(offsets: &[u16], pages: &[u16], entries: u32, slices: u16, size: u64) -> Vec<u64> {
    let mut ends: Vec<u64> = (0..entries as usize)
        .map(|e| match (offsets.get(e), pages.get(e)) {
            (Some(&o), Some(&p)) if slices < 2 => ((u64::from(o) + u64::from(p)) << 12).min(size),
            _ => size,
        })
        .collect();
    for e in (0..ends.len().saturating_sub(1)).rev() {
        ends[e] = ends[e].max(ends[e + 1]);
    }
    ends
}

/// A read asked into a range, until every byte of it has landed.
#[derive(Debug)]
struct Read {
    offset: u64,
    len: u64,
    /// The pieces said landed: disjoint, start to end, those that meet joined.
    landed: BTreeMap<u64, u64>,
    covered: u64,
    since_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// The title's.
    Live,
    /// Given back and kept under its name.
    Kept,
    /// Given back with reads still to land: freed when they have.
    Going,
}

/// What a kept range is found by: its content, its kind and, of a whole range, the level
/// entry its set starts at (an in-place range holds every set of its content). One kept
/// range per content and kind, as at first, lost a texture that goes through three level
/// sets its first each time the third was given back.
type Name = (Content, Kind, u32);

fn name(content: Content, kind: Kind, first: u32) -> Name {
    (content, kind, if kind == Kind::Whole { first } else { 0 })
}

/// What was known of a new range's content when it was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// No range was ever made for it (or it has no name): nothing of it can be anywhere.
    New,
    /// The kept range of this very level set was dropped.
    Dropped,
    /// Seen, at other level sets only (or its range was freed, not kept).
    Other,
}

/// The names and contents remembered at most ([`Model`]'s `seen` and `dropped`).
const REMEMBERED: usize = 1 << 19;

#[derive(Debug)]
struct Record {
    kind: Kind,
    texinfo: usize,
    content: Option<Content>,
    size: u64,
    ends: Vec<u64>,
    /// The address space it has, with the block never committed.
    reserved: u64,
    /// The bytes committed, from its start.
    committed: u64,
    /// The first level entry the title holds in it (or will, its reads landed).
    first: u32,
    /// The first level entry whose bytes are in its memory once no read is open: `first`,
    /// or below it where dropped levels were kept.
    valid: u32,
    /// The change last opened was answered from what was kept: no read is wanted.
    found: bool,
    /// A read into it failed, or its level set shrank under an open read: what it holds
    /// is not kept, and levels below `first` are not taken as there.
    tainted: bool,
    /// New memory was committed for its change last opened and no read was asked into it
    /// yet: what it holds is not what its name says (a class the title reads nothing of).
    unread: bool,
    reads: Vec<Read>,
    state: State,
    /// Its place among what is kept (least recently kept first), while it holds kept
    /// bytes.
    tick: Option<u64>,
    /// What names its bytes as they are ([`Model::stamp`]): a number no other state of any
    /// range has, new whenever its bytes or its pages change; 0 while a read is open or
    /// nothing was read into it.
    stamp: u64,
    /// What was known of its content when it was made.
    origin: Origin,
}

impl Record {
    /// The bytes the level set from `entry` on needs.
    fn need(&self, entry: u32) -> u64 {
        match self.kind {
            Kind::Whole => self.size,
            Kind::InPlace => self.ends.get(entry as usize).copied().unwrap_or(self.size).min(self.size),
        }
    }

    /// Whether every byte its level set needs is in its memory as the title's reads left
    /// it: no read open, nothing tainted or unread, and the pages its level set needs
    /// committed. A growth whose commit failed, a read that failed or has not landed yet
    /// leaves it false (upstream larp-more-better 82a3657, #4020).
    fn complete(&self) -> bool {
        self.reads.is_empty() && !self.tainted && !self.unread && self.committed >= pages(self.need(self.first))
    }

    /// The bytes of it that are kept and not the title's: all it has committed once given
    /// back, the dropped levels' pages while it is live.
    fn kept_bytes(&self) -> u64 {
        match self.state {
            State::Kept => self.committed,
            State::Live => self.committed.saturating_sub(pages(self.need(self.first))),
            State::Going => 0,
        }
    }
}

/// `bytes` in whole host pages.
fn pages(bytes: u64) -> u64 {
    bytes.next_multiple_of(PAGE)
}

/// The counters ([`Model::counts`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Ranges handed out, and those of them answered from a kept range.
    pub handed: u64,
    pub handed_found: u64,
    /// Growths in place, and those of them answered from kept levels.
    pub grown: u64,
    pub grown_found: u64,
    /// Reads asked and their bytes; reads not made for a found change and their bytes.
    pub reads: u64,
    pub read_bytes: u64,
    pub reads_saved: u64,
    pub read_bytes_saved: u64,
    /// Ranges given back: kept, freed at once, left until their reads land.
    pub kept: u64,
    pub freed: u64,
    pub going: u64,
    /// Kept ranges and kept levels dropped for the budget, and their bytes.
    pub dropped: u64,
    pub dropped_bytes: u64,
    /// Kept ranges dropped as another of the same content and level set was given back
    /// (not counted in `dropped`), and their bytes.
    pub replaced: u64,
    pub replaced_bytes: u64,
    /// New ranges read for a content and level set whose kept range had been dropped,
    /// and their bytes: what a larger budget would have answered with no read.
    pub redone: u64,
    pub redone_bytes: u64,
    /// New ranges by what was known of their content ([`Origin`]): never seen, its kept
    /// range dropped, seen at other level sets only.
    pub origins: [u64; 3],
    /// Premises broken (module comment).
    pub premises: u64,
}

/// What a premise that turns out wrong is.
#[derive(Clone, Copy, Debug)]
enum Premise {
    /// A value used as a range that is none of this module's, or one given back already.
    Unknown,
    /// A read past its range, or of a range that could not be committed there.
    Outside,
    /// A read asked of a change answered from what was kept.
    KeptRead,
    /// Bytes that did not land in time, or a range given back with reads still to land.
    Unlanded,
    /// The system gave no memory.
    NoMemory,
}

static SAID: [AtomicBool; 5] = [const { AtomicBool::new(false) }; 5];

/// The ranges and what is kept of them. No state but its own and the memory it is given:
/// the tests drive it with memory that only counts.
pub struct Model {
    /// By their start.
    records: BTreeMap<usize, Record>,
    /// The kept range of a content and kind.
    by_name: HashMap<Name, usize>,
    /// Every range of a content, whatever its state.
    by_content: HashMap<Content, Vec<usize>>,
    /// Contents a range was ever made for, and the names whose kept range was dropped
    /// (each bounded: forgotten whole when full).
    seen: HashSet<Content>,
    dropped: HashSet<Name>,
    /// The ranges live, kept and going.
    states: [usize; 3],
    live_log: Vec<(usize, bool)>,
    /// What holds kept bytes, least recently kept first: by when, the range.
    lru: BTreeMap<u64, usize>,
    tick: u64,
    kept_bytes: u64,
    budget: u64,
    counts: Counts,
    /// The last stamp given ([`Record::stamp`]).
    serial: u64,
    /// Reads asked and not landed, of every range.
    open: u64,
}

impl Model {
    /// With `budget` bytes that may be kept.
    pub fn new(budget: u64) -> Self {
        Model {
            records: BTreeMap::new(),
            by_name: HashMap::new(),
            by_content: HashMap::new(),
            seen: HashSet::new(),
            dropped: HashSet::new(),
            states: [0; 3],
            live_log: Vec::new(),
            lru: BTreeMap::new(),
            tick: 0,
            kept_bytes: 0,
            budget,
            serial: 0,
            counts: Counts::default(),
            open: 0,
        }
    }

    pub fn counts(&self) -> Counts {
        self.counts
    }

    /// The bytes kept now, and the ranges live, kept and going.
    pub fn held(&self) -> (u64, [usize; 3]) {
        (self.kept_bytes, self.states)
    }

    /// The ranges that became the title's (true) or stopped being it since the last
    /// call, in order: for the set asked with no lock of the model's ([`is_range`]).
    pub fn live_changes(&mut self) -> Vec<(usize, bool)> {
        std::mem::take(&mut self.live_log)
    }

    fn premise(&mut self, kind: Premise, what: impl FnOnce() -> String) {
        self.counts.premises += 1;
        if !SAID[kind as usize].swap(true, Relaxed) {
            tracing::warn!("larp mips (DARNER_LARP_MIPS=2): {}", what());
        }
    }

    /// `at`'s record changed by `f`, with the books of what is kept after it: its bytes,
    /// and its place among the kept (the most recent when it has just come to hold some).
    fn change<R>(&mut self, at: usize, f: impl FnOnce(&mut Record) -> R) -> Option<R> {
        let r = self.records.get_mut(&at)?;
        let before = r.kept_bytes();
        let was = r.state;
        let out = f(r);
        let after = r.kept_bytes();
        if r.state != was {
            self.states[was as usize] -= 1;
            self.states[r.state as usize] += 1;
            if was == State::Live || r.state == State::Live {
                self.live_log.push((at, r.state == State::Live));
            }
        }
        self.kept_bytes = self.kept_bytes - before + after;
        if after == 0 {
            if let Some(tick) = r.tick.take() {
                self.lru.remove(&tick);
            }
        } else if r.tick.is_none() || after > before {
            if let Some(tick) = r.tick.take() {
                self.lru.remove(&tick);
            }
            self.tick += 1;
            r.tick = Some(self.tick);
            self.lru.insert(self.tick, at);
        }
        Some(out)
    }

    /// The record at `at` goes and its memory with it.
    fn free(&mut self, at: usize, memory: &dyn Memory) {
        let _ = self.change(at, |r| r.state = State::Going);
        if let Some(r) = self.records.remove(&at) {
            self.states[State::Going as usize] -= 1;
            self.open -= r.reads.len() as u64;
            if let Some(content) = r.content {
                let name = name(content, r.kind, r.first);
                if self.by_name.get(&name) == Some(&at) {
                    self.by_name.remove(&name);
                }
                if let Some(all) = self.by_content.get_mut(&content) {
                    all.retain(|&other| other != at);
                    if all.is_empty() {
                        self.by_content.remove(&content);
                    }
                }
            }
            memory.release(at, r.reserved as usize);
        }
    }

    /// Drops what is kept, least recently kept first, until it fits `budget`: a kept
    /// range is freed, a live range's dropped levels are decommitted.
    fn trim(&mut self, budget: u64, memory: &dyn Memory) {
        while self.kept_bytes > budget {
            let Some((_, &at)) = self.lru.iter().next() else { break };
            let Some(r) = self.records.get(&at) else {
                // (Not reached: a record leaves the list with its bytes.)
                self.lru.pop_first();
                continue;
            };
            self.counts.dropped += 1;
            self.counts.dropped_bytes += r.kept_bytes();
            if r.state == State::Kept
                && let Some(content) = r.content
            {
                if self.dropped.len() >= REMEMBERED {
                    self.dropped.clear();
                }
                self.dropped.insert(name(content, r.kind, r.first));
            }
            if r.state == State::Kept {
                self.free(at, memory);
            } else {
                self.serial += 1;
                let serial = self.serial;
                let _ = self.change(at, |r| {
                    let keep = pages(r.need(r.first));
                    if r.committed > keep {
                        memory.decommit(at + keep as usize, (r.committed - keep) as usize);
                        r.committed = keep;
                        // (Its pages changed: what was learnt of more of it is void.)
                        if r.stamp != 0 {
                            r.stamp = serial;
                        }
                    }
                    r.valid = r.first;
                });
            }
        }
    }

    /// A range for `range`, never one the title holds: the kept one of its content and
    /// level set if there is one (then [`Model::wants_reads`] is false until
    /// [`Model::issued`]), else new memory. 0: the system gave none.
    pub fn hand_out(&mut self, range: &Range, memory: &dyn Memory) -> usize {
        if let Some(at) = self.hand_out_kept(range) {
            return at;
        }
        let (reserved, need) = Self::sizes(range);
        let take = |memory: &dyn Memory| {
            let at = memory.reserve(reserved as usize);
            if at != 0 && !memory.commit(at, need as usize) {
                memory.release(at, reserved as usize);
                return 0;
            }
            at
        };
        let mut at = take(memory);
        if at == 0 {
            // What is kept goes first, then once more.
            self.trim(0, memory);
            at = take(memory);
        }
        self.place(range, at)
    }

    /// The address space a new range for `range` reserves, and the bytes it commits at
    /// once ([`Model::place`]).
    pub fn sizes(range: &Range) -> (u64, u64) {
        let need = match range.kind {
            Kind::Whole => range.size,
            Kind::InPlace => range.ends.get(range.first as usize).copied().unwrap_or(range.size).min(range.size),
        };
        (range.size.max(1).next_multiple_of(BLOCK) + BLOCK, pages(need))
    }

    /// Drops all that is kept (no memory for a new range).
    pub fn trim_all(&mut self, memory: &dyn Memory) {
        self.trim(0, memory);
    }

    /// The first half of [`Model::hand_out`]: the kept range of `range`'s content and
    /// level set, the title's again; None: new memory is wanted ([`Model::sizes`], then
    /// [`Model::place`]). The halves are apart so that the memory is asked of the system
    /// with no lock of this module's held (the storage workers waited 1.0 to 1.3 s in
    /// every 10 s for it, RTX 4050, 2026-12-07).
    pub fn hand_out_kept(&mut self, range: &Range) -> Option<usize> {
        self.counts.handed += 1;
        let kept = range.content.and_then(|c| self.by_name.get(&name(c, range.kind, range.first)).copied());
        if let Some(at) = kept
            && let Some(r) = self.records.get(&at)
            && r.state == State::Kept
            && r.size == range.size
            && r.ends == range.ends
            && match range.kind {
                Kind::Whole => r.first == range.first,
                Kind::InPlace => r.valid <= range.first,
            }
        {
            self.counts.handed_found += 1;
            if let Some(content) = range.content {
                self.by_name.remove(&name(content, range.kind, range.first));
            }
            let _ = self.change(at, |r| {
                r.state = State::Live;
                r.texinfo = range.texinfo;
                r.first = range.first;
                r.found = true;
            });
            return Some(at);
        }
        None
    }

    /// The second half of [`Model::hand_out`]: new memory at `at`, reserved and committed
    /// as [`Model::sizes`] says, is the range for `range` (0: the system gave none, said).
    /// Returns `at`.
    pub fn place(&mut self, range: &Range, at: usize) -> usize {
        let (reserved, need) = Self::sizes(range);
        let origin = match range.content {
            None => Origin::New,
            Some(content) if self.dropped.remove(&name(content, range.kind, range.first)) => {
                if at != 0 {
                    self.counts.redone += 1;
                    self.counts.redone_bytes += need;
                }
                Origin::Dropped
            }
            Some(content) if self.seen.contains(&content) => Origin::Other,
            Some(_) => Origin::New,
        };
        let record = Record {
            kind: range.kind,
            texinfo: range.texinfo,
            content: range.content,
            size: range.size,
            ends: range.ends.clone(),
            reserved,
            committed: need,
            first: range.first,
            valid: range.first,
            found: false,
            tainted: false,
            unread: true,
            reads: Vec::new(),
            state: State::Live,
            tick: None,
            stamp: 0,
            origin,
        };
        if at == 0 {
            let (size, texinfo) = (range.size, range.texinfo);
            self.premise(Premise::NoMemory, || format!("no memory for a range of {size:#x} bytes (texinfo {texinfo:#x})"));
            return 0;
        }
        if let Some(content) = range.content {
            if self.seen.len() >= REMEMBERED {
                self.seen.clear();
            }
            self.seen.insert(content);
            self.by_content.entry(content).or_default().push(at);
        }
        self.counts.origins[origin as usize] += 1;
        self.states[State::Live as usize] += 1;
        self.live_log.push((at, true));
        self.records.insert(at, record);
        at
    }

    /// What names the bytes of the range that holds `at` as they are now, for one who
    /// learnt something of them (`crate::texture::unchanged`: what their digest is): the
    /// same number later says they are the same bytes, with no look at them. 0: not known
    /// to hold still (no range the title holds there, a read into it open, nothing read
    /// into it, a read that failed). The premise is the one what is kept stands on: a
    /// range's bytes change by the reads asked through [`Model::read_into`] alone.
    pub fn stamp(&self, at: usize) -> u64 {
        match self.records.range(..=at).next_back() {
            Some((&start, r))
                if ((at - start) as u64) < r.reserved
                    && r.state == State::Live
                    && r.complete() =>
            {
                r.stamp
            }
            _ => 0,
        }
    }

    /// Whether the range holding `at` holds every byte its level set needs
    /// ([`Record::complete`]); None: no range there.
    pub fn complete(&self, at: usize) -> Option<bool> {
        let (&start, r) = self.records.range(..=at).next_back()?;
        (((at - start) as u64) < r.reserved).then(|| r.complete())
    }

    /// The other ranges that hold levels of the content of the range at `at`, their bytes
    /// whole (the title's or kept, no read open), the one with the most levels first:
    /// where a copy of the same picture may be on the card while this one's is not yet
    /// (`crate::descriptor::noneutral::prior_view`).
    pub fn siblings(&self, at: usize) -> Vec<usize> {
        let Some(content) = self.records.get(&at).and_then(|r| r.content) else {
            return Vec::new();
        };
        let mut found: Vec<(u32, usize)> = self
            .by_content
            .get(&content)
            .into_iter()
            .flatten()
            .filter(|&&other| other != at)
            .filter_map(|&other| {
                let r = self.records.get(&other)?;
                (r.state != State::Going && r.complete() && r.stamp != 0).then_some((r.first, other))
            })
            .collect();
        found.sort_unstable();
        found.into_iter().map(|(_, other)| other).collect()
    }

    /// What was known of the content of the range at `at` when it was made; None: no
    /// range there.
    pub fn origin(&self, at: usize) -> Option<Origin> {
        self.records.get(&at).map(|r| r.origin)
    }

    /// Whether `at` is a range the title holds.
    pub fn is_range(&self, at: usize) -> bool {
        self.records.get(&at).is_some_and(|r| r.state == State::Live)
    }

    /// The live record at `at`, or the premise said.
    fn live(&mut self, at: usize, what: &str) -> bool {
        if self.is_range(at) {
            return true;
        }
        self.premise(Premise::Unknown, || format!("{what}({at:#x}): no range the title holds"));
        false
    }

    /// The in-place range's level set becomes the levels from entry `first` on. Fewer
    /// entries than it holds (a growth): answered from kept levels if they are all there
    /// (no read wanted), else the pages are committed and the reads follow. More (a
    /// drop): the dropped levels' pages are kept while the budget holds them.
    pub fn set_levels(&mut self, at: usize, first: u32, memory: &dyn Memory) {
        if !self.live(at, "set_levels") {
            return;
        }
        let mut grown = None;
        let mut refused = false;
        let _ = self.change(at, |r| {
            if r.kind != Kind::InPlace || first == r.first {
                return;
            }
            if first < r.first {
                let found = r.valid <= first && !r.tainted && !r.unread && r.reads.is_empty();
                if !found {
                    let need = pages(r.need(first)).min(r.reserved - BLOCK);
                    if need > r.committed {
                        if memory.commit(at + r.committed as usize, (need - r.committed) as usize) {
                            r.committed = need;
                        } else {
                            refused = true;
                            r.tainted = true;
                        }
                    }
                    // The levels are not there when their pages could not be committed:
                    // `valid` stays where it was and the range is not taken as whole.
                    if !r.tainted {
                        r.valid = first;
                    }
                    r.unread = true;
                    r.stamp = 0;
                }
                r.found = found;
                grown = Some(found);
            } else {
                // Levels dropped under a read still to land are not taken as there.
                if !r.reads.is_empty() || r.unread {
                    r.tainted = true;
                }
                r.found = false;
            }
            r.first = first;
        });
        if let Some(found) = grown {
            self.counts.grown += 1;
            self.counts.grown_found += u64::from(found);
        }
        if refused {
            self.premise(Premise::NoMemory, || format!("no memory for more levels of the range at {at:#x}"));
        }
        self.trim(self.budget, memory);
    }

    /// Whether the front end makes the storage reads of the range's change last opened.
    pub fn wants_reads(&self, at: usize) -> bool {
        self.records.get(&at).is_none_or(|r| !r.found)
    }

    /// A read of `len` bytes was not made for a found change.
    pub fn not_read(&mut self, len: u64) {
        self.counts.reads_saved += 1;
        self.counts.read_bytes_saved += len;
    }

    /// The destination of a read of `len` bytes at `offset` of the range: its memory
    /// there, committed. None: no such memory (said); the front end makes no read.
    pub fn read_into(&mut self, at: usize, offset: u64, len: u64, now_ms: u64, memory: &dyn Memory) -> Option<usize> {
        if !self.live(at, "read_into") {
            return None;
        }
        self.counts.reads += 1;
        self.counts.read_bytes += len;
        let (mut found, mut pushed) = (false, false);
        let ok = self.change(at, |r| {
            found = r.found;
            let end = pages(offset.saturating_add(len));
            if end > r.reserved - BLOCK {
                return false;
            }
            if end > r.committed {
                if !memory.commit(at + r.committed as usize, (end - r.committed) as usize) {
                    return false;
                }
                r.committed = end;
            }
            r.unread = false;
            if len != 0 {
                r.stamp = 0;
            }
            if r.kind == Kind::InPlace && offset == 0 && len >= r.need(r.first) {
                // A read of the whole level set from the start replaces every byte of it:
                // what a failed read or a failed growth left tainted or unread is repaired
                // once it lands (upstream larp-more-better 82a3657, #4020).
                r.tainted = false;
                r.valid = r.first;
            }
            if len != 0 {
                r.reads.push(Read { offset, len, landed: BTreeMap::new(), covered: 0, since_ms: now_ms });
                pushed = true;
            }
            true
        });
        self.open += u64::from(pushed);
        if found {
            self.premise(Premise::KeptRead, || format!("read_into({at:#x}, {offset:#x}, {len:#x}) of a change answered from what was kept"));
        }
        if ok != Some(true) {
            self.premise(Premise::Outside, || format!("a read {offset:#x}+{len:#x} of the range at {at:#x} runs past it: not made"));
            return None;
        }
        Some(at + offset as usize)
    }

    /// Every read of the range's open change has been asked for.
    pub fn issued(&mut self, at: usize) {
        if self.live(at, "issued") {
            let _ = self.change(at, |r| r.found = false);
        }
    }

    /// Whether a read into the range is still to land. A read asked longer ago than the
    /// limit is said and taken as landed.
    pub fn reads_pending(&mut self, at: usize, now_ms: u64) -> bool {
        let Some(r) = self.records.get(&at) else {
            self.premise(Premise::Unknown, || format!("reads_pending({at:#x}): no range"));
            return false;
        };
        let fresh = r.reads.iter().any(|read| now_ms.saturating_sub(read.since_ms) < READ_STALE_MS);
        if !fresh && !r.reads.is_empty() {
            let n = r.reads.len();
            self.premise(Premise::Unlanded, || {
                format!("{n} reads into the range at {at:#x} have not landed after {READ_STALE_MS} ms: taken as landed for the title's question")
            });
        }
        fresh
    }

    /// A storage request into `[into, into + len)` has run, `ok` or failed. Returns
    /// whether it named a range's memory.
    pub fn landed(&mut self, into: usize, len: usize, ok: bool, memory: &dyn Memory) -> bool {
        self.serial += 1;
        let serial = self.serial;
        let Some((&at, r)) = self.records.range_mut(..=into).next_back() else { return false };
        if into as u64 >= at as u64 + r.reserved {
            return false;
        }
        let (from, to) = ((into - at) as u64, (into - at) as u64 + len as u64);
        let before = r.reads.len();
        if ok {
            for read in &mut r.reads {
                let (a, b) = (from.max(read.offset), to.min(read.offset + read.len));
                if a < b {
                    read.covered += cover(&mut read.landed, a, b);
                }
            }
            r.reads.retain(|read| read.covered < read.len);
        } else {
            // A failed request's bytes never land: the reads it named are over, and what
            // the range holds is not what its name says.
            r.tainted = true;
            r.reads.retain(|read| to <= read.offset || from >= read.offset + read.len);
        }
        let ended = (before - r.reads.len()) as u64;
        // Its bytes changed; they hold still once nothing more is to land and the level
        // set is all there.
        if r.complete() {
            r.valid = r.first;
            r.stamp = serial;
        } else {
            r.stamp = 0;
        }
        let gone = r.state == State::Going && r.reads.is_empty();
        self.open -= ended;
        if gone {
            self.counts.freed += 1;
            self.free(at, memory);
        }
        true
    }

    /// The range is the title's no longer: kept under its name if it has one, holds what
    /// its reads brought and the budget is not 0; left until its reads land if some are
    /// open; else freed.
    pub fn release(&mut self, at: usize, memory: &dyn Memory) {
        if !self.live(at, "release") {
            return;
        }
        let Some(r) = self.records.get(&at) else { return };
        if !r.reads.is_empty() {
            self.counts.going += 1;
            let _ = self.change(at, |r| r.state = State::Going);
            self.premise(Premise::Unlanded, || format!("the range at {at:#x} was given back with reads still to land: freed when they have"));
            return;
        }
        let kept_as = r.content.filter(|_| r.complete() && self.budget != 0).map(|c| name(c, r.kind, r.first));
        let Some(kept_as) = kept_as else {
            self.counts.freed += 1;
            return self.free(at, memory);
        };
        // One kept range of a name: the one given back last.
        if let Some(old) = self.by_name.insert(kept_as, at) {
            self.counts.replaced += 1;
            self.counts.replaced_bytes += self.records.get(&old).map_or(0, Record::kept_bytes);
            self.free(old, memory);
            self.by_name.insert(kept_as, at);
        }
        self.counts.kept += 1;
        let _ = self.change(at, |r| {
            r.state = State::Kept;
            r.found = false;
        });
        self.trim(self.budget, memory);
    }
}

/// Adds `[from, to)` to `landed` (disjoint ranges, start to end), joined with those it
/// meets or touches: the bytes it adds to those covered (a byte two requests bring counts
/// once). After larp's `cover`.
fn cover(landed: &mut BTreeMap<u64, u64>, from: u64, to: u64) -> u64 {
    let joined: Vec<(u64, u64)> = landed.range(..=to).rev().take_while(|&(_, &end)| end >= from).map(|(&s, &e)| (s, e)).collect();
    let (mut start, mut end, mut before) = (from, to, 0);
    for (s, e) in joined {
        landed.remove(&s);
        before += e - s;
        start = start.min(s);
        end = end.max(e);
    }
    landed.insert(start, end);
    end - start - before
}

/// Address space the ranges are cut from (`darner_hle::larpmips`' memory): the free
/// pieces of one reservation, by their start, handed out first fit and joined again when
/// given back. A reservation of the system's own per range made each hand-out walk every
/// region of the title's window for a place (27 to 37 ms each in the first run with the
/// switch, 2026-12-07, and longer with every range: the stream tick stood for seconds
/// under the title's mip lock and this module's, and streaming crawled); cut from one
/// reservation, a range costs no walk.
#[derive(Debug, Default)]
pub struct Space {
    free: BTreeMap<usize, usize>,
}

impl Space {
    /// `[base, base + len)`, all free.
    pub fn new(base: usize, len: usize) -> Self {
        Space { free: BTreeMap::from([(base, len)]) }
    }

    /// `len` bytes of it, from the first free piece that holds them.
    pub fn take(&mut self, len: usize) -> Option<usize> {
        let (&at, &had) = self.free.iter().find(|&(_, &had)| had >= len)?;
        self.free.remove(&at);
        if had > len {
            self.free.insert(at + len, had - len);
        }
        Some(at)
    }

    /// `[at, at + len)` is free again, joined with the free pieces it touches.
    pub fn give(&mut self, at: usize, len: usize) {
        let (mut start, mut end) = (at, at + len);
        if let Some((&before, &had)) = self.free.range(..at).next_back()
            && before + had == at
        {
            self.free.remove(&before);
            start = before;
        }
        if let Some(had) = self.free.remove(&end) {
            end += had;
        }
        self.free.insert(start, end - start);
    }

    /// The free bytes and the pieces they are in.
    pub fn free(&self) -> (usize, usize) {
        (self.free.values().sum(), self.free.len())
    }
}

// ---------------------------------------------------------------------------
// The one model of the process, and the memory it is made of.

static MEMORY: OnceLock<&'static dyn Memory> = OnceLock::new();
static MODEL: Mutex<Option<Model>> = Mutex::new(None);
/// The ranges the title holds, by their start: what [`is_range`] asks, with no wait for
/// the model (the title's functions ask it of every memory they are handed, some 150,000
/// takings of the model's lock in 10 s with the other questions; RTX 4050, 2026-12-07).
/// Written under the model's lock, before it is let go.
static LIVE: std::sync::RwLock<Option<HashSet<usize>>> = std::sync::RwLock::new(None);
static ON: AtomicBool = AtomicBool::new(false);
/// Reads asked and not landed: with none, a storage request names no range.
static OPEN: AtomicU64 = AtomicU64::new(0);

/// Where the time goes, for the line ([`say`]): per memory call (reserve, commit, decommit,
/// release) the calls, their nanoseconds and the longest; then the same of the waits for
/// this module's lock by the stream tick's calls and by the storage workers' ([`landed`]),
/// and of the lock's holds.
static TIMES: [[AtomicU64; 3]; 7] = [const { [const { AtomicU64::new(0) }; 3] }; 7];
const WAIT_TICK: usize = 4;
const WAIT_WORKER: usize = 5;
const HELD: usize = 6;
/// When the line was last said (the layer's clock, ms).
static SAID_MS: AtomicU64 = AtomicU64::new(0);

fn timed<R>(what: usize, f: impl FnOnce() -> R) -> R {
    let started = std::time::Instant::now();
    let out = f();
    let ns = started.elapsed().as_nanos() as u64;
    TIMES[what][0].fetch_add(1, Relaxed);
    TIMES[what][1].fetch_add(ns, Relaxed);
    TIMES[what][2].fetch_max(ns, Relaxed);
    out
}

/// The memory, each call clocked.
struct Clocked(&'static dyn Memory);

impl Memory for Clocked {
    fn reserve(&self, len: usize) -> usize {
        timed(0, || self.0.reserve(len))
    }
    fn commit(&self, at: usize, len: usize) -> bool {
        timed(1, || self.0.commit(at, len))
    }
    fn decommit(&self, at: usize, len: usize) {
        timed(2, || self.0.decommit(at, len))
    }
    fn release(&self, at: usize, len: usize) {
        timed(3, || self.0.release(at, len))
    }
}

/// The budget of what is kept, in bytes (`DARNER_LARP_MIPS_KEPT_MB`, [`KEPT_MB`]).
fn budget() -> u64 {
    std::env::var("DARNER_LARP_MIPS_KEPT_MB").ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(KEPT_MB) << 20
}

/// Turns the ranges on, made of `memory` (before any title thread runs; the first call's
/// memory stays).
pub fn start(memory: &'static dyn Memory) {
    let _ = MEMORY.set(memory);
    let budget = budget();
    MODEL.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(|| Model::new(budget));
    ON.store(true, Relaxed);
    tracing::info!(
        "larp mips (DARNER_LARP_MIPS=2): mip levels live in ranges of the layer's; up to {} MB of ranges and levels the title gives back are kept (DARNER_LARP_MIPS_KEPT_MB)",
        budget >> 20
    );
}

/// Whether [`start`] ran.
pub fn on() -> bool {
    ON.load(Relaxed)
}

/// The memory under the model's lock: what the model lets go of is given back to the
/// system once the lock is let go ([`with_from`]). A range let go is in no book of the
/// model's any more and its address space is no one's until the system has it back, so
/// nothing can name it meanwhile. (Decommits of a live range's dropped levels stay under
/// the lock: a growth of that range could commit the same pages again before a late one.)
struct Later<'a> {
    memory: &'a Clocked,
    gone: Mutex<Vec<(usize, usize)>>,
}

impl Memory for Later<'_> {
    fn reserve(&self, len: usize) -> usize {
        self.memory.reserve(len)
    }
    fn commit(&self, at: usize, len: usize) -> bool {
        self.memory.commit(at, len)
    }
    fn decommit(&self, at: usize, len: usize) {
        self.memory.decommit(at, len)
    }
    fn release(&self, at: usize, len: usize) {
        self.gone.lock().unwrap_or_else(|e| e.into_inner()).push((at, len));
    }
}

fn with_from<R>(who: usize, f: impl FnOnce(&mut Model, &dyn Memory) -> R) -> Option<R> {
    let memory = Clocked(*MEMORY.get()?);
    let later = Later { memory: &memory, gone: Mutex::new(Vec::new()) };
    let out = {
        let mut model = timed(who, || MODEL.lock().unwrap_or_else(|e| e.into_inner()));
        let model = model.as_mut()?;
        let out = timed(HELD, || f(model, &later));
        OPEN.store(model.open, Relaxed);
        let changes = model.live_changes();
        if !changes.is_empty() {
            let mut live = LIVE.write().unwrap_or_else(|e| e.into_inner());
            for (at, is) in changes {
                if is {
                    live.get_or_insert_with(HashSet::new).insert(at);
                } else if let Some(live) = live.as_mut() {
                    live.remove(&at);
                }
            }
        }
        say(model);
        out
    };
    for (at, len) in later.gone.into_inner().unwrap_or_else(|e| e.into_inner()) {
        memory.release(at, len);
    }
    Some(out)
}

fn with<R>(f: impl FnOnce(&mut Model, &dyn Memory) -> R) -> Option<R> {
    with_from(WAIT_TICK, f)
}

/// Every 10 s in which something was asked: the counts since the start, and where the
/// time went since the last line.
fn say(m: &Model) {
    let now = crate::host::now_ms();
    let last = SAID_MS.load(Relaxed);
    if now.saturating_sub(last) < 10_000 || SAID_MS.compare_exchange(last, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let c = m.counts();
    let (kept, [live, held, going]) = m.held();
    tracing::info!(
        "larp mips (DARNER_LARP_MIPS=2), since the start: {} ranges handed out, {} of them kept ones; {} growths in place, {} from kept levels; {} reads ({} MB), {} not made ({} MB); given back: {} kept, {} freed, {} with reads to land; {} dropped for the budget ({} MB); now {live} live, {held} kept, {going} going, {} MB kept, {} reads to land; {} premises broken",
        c.handed,
        c.handed_found,
        c.grown,
        c.grown_found,
        c.reads,
        c.read_bytes >> 20,
        c.reads_saved,
        c.read_bytes_saved >> 20,
        c.kept,
        c.freed,
        c.going,
        c.dropped,
        c.dropped_bytes >> 20,
        kept >> 20,
        m.open,
        c.premises
    );
    // Calls, milliseconds together, the longest in milliseconds.
    let t: Vec<(u64, f64, f64)> =
        TIMES.iter().map(|t| (t[0].swap(0, Relaxed), t[1].swap(0, Relaxed) as f64 / 1e6, t[2].swap(0, Relaxed) as f64 / 1e6)).collect();
    tracing::info!(
        "larp mips times (DARNER_LARP_MIPS=2), since the last line: memory reserved {} times in {:.1} ms (longest {:.2}), committed {} in {:.1} ms ({:.2}), decommitted {} in {:.1} ms ({:.2}), released {} in {:.1} ms ({:.2}); the ranges' lock waited for by the stream tick {} times, {:.1} ms (longest {:.2}), by the storage workers {} times, {:.1} ms (longest {:.2}); held {} times, {:.1} ms (longest {:.2})",
        t[0].0,
        t[0].1,
        t[0].2,
        t[1].0,
        t[1].1,
        t[1].2,
        t[2].0,
        t[2].1,
        t[2].2,
        t[3].0,
        t[3].1,
        t[3].2,
        t[4].0,
        t[4].1,
        t[4].2,
        t[5].0,
        t[5].1,
        t[5].2,
        t[6].0,
        t[6].1,
        t[6].2
    );
    let l = |i: usize| LOOKS[i].load(Relaxed);
    let k = |i: usize| CLASSES[i].load(Relaxed);
    tracing::info!(
        "larp mips looks (DARNER_LARP_MIPS=2), since the start: {} looks at whether a range's host copy holds its bytes answered with no read of them ({} MB), {} that read them ({} MB); {} digests learnt at an upload; {} waiting slots shown the copy of the range their texture's other levels are in; {} slots written with a texture whose copy holds its range's bytes put first for the next pass ({} taken at the front of one); waiting slots with no copy to show: {} no range of the layer's, {} whose own copy holds other bytes, {} with other ranges of the content but no filled copy of them, {} with a copy the view cannot be made of, {} of a content never seen (first residency), {} whose kept range was dropped, {} seen before at other level sets only, {} not known; new ranges: {} of a content never seen, {} read again after their kept range was dropped ({} MB), {} of another level set; {} kept ranges replaced by a newer one of their name ({} MB)",
        l(0),
        l(1) >> 20,
        l(2),
        l(3) >> 20,
        l(4),
        l(5),
        l(6),
        l(7),
        k(0),
        k(1),
        k(2),
        k(3),
        k(4),
        k(5),
        k(6),
        k(7),
        c.origins[0],
        c.redone,
        c.redone_bytes >> 20,
        c.origins[2],
        c.replaced,
        c.replaced_bytes >> 20
    );
}

/// [`Model::hand_out`], its memory asked of the system with the lock let go
/// ([`Model::hand_out_kept`]).
pub fn hand_out(range: &Range) -> usize {
    if let Some(at) = with(|m, _| m.hand_out_kept(range)).flatten() {
        return at;
    }
    let Some(memory) = MEMORY.get() else { return 0 };
    let memory = Clocked(*memory);
    let (reserved, need) = Model::sizes(range);
    let take = || {
        let at = memory.reserve(reserved as usize);
        if at != 0 && !memory.commit(at, need as usize) {
            memory.release(at, reserved as usize);
            return 0;
        }
        at
    };
    let mut at = take();
    if at == 0 {
        // What is kept goes first, then once more.
        with(|m, memory| m.trim_all(memory));
        at = take();
    }
    with(|m, _| m.place(range, at)).unwrap_or(0)
}

/// The model for a question the texture pass asks, if its lock is free: the askers hold
/// locks of their own (a slot's, the staging buffers'), and the model's holder calls the
/// system's memory, which tells this crate's books; one who waited here could wait for
/// good. Not got: as if nothing were known (the pass reads the memory, as without this).
fn peek<R>(f: impl FnOnce(&Model) -> R) -> Option<R> {
    use std::sync::TryLockError;
    let model = match MODEL.try_lock() {
        Ok(model) => model,
        Err(TryLockError::Poisoned(e)) => e.into_inner(),
        Err(TryLockError::WouldBlock) => return None,
    };
    model.as_ref().map(f)
}

/// [`Model::stamp`] (0 too while the ranges are off, or their lock is held).
pub fn stamp(at: usize) -> u64 {
    peek(|m| m.stamp(at)).unwrap_or(0)
}

/// [`Model::complete`]: whether the range at `at` holds every byte its level set needs.
/// None: no range there, or the model's lock is held.
pub fn complete(at: usize) -> Option<bool> {
    peek(|m| m.complete(at)).flatten()
}

/// [`Model::siblings`].
pub fn siblings(at: usize) -> Vec<usize> {
    peek(|m| m.siblings(at)).unwrap_or_default()
}

/// [`Model::origin`], and whether the range has siblings; None: no range at `at`, or the
/// model's lock is held.
pub fn origin(at: usize) -> Option<(Origin, bool)> {
    peek(|m| m.origin(at).map(|origin| (origin, !m.siblings(at).is_empty()))).flatten()
}

/// What the texture pass was spared (`crate::texture::unchanged`,
/// `crate::descriptor::noneutral::prior_view`), since the start: looks answered by a
/// range's stamp with no read of its memory, and their bytes; looks that read it, and
/// their bytes; digests learnt at an upload; waiting slots shown the copy of the range
/// their texture's other levels are in.
pub(crate) static LOOKS: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

/// Waiting slots of placed textures no copy could be shown for ([`LOOKS`]' asker), by
/// why: the memory is no range of the layer's; the texture's own copy holds other bytes
/// (new bytes read into a range at an address used before, or not looked at yet); other
/// ranges of the content are there but none has a filled copy on the card (let go by
/// the card's rule, or never shown); they have one the view cannot be made of; no other
/// range and the content never seen (a first residency: nothing can be shown); no other
/// range, this set's kept range was dropped; no other range, seen before at other sets;
/// not known (the model's lock was held).
pub(crate) static CLASSES: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

/// [`Model::is_range`], asked of the set kept beside the model ([`LIVE`]).
pub fn is_range(at: usize) -> bool {
    LIVE.read().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|live| live.contains(&at))
}

/// [`Model::set_levels`].
pub fn set_levels(at: usize, first: u32) {
    with(|m, memory| m.set_levels(at, first, memory));
}

/// [`Model::wants_reads`].
pub fn wants_reads(at: usize) -> bool {
    with(|m, _| m.wants_reads(at)).unwrap_or(true)
}

/// [`Model::not_read`].
pub fn not_read(len: u64) {
    with(|m, _| m.not_read(len));
}

/// [`Model::read_into`]: the address, or 0.
pub fn read_into(at: usize, offset: u64, len: u64) -> usize {
    with(|m, memory| m.read_into(at, offset, len, crate::host::now_ms(), memory)).flatten().unwrap_or(0)
}

/// [`Model::issued`].
pub fn issued(at: usize) {
    with(|m, _| m.issued(at));
}

/// [`Model::reads_pending`]. With no read open anywhere, none is into this range: not
/// asked of the model (the title asks of every waiting entry at every tick).
pub fn reads_pending(at: usize) -> bool {
    OPEN.load(Relaxed) != 0 && with(|m, _| m.reads_pending(at, crate::host::now_ms())).unwrap_or(false)
}

/// [`Model::release`].
pub fn release(at: usize) {
    with(|m, memory| m.release(at, memory));
}

/// A storage request whose destination is the plain address `into` has run
/// (`darner_hle`'s storage queue, on its worker, before the request's status is written).
/// Nothing unless a read into a range is open.
pub fn landed(into: usize, len: usize, ok: bool) {
    if OPEN.load(Relaxed) != 0 {
        with_from(WAIT_WORKER, |m, memory| m.landed(into, len, ok, memory));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Memory that only counts: addresses from a counter, what is committed by range.
    #[derive(Default)]
    struct Fake {
        next: Mutex<usize>,
        reserved: Mutex<BTreeMap<usize, usize>>,
        committed: Mutex<BTreeMap<usize, usize>>,
        refuse: Mutex<bool>,
        refuse_commit: Mutex<bool>,
    }

    impl Fake {
        fn committed_of(&self, at: usize) -> usize {
            self.committed.lock().unwrap().get(&at).copied().unwrap_or(0)
        }
        fn live(&self) -> usize {
            self.reserved.lock().unwrap().len()
        }
    }

    impl Memory for Fake {
        fn reserve(&self, len: usize) -> usize {
            if *self.refuse.lock().unwrap() {
                return 0;
            }
            assert_eq!(len as u64 % BLOCK, 0);
            let mut next = self.next.lock().unwrap();
            let at = 0x1_0000_0000 + *next;
            *next += len;
            self.reserved.lock().unwrap().insert(at, len);
            at
        }
        fn commit(&self, at: usize, len: usize) -> bool {
            if *self.refuse_commit.lock().unwrap() {
                return false;
            }
            let reserved = self.reserved.lock().unwrap();
            let (&start, &size) = reserved.range(..=at).next_back().expect("a reservation");
            assert!(at + len <= start + size - BLOCK as usize, "the last block is never committed");
            let mut committed = self.committed.lock().unwrap();
            let had = committed.entry(start).or_insert(0);
            assert_eq!(start + *had, at, "committed as a prefix");
            *had += len;
            true
        }
        fn decommit(&self, at: usize, len: usize) {
            let reserved = self.reserved.lock().unwrap();
            let (&start, _) = reserved.range(..=at).next_back().expect("a reservation");
            let mut committed = self.committed.lock().unwrap();
            let had = committed.get_mut(&start).expect("committed");
            assert_eq!(start + *had, at + len, "decommitted from the end");
            *had -= len;
        }
        fn release(&self, at: usize, len: usize) {
            assert_eq!(self.reserved.lock().unwrap().remove(&at), Some(len));
            self.committed.lock().unwrap().remove(&at);
        }
    }

    const NAME: Content = Content { path: 7, index: 3 };

    /// One read of the range's first `len` bytes, landed.
    fn fill(m: &mut Model, at: usize, len: u64, memory: &Fake) {
        assert_eq!(m.read_into(at, 0, len, 0, memory), Some(at));
        m.issued(at);
        assert!(m.landed(at, len as usize, true, memory));
    }

    fn whole(first: u32, size: u64) -> Range {
        Range { kind: Kind::Whole, texinfo: 0x1000, content: Some(NAME), first, size, ends: Vec::new() }
    }

    fn in_place(first: u32) -> Range {
        // Four entries, the finest first: the coarsest is 64 KiB, then 64, 256 and 1024 KiB further.
        let ends = in_place_ends(&[96, 32, 16, 0], &[256, 64, 16, 16], 4, 1, 0x16_0000);
        assert_eq!(ends, [0x16_0000, 0x6_0000, 0x2_0000, 0x1_0000]);
        Range { kind: Kind::InPlace, texinfo: 0x2000, content: Some(NAME), first, size: 0x16_0000, ends }
    }

    #[test]
    fn in_place_level_sets_are_prefixes_of_the_range() {
        // An entry's end is never below a coarser one's, and never past the range.
        assert_eq!(in_place_ends(&[0, 4, 2], &[1, 1, 1], 3, 1, 1 << 20), [0x5000, 0x5000, 0x3000]);
        assert_eq!(in_place_ends(&[0, 16], &[16, 0x4000], 2, 1, 0x10_0000), [0x10_0000, 0x10_0000]);
        // Several slices: all of it, whatever the entry. An entry past the tables too.
        assert_eq!(in_place_ends(&[0, 16], &[16, 16], 2, 6, 0x60_0000), [0x60_0000, 0x60_0000]);
        assert_eq!(in_place_ends(&[0], &[1], 2, 0, 0x9000), [0x9000, 0x9000]);
        assert!(in_place_ends(&[], &[], 0, 1, 0x9000).is_empty());
    }

    #[test]
    fn address_space_is_cut_first_fit_and_joined_when_given_back() {
        let mut space = Space::new(0x10_0000, 0x10_0000);
        let (a, b, c) = (space.take(0x2_0000).unwrap(), space.take(0x4_0000).unwrap(), space.take(0x2_0000).unwrap());
        assert_eq!((a, b, c), (0x10_0000, 0x12_0000, 0x16_0000));
        assert_eq!(space.free(), (0x8_0000, 1));
        // More than is left in one piece: none.
        assert_eq!(space.take(0x9_0000), None);
        // Given back apart: two pieces more; the first that fits is taken.
        space.give(a, 0x2_0000);
        space.give(c, 0x2_0000);
        assert_eq!(space.free(), (0xC_0000, 2));
        assert_eq!(space.take(0x1_0000), Some(a));
        assert_eq!(space.take(0x3_0000), Some(c));
        space.give(c, 0x3_0000);
        space.give(a, 0x1_0000);
        // The middle one given back joins all of it again.
        space.give(b, 0x4_0000);
        assert_eq!(space.free(), (0x10_0000, 1));
        assert_eq!(space.take(0x10_0000), Some(0x10_0000));
        assert_eq!(space.free(), (0, 0));
    }

    #[test]
    fn landed_pieces_count_each_byte_once() {
        let mut landed = BTreeMap::new();
        assert_eq!(cover(&mut landed, 0, 10), 10);
        assert_eq!(cover(&mut landed, 20, 30), 10);
        // Meets both: joins them, adds only the gap.
        assert_eq!(cover(&mut landed, 5, 25), 10);
        assert_eq!(landed, BTreeMap::from([(0, 30)]));
        // Said twice: nothing added.
        assert_eq!(cover(&mut landed, 3, 9), 0);
        // Touching at the end.
        assert_eq!(cover(&mut landed, 30, 31), 1);
        assert_eq!(landed, BTreeMap::from([(0, 31)]));
    }

    #[test]
    fn a_whole_range_given_back_is_handed_out_again_with_no_read() {
        let memory = Fake::default();
        let mut m = Model::new(1 << 30);
        let at = m.hand_out(&whole(2, 0x2_8000), &memory);
        assert!(at != 0 && m.is_range(at) && m.wants_reads(at));
        assert_eq!(memory.committed_of(at), 0x2_8000);
        let to = m.read_into(at, 0, 0x2_8000, 0, &memory).unwrap();
        assert_eq!(to, at);
        m.issued(at);
        assert!(m.reads_pending(at, 1));
        // In two requests, the second said twice.
        assert!(m.landed(at, 0x1_0000, true, &memory));
        assert!(m.reads_pending(at, 2));
        assert!(m.landed(at + 0x1_0000, 0x1_8000, true, &memory));
        assert!(m.landed(at + 0x1_0000, 0x1_8000, true, &memory));
        assert!(!m.reads_pending(at, 3));
        m.release(at, &memory);
        assert!(!m.is_range(at));
        assert_eq!(m.held(), (0x2_8000, [0, 1, 0]));
        // Another level set of the same content: not the kept one.
        let other = m.hand_out(&whole(1, 0x8_0000), &memory);
        assert!(other != at && m.wants_reads(other));
        // The same one: the same memory, no read until the change is issued.
        let again = m.hand_out(&whole(2, 0x2_8000), &memory);
        assert_eq!(again, at);
        assert!(!m.wants_reads(again));
        m.not_read(0x2_8000);
        m.issued(again);
        assert!(m.wants_reads(again) && !m.reads_pending(again, 4));
        assert_eq!(m.held().0, 0);
        let c = m.counts();
        assert_eq!((c.handed, c.handed_found, c.reads, c.reads_saved, c.read_bytes_saved, c.premises), (3, 1, 1, 1, 0x2_8000, 0));
    }

    #[test]
    fn each_level_set_of_a_content_is_kept_and_a_dropped_one_is_known_when_read_again() {
        let memory = Fake::default();
        let mut m = Model::new(1 << 30);
        // Three whole sets of one content, each given back as the next comes.
        let sets = [whole(3, 0x1_0000), whole(2, 0x2_8000), whole(1, 0x8_0000)];
        let mut at = [0; 3];
        for (i, set) in sets.iter().enumerate() {
            at[i] = m.hand_out(set, &memory);
            fill(&mut m, at[i], set.size, &memory);
            if i > 0 {
                m.release(at[i - 1], &memory);
            }
        }
        assert_eq!(m.held().1, [1, 2, 0]);
        assert_eq!(m.live_changes().len(), 5);
        // The first is still there, and the others are where its picture may be.
        assert_eq!(m.hand_out(&sets[0], &memory), at[0]);
        assert_eq!(m.siblings(at[0]), [at[2], at[1]]);
        let c = m.counts();
        assert_eq!((c.handed_found, c.replaced, c.dropped, c.origins), (1, 0, 0, [1, 0, 2]));
        // Dropped for the budget and asked again: new memory, known as read again.
        m.issued(at[0]);
        m.release(at[0], &memory);
        m.trim_all(&memory);
        let again = m.hand_out(&sets[1], &memory);
        assert_eq!(m.origin(again), Some(Origin::Dropped));
        let c = m.counts();
        assert_eq!((c.redone, c.redone_bytes, c.origins), (1, 0x2_8000, [1, 1, 2]));
    }

    #[test]
    fn a_ranges_stamp_stands_while_its_bytes_do_and_a_kept_range_keeps_it() {
        let memory = Fake::default();
        let mut m = Model::new(1 << 30);
        let at = m.hand_out(&whole(2, 0x2_8000), &memory);
        // Nothing read into it yet, then a read open: not known to hold still.
        assert_eq!(m.stamp(at), 0);
        assert_eq!(m.read_into(at, 0, 0x2_8000, 0, &memory), Some(at));
        m.issued(at);
        assert!(m.landed(at, 0x1_0000, true, &memory));
        assert_eq!(m.stamp(at), 0);
        assert!(m.landed(at + 0x1_0000, 0x1_8000, true, &memory));
        let stamp = m.stamp(at);
        assert!(stamp != 0);
        // Inside the range too; not past it, and not while it is not the title's.
        assert_eq!(m.stamp(at + 0x1000), stamp);
        assert_eq!(m.stamp(at + 0x10_0000), 0);
        m.release(at, &memory);
        assert_eq!(m.stamp(at), 0);
        // Its other level set, given back after it, is where its picture may be.
        let other = m.hand_out(&whole(1, 0x8_0000), &memory);
        assert_eq!(m.siblings(other), [at]);
        assert_eq!((m.origin(other), m.origin(at)), (Some(Origin::Other), Some(Origin::New)));
        // The title's again, untouched: the same bytes, the same stamp.
        assert_eq!(m.hand_out(&whole(2, 0x2_8000), &memory), at);
        m.issued(at);
        assert_eq!(m.stamp(at), stamp);
        assert_eq!(m.siblings(other), [at]);
        assert!(m.siblings(at).is_empty());
        // Another read into it: other bytes, another stamp once it has landed.
        assert_eq!(m.read_into(at, 0, 0x1000, 0, &memory), Some(at));
        assert_eq!(m.stamp(at), 0);
        assert!(m.landed(at, 0x1000, true, &memory));
        assert!(m.stamp(at) != 0 && m.stamp(at) != stamp);
        // A failed read: never known again.
        fill(&mut m, other, 0x8_0000, &memory);
        assert!(m.stamp(other) != 0);
        assert_eq!(m.read_into(other, 0, 0x1000, 0, &memory), Some(other));
        assert!(m.landed(other, 0x1000, false, &memory));
        assert_eq!(m.stamp(other), 0);
    }

    #[test]
    fn a_range_with_no_name_or_a_failed_read_is_freed_not_kept() {
        let memory = Fake::default();
        let mut m = Model::new(1 << 30);
        let mut range = whole(3, 0x1_0000);
        range.content = None;
        let at = m.hand_out(&range, &memory);
        m.release(at, &memory);
        assert_eq!((memory.live(), m.held()), (0, (0, [0, 0, 0])));
        let at = m.hand_out(&whole(3, 0x1_0000), &memory);
        m.read_into(at, 0, 0x1_0000, 0, &memory).unwrap();
        assert!(m.landed(at, 0x1_0000, false, &memory));
        m.release(at, &memory);
        assert_eq!(memory.live(), 0);
        // Nor is one no read was asked into: what it holds is not its name's bytes.
        let at = m.hand_out(&whole(3, 0x1_0000), &memory);
        m.issued(at);
        m.release(at, &memory);
        assert_eq!((memory.live(), m.held().0), (0, 0));
        // With a budget of 0 nothing is kept.
        let mut m = Model::new(0);
        let at = m.hand_out(&whole(3, 0x1_0000), &memory);
        m.release(at, &memory);
        assert_eq!((memory.live(), m.counts().freed), (0, 1));
    }

    #[test]
    fn a_range_given_back_under_a_read_is_freed_when_the_read_lands() {
        let memory = Fake::default();
        let mut m = Model::new(1 << 30);
        let at = m.hand_out(&whole(3, 0x1_0000), &memory);
        m.read_into(at, 0x8000, 0x8000, 0, &memory).unwrap();
        m.release(at, &memory);
        assert_eq!((memory.live(), m.held().1), (1, [0, 0, 1]));
        // Not the title's any more, and not handed out again.
        assert!(!m.is_range(at));
        assert_ne!(m.hand_out(&whole(3, 0x1_0000), &memory), at);
        assert!(m.landed(at + 0x8000, 0x8000, true, &memory));
        assert_eq!(memory.live(), 1);
        // A request that names no range.
        assert!(!m.landed(0x10, 0x8000, true, &memory));
    }

    #[test]
    fn a_read_not_landed_in_time_stops_holding_the_titles_question() {
        let memory = Fake::default();
        let mut m = Model::new(1 << 30);
        let at = m.hand_out(&whole(3, 0x1_0000), &memory);
        m.read_into(at, 0, 0x1_0000, 100, &memory).unwrap();
        assert!(m.reads_pending(at, 100 + READ_STALE_MS - 1));
        assert!(!m.reads_pending(at, 100 + READ_STALE_MS));
        assert_eq!(m.counts().premises, 1);
    }

    #[test]
    fn levels_dropped_in_place_are_kept_and_grown_back_with_no_read() {
        let memory = Fake::default();
        let mut m = Model::new(1 << 30);
        // Held from entry 1 on: 384 KiB of the range.
        let at = m.hand_out(&in_place(1), &memory);
        assert_eq!(memory.committed_of(at), 0x6_0000);
        m.read_into(at, 0, 0x6_0000, 0, &memory).unwrap();
        m.issued(at);
        m.landed(at, 0x6_0000, true, &memory);
        // Dropped to entry 3: the pages stay, counted as kept.
        m.set_levels(at, 3, &memory);
        m.issued(at);
        assert_eq!((memory.committed_of(at), m.held().0), (0x6_0000, 0x5_0000));
        // Grown to entry 2, then 1: both still there.
        m.set_levels(at, 2, &memory);
        assert!(!m.wants_reads(at));
        m.issued(at);
        m.set_levels(at, 1, &memory);
        assert!(!m.wants_reads(at));
        m.issued(at);
        assert_eq!(m.held().0, 0);
        // Grown to entry 0, never held: committed, read.
        m.set_levels(at, 0, &memory);
        assert!(m.wants_reads(at));
        assert_eq!(memory.committed_of(at), 0x16_0000);
        assert_eq!(m.read_into(at, 0x6_0000, 0x10_0000, 0, &memory), Some(at + 0x6_0000));
        // A read past the range is not made.
        assert_eq!(m.read_into(at, 0x16_0000, 0x1000, 0, &memory), None);
        let c = m.counts();
        assert_eq!((c.grown, c.grown_found, c.premises), (3, 2, 1));
    }

    #[test]
    fn an_in_place_range_kept_with_more_levels_answers_a_smaller_set() {
        let memory = Fake::default();
        let mut m = Model::new(1 << 30);
        let at = m.hand_out(&in_place(1), &memory);
        fill(&mut m, at, 0x6_0000, &memory);
        m.release(at, &memory);
        // Asked from entry 2 on: the kept one holds them; the level below stays kept.
        assert_eq!(m.hand_out(&in_place(2), &memory), at);
        assert!(!m.wants_reads(at));
        assert_eq!(m.held(), (0x4_0000, [1, 0, 0]));
        m.issued(at);
        m.release(at, &memory);
        // Asked from entry 0 on: more than it holds, so a new range, and at its release
        // the name's one kept range is the new one.
        let other = m.hand_out(&in_place(0), &memory);
        fill(&mut m, other, 0x16_0000, &memory);
        assert!(other != at && m.wants_reads(other));
        m.release(other, &memory);
        assert_eq!((memory.live(), m.held()), (1, (0x16_0000, [0, 1, 0])));
    }

    #[test]
    fn what_is_kept_past_the_budget_is_dropped_least_recently_kept_first() {
        let memory = Fake::default();
        let mut m = Model::new(0x3_0000);
        let name = |index| Some(Content { path: 1, index });
        let mut ranges = Vec::new();
        for index in 0..3 {
            let mut range = whole(3, 0x1_0000);
            range.content = name(index);
            let at = m.hand_out(&range, &memory);
            fill(&mut m, at, 0x1_0000, &memory);
            ranges.push((at, range));
        }
        for (at, _) in &ranges {
            m.release(*at, &memory);
        }
        assert_eq!((memory.live(), m.held().0), (3, 0x3_0000));
        // A live in-place range drops levels: 0x5_0000 more kept, so the three oldest go,
        // and then its own dropped levels, decommitted.
        let at = m.hand_out(&in_place(1), &memory);
        fill(&mut m, at, 0x6_0000, &memory);
        m.set_levels(at, 3, &memory);
        assert_eq!((memory.live(), m.held()), (1, (0, [1, 0, 0])));
        assert_eq!(memory.committed_of(at), 0x1_0000);
        assert_eq!((m.counts().dropped, m.counts().dropped_bytes), (4, 0x8_0000));
        // The levels are gone: grown back, they are read.
        m.set_levels(at, 1, &memory);
        assert!(m.wants_reads(at));
        assert_eq!(memory.committed_of(at), 0x6_0000);
        // The first kept range was dropped: asked again, it is new memory.
        let again = m.hand_out(&ranges[0].1, &memory);
        assert!(m.wants_reads(again));
    }

    #[test]
    fn a_failed_read_taints_the_range_and_ends_its_read() {
        let memory = Fake::default();
        let mut m = Model::new(1 << 30);
        let at = m.hand_out(&whole(2, 0x2_8000), &memory);
        assert_eq!(m.complete(at), Some(false), "nothing read into it yet");
        assert_eq!(m.complete(0x1234), None);
        assert_eq!(m.read_into(at, 0, 0x2_8000, 0, &memory), Some(at));
        m.issued(at);
        assert_eq!(m.complete(at), Some(false), "a read is open");
        assert!(m.landed(at, 0x1_0000, true, &memory));
        assert_eq!(m.complete(at), Some(false), "half of it landed");
        assert!(m.landed(at + 0x1_0000, 0x1_8000, false, &memory));
        assert_eq!(m.complete(at), Some(false));
        assert_eq!(m.stamp(at), 0);
        assert!(!m.reads_pending(at, 1), "the failed request ended the read");
        // A tainted range is no sibling to show in its place.
        let other = m.hand_out(&whole(1, 0x8_0000), &memory);
        fill(&mut m, other, 0x8_0000, &memory);
        assert!(m.siblings(other).is_empty());
        // Nor is it kept: given back, it is freed.
        m.release(at, &memory);
        assert!(!m.is_range(at));
        assert_eq!((memory.live(), m.held().0), (1, 0));
    }

    #[test]
    fn a_full_in_place_read_repairs_an_incomplete_range() {
        let memory = Fake::default();
        let mut m = Model::new(1 << 30);
        let at = m.hand_out(&in_place(1), &memory);
        fill(&mut m, at, 0x6_0000, &memory);
        assert_eq!(m.complete(at), Some(true));
        let stamp = m.stamp(at);
        assert!(stamp != 0);
        // A failed read taints it.
        assert_eq!(m.read_into(at, 0, 0x1000, 0, &memory), Some(at));
        assert!(m.landed(at, 0x1000, false, &memory));
        assert_eq!(m.complete(at), Some(false));
        assert_eq!(m.stamp(at), 0);
        // A full read of the level set from offset 0 repairs it once it lands.
        assert_eq!(m.read_into(at, 0, 0x6_0000, 0, &memory), Some(at));
        assert_eq!(m.complete(at), Some(false), "the repair read is still open");
        m.issued(at);
        assert!(m.landed(at, 0x6_0000, true, &memory));
        assert_eq!(m.complete(at), Some(true));
        assert!(m.stamp(at) != 0 && m.stamp(at) != stamp);
        // A partial read repairs nothing.
        assert_eq!(m.read_into(at, 0, 0x1000, 0, &memory), Some(at));
        assert!(m.landed(at, 0x1000, false, &memory));
        assert_eq!(m.read_into(at, 0x1000, 0x1000, 0, &memory), Some(at + 0x1000));
        m.issued(at);
        assert!(m.landed(at + 0x1000, 0x1000, true, &memory));
        assert_eq!(m.complete(at), Some(false), "a partial read repairs nothing");
    }

    #[test]
    fn a_growth_whose_commit_failed_is_not_taken_as_whole() {
        let memory = Fake::default();
        let mut m = Model::new(1 << 30);
        let at = m.hand_out(&in_place(2), &memory);
        fill(&mut m, at, 0x2_0000, &memory);
        assert_eq!(m.complete(at), Some(true));
        *memory.refuse_commit.lock().unwrap() = true;
        m.set_levels(at, 1, &memory);
        assert!(m.wants_reads(at));
        assert_eq!(m.complete(at), Some(false));
        assert_eq!(m.stamp(at), 0);
        assert_eq!(memory.committed_of(at), 0x2_0000, "nothing more was committed");
        assert_eq!(m.counts().premises, 1);
        *memory.refuse_commit.lock().unwrap() = false;
        // A full read of the level set repairs it.
        assert_eq!(m.read_into(at, 0, 0x6_0000, 0, &memory), Some(at));
        m.issued(at);
        assert!(m.landed(at, 0x6_0000, true, &memory));
        assert_eq!(m.complete(at), Some(true));
        assert!(m.stamp(at) != 0);
    }

    #[test]
    fn a_growth_read_not_landed_is_not_complete() {
        let memory = Fake::default();
        let mut m = Model::new(1 << 30);
        let at = m.hand_out(&in_place(2), &memory);
        fill(&mut m, at, 0x2_0000, &memory);
        m.set_levels(at, 1, &memory);
        assert!(m.wants_reads(at));
        assert_eq!(memory.committed_of(at), 0x6_0000);
        assert_eq!(m.complete(at), Some(false), "the new levels are not read yet");
        // The growth read: from the start of the new levels to the end of the set.
        let start = 0x2_0000;
        assert_eq!(m.read_into(at, start, 0x6_0000 - start, 0, &memory), Some(at + start as usize));
        m.issued(at);
        assert_eq!(m.complete(at), Some(false), "the growth read is open");
        assert_eq!(m.stamp(at), 0);
        assert!(m.landed(at + start as usize, (0x6_0000 - start) as usize, true, &memory));
        assert_eq!(m.complete(at), Some(true));
        assert!(m.stamp(at) != 0);
    }

    #[test]
    fn no_memory_is_said_and_gives_no_range() {
        let memory = Fake::default();
        let mut m = Model::new(1 << 30);
        let at = m.hand_out(&whole(3, 0x1_0000), &memory);
        m.release(at, &memory);
        *memory.refuse.lock().unwrap() = true;
        // What was kept is given up for the try, and still nothing.
        assert_eq!(m.hand_out(&whole(1, 0x8_0000), &memory), 0);
        assert_eq!((memory.live(), m.counts().premises), (0, 1));
        // A value that is no range.
        m.release(0x1234, &memory);
        assert!(!m.is_range(0x1234) && !m.reads_pending(0x1234, 0));
        assert_eq!(m.counts().premises, 3);
    }
}
