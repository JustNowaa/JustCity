//! List calls that only write down their arguments (`DARNER_THIN=1`); what
//! they mean is worked out by threads of ours, beside the title's.
//!
//! Why: the title makes 45,000 to 60,000 list calls a frame. Each was
//! translated inside the call, 3.5 us of it, 160 to 190 ms of processor time a
//! frame on the title's five recording threads; its own code between the calls
//! is a tenth of that. Nothing else of the title's frame could go on
//! meanwhile: recording took 55 of 65 ms, and behind it the card stood idle
//! for half the frame (timeline waits-3). On the console such a call writes a
//! few words into the list's memory and the card reads them when the list
//! runs. So it is here now: a call appends its arguments (and copies of what
//! they point at) to a stream of words; threads of ours run the stream, call
//! by call and in order, through the list methods there were before, on a list
//! of ours ([`Recording::back`]) that the title never sees. They begin while
//! the title still records (every [`CHUNK`] words are handed over), several
//! lists at a time. A submission goes into the line of submissions
//! (`crate::queue::behind`) as it was made, by the recordings' names; the
//! thread that serves the line goes on with it when they are translated.
//!
//! What may be looked at later than before, and why that is all right: all
//! that the card of the console looks at when the list runs (descriptor heaps,
//! constants, upload memory, indirect arguments): it must stay as it is until
//! the list has run, and no fence behind the list is set before. What D3D12
//! reads at the call is copied at the call: the arrays and structures passed,
//! and the render target and depth views, whose slots may be written again
//! right after. Objects named (pipelines, resources) must live until the list
//! has run; a recording the title resets or releases without submitting it is
//! not run any further.

use super::*;
use std::cell::UnsafeCell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use crate::descriptor::RtvRecord;
use crate::draw::{IndexView, VertexView};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT;

/// Words after which a stream is handed to the translating threads.
const CHUNK: usize = 1024;

/// Whether list calls are only written down (`DARNER_THIN=1`; needs the line
/// of submissions, which it turns on).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        wanted() && crate::host::host().is_some() && crate::queue::line_on() && {
            start();
            true
        }
    })
}

/// How a list that binds a pipeline of the title's decoration bake is
/// translated (`DARNER_THIN_BAKE`; 2 when unset): 0, by our threads like
/// any other, as before; 1, at the title's calls from that bind on, until it
/// binds another pipeline, once what was written of the list before is
/// translated; 2, as 1, and once all that any list handed over before is
/// translated as well.
///
/// Why: the pass ahead of a bake draw (`crate::draw` `State::early_textures`)
/// uploads into the bake's list every texture slot due at that moment, and a
/// slot that is not due any more was taken by a list recorded, and so
/// submitted, before. That holds when each call is translated at the call.
/// Translated later and several lists at a time, a list recorded after the
/// bake's (and submitted after it) could take a slot first: the bake then
/// sampled a texture whose upload had not run, blocks of coloured noise baked
/// into clothes for the whole scene (the opening of a new game: run
/// intro-s-fino against intro-s-grosso). A frame has a handful of bake draws.
fn in_order() -> u8 {
    static ON: OnceLock<u8> = OnceLock::new();
    *ON.get_or_init(|| match std::env::var("DARNER_THIN_BAKE").ok().as_deref().map(str::trim) {
        Some("0") => 0,
        Some("1") => 1,
        _ => 2,
    })
}

/// Whether a draw with `pipeline` bound is translated at the call
/// ([`in_order`]).
fn bakes(pipeline: This) -> bool {
    #[cfg(not(test))]
    let bakes = |p| crate::draw::bake_pipeline(p);
    #[cfg(test)]
    let bakes = |p| {
        let _ = crate::draw::bake_pipeline;
        p == tests::BAKE
    };
    in_order() > 0 && !pipeline.is_null() && bakes(pipeline)
}

/// Whether it is asked for.
pub(crate) fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("DARNER_THIN").is_some_and(|v| v == "1"))
}

/// What a title list keeps: the recording being written and the words of it
/// not handed over yet.
#[derive(Default)]
pub(super) struct Front {
    recording: Option<Arc<Recording>>,
    words: Vec<u64>,
    /// Any command whose translation could be observed outside this list.
    has_work: bool,
    /// A chunk was handed over (or translated here): a state-only prefix can
    /// already have a list of ours behind it.
    handed_any: bool,
    closed: bool,
    submitted: bool,
    /// Calls are translated here, at the call ([`in_order`]).
    here: bool,
    /// Where in `words` the call [`Self::put`] wrote last begins.
    last: Option<usize>,
}

impl Drop for Front {
    fn drop(&mut self) {
        self.leave();
    }
}

impl Front {
    /// Lets go of the recording there is: one never submitted is not run any
    /// further.
    fn leave(&mut self) {
        if let Some(recording) = self.recording.take()
            && !self.submitted
        {
            recording.abandoned.store(true, Release);
        }
        let words = std::mem::take(&mut self.words);
        give_back(vec![words]);
        self.last = None;
    }

    /// Begins a recording, with `pipeline` bound.
    pub(super) fn begin(&mut self, kind: u32, pipeline: This) {
        self.leave();
        if self.words.capacity() == 0 {
            self.words = words_pool().try_pop().unwrap_or_else(|| Vec::with_capacity(CHUNK + 256));
        }
        let recording = Arc::new(Recording::new(kind));
        {
            let mut live = held(&LIVE);
            if live.len() >= 256 && live.len().is_power_of_two() {
                live.retain(|r| r.strong_count() > 0);
            }
            live.push(Arc::downgrade(&recording));
        }
        self.recording = Some(recording);
        self.has_work = false;
        self.handed_any = false;
        self.closed = false;
        self.submitted = false;
        self.here = false;
        self.bound(bakes(pipeline));
        self.put(RESET, &[pipeline as u64]);
    }

    /// A pipeline is bound: whether one of the bake's ([`in_order`]). From
    /// one on calls are translated at the call, once what is due before is
    /// translated; from another one on they are written down again.
    fn bound(&mut self, bakes: bool) {
        if bakes == self.here || self.closed {
            return;
        }
        if !bakes {
            self.here = false;
            return;
        }
        let Some(recording) = self.recording.clone() else { return };
        self.hand_over();
        let began = std::time::Instant::now();
        if in_order() >= 2 {
            let live: Vec<Arc<Recording>> = held(&LIVE).iter().filter_map(std::sync::Weak::upgrade).collect();
            for other in live.iter().filter(|r| !Arc::ptr_eq(r, &recording)) {
                other.caught_up();
            }
        }
        recording.caught_up();
        STATS[5].fetch_add(began.elapsed().as_micros() as u64, Relaxed);
        self.here = true;
    }

    /// Translates what was written just now, here ([`Self::here`]).
    fn run_here(&mut self) {
        let Some(recording) = &self.recording else { return };
        let words = std::mem::take(&mut self.words);
        self.last = None;
        let draw = words.first().is_some_and(|&w| {
            let op = w & 0xffff;
            op == Plain::DRAW as u64 || op == Plain::DRAW_INDEXED as u64 || op == Plain::EXECUTE_INDIRECT as u64
        });
        STATS[4].fetch_add(u64::from(draw), Relaxed);
        recording.translate_one(words);
    }

    #[inline]
    fn put(&mut self, op: u64, args: &[u64]) {
        if self.closed || self.recording.is_none() {
            return;
        }
        self.has_work |= !is_pure_state_op(op);
        if coalesce() && repeats(&self.words, self.last, op, args) {
            REPEATS.fetch_add(1, Relaxed);
            return;
        }
        self.last = Some(self.words.len());
        self.words.push(op | (args.len() as u64) << 16);
        self.words.extend_from_slice(args);
        if self.here {
            self.run_here();
        } else if self.words.len() >= CHUNK {
            self.hand_over();
        }
    }

    /// [`Self::put`] of some words and then the bytes of some things.
    fn put_with(&mut self, op: u64, args: &[u64], blobs: &[&[u8]]) {
        if self.closed || self.recording.is_none() {
            return;
        }
        self.has_work |= !is_pure_state_op(op);
        let at = self.words.len();
        self.last = None;
        self.words.push(0);
        self.words.extend_from_slice(args);
        for blob in blobs {
            let from = self.words.len();
            self.words.resize(from + blob.len().div_ceil(8), 0);
            // SAFETY: the words just made hold the bytes; plain data.
            unsafe {
                std::ptr::copy_nonoverlapping(blob.as_ptr(), self.words.as_mut_ptr().add(from).cast(), blob.len())
            };
        }
        let len = (self.words.len() - at - 1) as u64;
        self.words[at] = op | len << 16;
        if self.here {
            self.run_here();
        } else if self.words.len() >= CHUNK {
            self.hand_over();
        }
    }

    fn hand_over(&mut self) {
        let Some(recording) = &self.recording else { return };
        if self.words.is_empty() {
            return;
        }
        let words = if self.closed {
            std::mem::take(&mut self.words)
        } else {
            self.handed_any = true;
            let fresh = words_pool().try_pop().unwrap_or_else(|| Vec::with_capacity(CHUNK + 256));
            std::mem::replace(&mut self.words, fresh)
        };
        self.last = None;
        CHUNKS.fetch_add(1, Relaxed);
        let len = words.len() as u64;
        let schedule = {
            let mut inner = held(&recording.inner);
            inner.chunks.push_back(words);
            inner.handed += 1;
            recording.handed_words.fetch_add(len, Relaxed);
            !std::mem::replace(&mut inner.scheduled, true)
        };
        if schedule {
            let wake = {
                let mut ready = held(&READY);
                if recording.asked.load(Acquire) {
                    ready.queue.push_front(recording.clone());
                } else {
                    ready.queue.push_back(recording.clone());
                }
                crate::timeline::point("recording queued", std::sync::Arc::as_ptr(recording) as u64);
                if recording.asked.load(Acquire) || background_room() {
                    usize::from(ready.idle > 0)
                } else {
                    0
                }
            };
            wake_on(&WORK, wake);
        }
        observe_shed();
    }

    fn close(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        let Some(recording) = &self.recording else { return };
        // A list that only set state (and drew or copied nothing) is not
        // translated: no worker, no list of ours, no chunk. RESET can emit a
        // timestamp before the first title call, so decide before appending
        // CLOSE, which could itself fill the chunk.
        if !self.has_work
            && !self.handed_any
            && !self.here
            && !timeline_on()
            && !repeat_on()
            && recording.back().is_null()
        {
            recording.mark_empty_done();
            self.last = None;
            let words = std::mem::take(&mut self.words);
            give_back(vec![words]);
            EMPTY_LISTS_ELIDED.fetch_add(1, Relaxed);
            return;
        }
        self.words.push(CLOSE);
        if self.here {
            self.run_here();
        } else {
            self.hand_over();
        }
    }
}

/// Streams' memory to use again: a bounded MPMC ring of chunks, no lock
/// (`DARNER_THIN` workers hand chunks over and give them back on several
/// threads). A chunk that does not fit is dropped; a worker that finds the
/// ring empty makes one.
const POOL_CAP: usize = 1024;
const POOL_MASK: usize = POOL_CAP - 1;

#[repr(align(64))]
struct PoolCell {
    seq: AtomicU64,
    value: UnsafeCell<std::mem::MaybeUninit<Vec<u64>>>,
}

// SAFETY: the ring hands a chunk from one thread to another with Acquire/
// Release on `seq`; a slot is written or read by one thread at a time.
unsafe impl Sync for ChunkPool {}

#[repr(align(64))]
struct Padded<T>(T);

struct ChunkPool {
    enqueue: Padded<AtomicU64>,
    dequeue: Padded<AtomicU64>,
    cells: Box<[PoolCell]>,
}

impl ChunkPool {
    fn new() -> Self {
        let cells = (0..POOL_CAP)
            .map(|i| PoolCell {
                seq: AtomicU64::new(i as u64),
                value: UnsafeCell::new(std::mem::MaybeUninit::uninit()),
            })
            .collect();
        Self {
            enqueue: Padded(AtomicU64::new(0)),
            dequeue: Padded(AtomicU64::new(0)),
            cells,
        }
    }

    /// Puts `chunk` in the ring, or gives it back if the ring is full.
    fn try_push(&self, chunk: Vec<u64>) -> Result<(), Vec<u64>> {
        let mut pos = self.enqueue.0.load(Relaxed);
        loop {
            let cell = &self.cells[(pos as usize) & POOL_MASK];
            let seq = cell.seq.load(Acquire);
            let dif = seq.wrapping_sub(pos) as i64;
            if dif == 0 {
                if self
                    .enqueue
                    .0
                    .compare_exchange_weak(pos, pos.wrapping_add(1), Relaxed, Relaxed)
                    .is_ok()
                {
                    // SAFETY: the slot is ours between the enqueue and the
                    // release store of `seq`; no other thread reads it.
                    unsafe { cell.value.get().write(std::mem::MaybeUninit::new(chunk)) };
                    cell.seq.store(pos.wrapping_add(1), Release);
                    return Ok(());
                }
            } else if dif < 0 {
                return Err(chunk);
            } else {
                std::hint::spin_loop();
                pos = self.enqueue.0.load(Relaxed);
            }
        }
    }

    /// Takes a chunk from the ring, if there is one.
    fn try_pop(&self) -> Option<Vec<u64>> {
        let mut pos = self.dequeue.0.load(Relaxed);
        loop {
            let cell = &self.cells[(pos as usize) & POOL_MASK];
            let seq = cell.seq.load(Acquire);
            let dif = seq.wrapping_sub(pos.wrapping_add(1)) as i64;
            if dif == 0 {
                if self
                    .dequeue
                    .0
                    .compare_exchange_weak(pos, pos.wrapping_add(1), Relaxed, Relaxed)
                    .is_ok()
                {
                    // SAFETY: the slot is ours between the dequeue and the
                    // release store of `seq`; the pusher wrote it before its
                    // release store of `seq` that we read.
                    let value = unsafe { cell.value.get().read().assume_init() };
                    cell.seq.store(pos.wrapping_add(POOL_CAP as u64), Release);
                    return Some(value);
                }
            } else if dif < 0 {
                return None;
            } else {
                std::hint::spin_loop();
                pos = self.dequeue.0.load(Relaxed);
            }
        }
    }
}

static WORDS: OnceLock<ChunkPool> = OnceLock::new();

fn words_pool() -> &'static ChunkPool {
    WORDS.get_or_init(ChunkPool::new)
}

/// Recordings with words to translate, and the workers sleeping on them.
struct Ready {
    queue: VecDeque<Arc<Recording>>,
    /// Workers sleeping on [`WORK`].
    idle: usize,
    early_large: EarlyLarge,
}

impl Ready {
    const fn new() -> Self {
        Self { queue: VecDeque::new(), idle: 0, early_large: EarlyLarge::Off }
    }

    /// Takes the next recording: the oldest, or with `DARNER_THIN_EARLY_LARGE=1`
    /// a large speculative list ahead of a small front one, alternating with
    /// the oldest so neither starves.
    fn pick(&mut self, by_size: bool) -> Option<Arc<Recording>> {
        if !by_size || self.early_large == EarlyLarge::Off {
            return self.queue.pop_front();
        }
        if self.early_large == EarlyLarge::Front || self.queue.len() < 2 {
            self.early_large = EarlyLarge::Scan;
            return self.queue.pop_front();
        }
        let mut best = 0;
        let mut front = 0;
        let mut largest = 0;
        for (i, r) in self.queue.iter().take(8).enumerate() {
            if r.asked.load(Acquire) {
                return self.queue.pop_front();
            }
            let words = r.remaining_work();
            if i == 0 {
                front = words;
            } else if words >= 1536 && words / 2 >= front && words > largest && !r.abandoned.load(Acquire) {
                best = i;
                largest = words;
            }
        }
        if best == 0 {
            return self.queue.pop_front();
        }
        self.early_large = EarlyLarge::Front;
        self.queue.remove(best)
    }
}

/// Shared by all workers, so even concurrent picks alternate under READY.
#[derive(Clone, Copy, PartialEq, Eq)]
enum EarlyLarge {
    Off,
    Scan,
    Front,
}

static READY: Mutex<Ready> = Mutex::new(Ready::new());
static WORK: Condvar = Condvar::new();
/// The recordings begun, for [`Front::bound`] (some are gone).
static LIVE: Mutex<Vec<std::sync::Weak<Recording>>> = Mutex::new(Vec::new());
/// Lists of ours nobody uses, closed.
static BACKS: Mutex<Vec<usize>> = Mutex::new(Vec::new());
/// Workers started, and those at work on a recording.
static LIVE_WORKERS: AtomicUsize = AtomicUsize::new(0);
static ACTIVE_WORKERS: AtomicUsize = AtomicUsize::new(0);
static THREADS: AtomicUsize = AtomicUsize::new(0);
/// Since the last line of the log: streams handed over; calls translated and
/// the microseconds that took (all threads), recordings translated, and
/// recordings let go of in the middle; draws of the bake translated at the
/// call ([`in_order`]) and the microseconds the title waited before them.
static CHUNKS: AtomicU64 = AtomicU64::new(0);
static STATS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
/// Lists closed with only state calls, left out of translation ([`Front::close`]).
static EMPTY_LISTS_ELIDED: AtomicU64 = AtomicU64::new(0);

fn held<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// One recording of a title list: what was written of it and not translated
/// yet, and the list of ours it goes to.
pub(crate) struct Recording {
    /// When the title last submitted it (`crate::heap_twin::stamp`; 0
    /// without the twin).
    pub(crate) twin_seq: AtomicU64,
    kind: u32,
    inner: Mutex<Inner>,
    /// Translated to its end.
    done: AtomicBool,
    moved: Condvar,
    abandoned: AtomicBool,
    /// A thread waits for it, or its submission named it: its translation is
    /// asked for, not speculative.
    asked: AtomicBool,
    /// Words handed over, and of them translated (for [`Recording::remaining_work`]).
    handed_words: AtomicU64,
    translated_words: AtomicU64,
}

#[derive(Default)]
struct Inner {
    chunks: VecDeque<Vec<u64>>,
    /// Streams translated (commands may name places in them until the end).
    kept: Vec<Vec<u64>>,
    query_objects: std::collections::HashMap<usize, crate::query::Reference>,
    /// It is among [`READY`] or being translated.
    scheduled: bool,
    /// The list of ours (0: none yet).
    back: usize,
    /// That list was closed by the stream.
    closed: bool,
    /// Streams handed over, and of them translated (in order).
    handed: u64,
    translated: u64,
    /// Threads waiting in [`Recording::caught_up`].
    waiters: u32,
    /// Microseconds of translation so far.
    #[cfg(feature = "diagnostics")]
    us: u64,
}

impl Recording {
    fn new(kind: u32) -> Self {
        Recording {
            twin_seq: AtomicU64::new(0),
            kind,
            inner: Mutex::default(),
            done: AtomicBool::new(false),
            moved: Condvar::new(),
            abandoned: AtomicBool::new(false),
            asked: AtomicBool::new(false),
            handed_words: AtomicU64::new(0),
            translated_words: AtomicU64::new(0),
        }
    }

    pub(crate) fn done(&self) -> bool {
        self.done.load(Acquire)
    }

    /// A thread waits for it: it is asked for, so its translation is no
    /// longer speculative. Promotes it to the front of the queue and wakes a
    /// worker.
    fn ask(&self) {
        if self.asked.swap(true, AcqRel) {
            return;
        }
        let wake = {
            let mut ready = held(&READY);
            if let Some(at) = ready.queue.iter().position(|r| std::ptr::eq(Arc::as_ptr(r), self)) {
                if at != 0
                    && let Some(r) = ready.queue.remove(at)
                {
                    ready.queue.push_front(r);
                }
            }
            usize::from(ready.idle > 0 && !ready.queue.is_empty())
        };
        wake_on(&WORK, wake);
        observe_shed();
    }

    /// Waits until it is translated.
    pub(crate) fn wait(&self) {
        if !self.done() {
            self.ask();
        }
        let mut inner = held(&self.inner);
        while !self.done() {
            inner = self.moved.wait(inner).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// The list of ours it went to (null: it was never begun).
    pub(crate) fn back(&self) -> This {
        held(&self.inner).back as This
    }

    /// Words handed over and not translated yet.
    fn remaining_work(&self) -> u64 {
        self.handed_words.load(Acquire).saturating_sub(self.translated_words.load(Acquire))
    }

    /// No chunk escaped the front: the list is closed and done, with no list
    /// of ours behind it (a null back, left out of [`submitted`]).
    fn mark_empty_done(&self) {
        let mut inner = held(&self.inner);
        debug_assert!(!inner.scheduled && inner.back == 0 && inner.chunks.is_empty());
        inner.closed = true;
        self.done.store(true, Release);
        self.moved.notify_all();
    }

    /// Translates what there is, while `keep_going` says a worker may go on
    /// with a recording nothing asks for; stops at a chunk boundary and puts
    /// the recording back at the front of the queue when it may not.
    fn run_until(self: &Arc<Self>, keep_going: impl Fn() -> bool) {
        loop {
            let (chunk, back) = {
                let mut inner = held(&self.inner);
                let Some(chunk) = inner.chunks.pop_front() else {
                    inner.scheduled = false;
                    return;
                };
                if inner.back == 0 {
                    inner.back = back_list(self.kind) as usize;
                }
                (chunk, inner.back as This)
            };
            let closed = self.translate_on(back, &chunk);
            self.translated(chunk, closed, true);
            if closed {
                return;
            }
            if !keep_going() {
                let mut inner = held(&self.inner);
                if inner.chunks.is_empty() {
                    inner.scheduled = false;
                    return;
                }
                let mut ready = held(&READY);
                ready.queue.push_front(self.clone());
                let wake = usize::from(ready.idle > 0);
                drop(ready);
                drop(inner);
                wake_on(&WORK, wake);
                return;
            }
        }
    }

    /// Translates what there is (tests).
    #[cfg(test)]
    fn run(self: &Arc<Self>) {
        self.run_until(|| true);
    }

    /// Waits until all that was handed over of it by now is translated.
    fn caught_up(&self) {
        let mut inner = held(&self.inner);
        let target = inner.handed;
        if inner.translated < target {
            drop(inner);
            self.ask();
            inner = held(&self.inner);
        }
        inner.waiters += 1;
        while inner.translated < target {
            inner = self.moved.wait(inner).unwrap_or_else(|e| e.into_inner());
        }
        inner.waiters -= 1;
    }

    /// Translates `words` here: nothing of it is handed over nor being
    /// translated elsewhere ([`Front::here`]).
    fn translate_one(&self, words: Vec<u64>) {
        let back = {
            let mut inner = held(&self.inner);
            if inner.back == 0 {
                inner.back = back_list(self.kind) as usize;
            }
            inner.back as This
        };
        let closed = self.translate_on(back, &words);
        self.translated(words, closed, false);
    }

    /// [`translate`] of a stream, counted; whether it closed the list.
    fn translate_on(&self, back: This, stream: &[u64]) -> bool {
        let began = std::time::Instant::now();
        let span = crate::timeline::span("translate list chunk");
        #[cfg(not(test))]
        let (calls, closed) = if state_only_close(stream) {
            // A final chunk with only state: nothing reads it, so only RESET
            // and CLOSE are applied (the back list is reset and closed as the
            // stream says, without walking its state calls).
            let mut closed = false;
            let mut i = 0;
            while i < stream.len() {
                let (op, len) = (stream[i] & 0xffff, (stream[i] >> 16) as usize);
                let w = &stream[i + 1..i + 1 + len];
                i += 1 + len;
                match op {
                    RESET => {
                        let allocator: This = std::ptr::NonNull::<u64>::dangling().as_ptr().cast_const().cast();
                        super::reset(back, allocator, w[0] as This);
                    }
                    CLOSE => {
                        super::close(back);
                        closed = true;
                    }
                    _ => {}
                }
            }
            (0, closed)
        } else {
            translate(back, stream, || self.abandoned.load(Acquire))
        };
        #[cfg(test)]
        let (calls, closed) = tests::translate(back, stream);
        span.end();
        let us = began.elapsed().as_micros() as u64;
        STATS[0].fetch_add(calls, Relaxed);
        STATS[1].fetch_add(us, Relaxed);
        #[cfg(feature = "diagnostics")]
        if repeat::on() {
            held(&self.inner).us += us;
        }
        closed
    }

    /// A stream is translated (`handed`: one that was handed over).
    fn translated(&self, chunk: Vec<u64>, closed: bool, handed: bool) {
        let len = chunk.len() as u64;
        let mut inner = held(&self.inner);
        inner.kept.push(chunk);
        if handed {
            inner.translated += 1;
            self.translated_words.fetch_add(len, Relaxed);
            if inner.waiters > 0 {
                self.moved.notify_all();
            }
        }
        if closed {
            inner.closed = true;
            let kept = std::mem::take(&mut inner.kept);
            crate::timeline::point("recording closed", std::ptr::from_ref(self) as u64);
            #[cfg(feature = "diagnostics")]
            let us = std::mem::take(&mut inner.us);
            self.done.store(true, Release);
            self.moved.notify_all();
            drop(inner);
            #[cfg(feature = "diagnostics")]
            if repeat::on() {
                repeat::closed(&kept, us);
            }
            give_back(kept);
            STATS[2].fetch_add(1, Relaxed);
            // (Not in the tests, which have no line.)
            #[cfg(test)]
            let _ = crate::queue::line_moved;
            #[cfg(not(test))]
            crate::queue::line_moved();
        }
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        let inner = self.inner.get_mut().unwrap_or_else(|e| e.into_inner());
        give_back(inner.chunks.drain(..).chain(std::mem::take(&mut inner.kept)).collect());
        if inner.back != 0 {
            if !inner.closed {
                // Left in the middle.
                STATS[3].fetch_add(1, Relaxed);
                super::close(inner.back as This);
            }
            held(&BACKS).push(inner.back);
        }
    }
}

fn give_back(streams: Vec<Vec<u64>>) {
    if streams.iter().all(|s| s.capacity() == 0) {
        return;
    }
    let pool = words_pool();
    for mut s in streams {
        if s.capacity() != 0 && s.capacity() <= 16 * CHUNK {
            s.clear();
            let _ = pool.try_push(s);
        }
    }
}

/// A list of ours, closed (in the tests: none).
#[cfg(test)]
fn back_list(_kind: u32) -> This {
    std::ptr::NonNull::<u64>::dangling().as_ptr().cast_const().cast()
}

/// A list of ours, closed.
#[cfg(not(test))]
fn back_list(kind: u32) -> This {
    if let Some(back) = held(&BACKS).pop() {
        // SAFETY: a list of ours nobody uses.
        unsafe { (*(back as *mut List)).kind = kind };
        return back as This;
    }
    let list: This = Box::into_raw(super::boxed(kind, std::ptr::null(), false)).cast_const().cast();
    super::close(list);
    list
}

/// `DARNER_THIN_BACKGROUND_MAX` (unset or 0: off): the most workers at work
/// while one of them begins, or goes on with, a recording nothing asks for
/// yet. Every worker is started and stays there for what is asked for.
fn background_max() -> usize {
    static MAX: OnceLock<usize> = OnceLock::new();
    *MAX.get_or_init(|| {
        std::env::var("DARNER_THIN_BACKGROUND_MAX")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .unwrap_or(0)
    })
}

/// The workers at work above which speculative translation neither begins
/// nor goes on: the live workers, less the slots the shed withholds, capped
/// by `DARNER_THIN_BACKGROUND_MAX`. `usize::MAX` when neither is on.
fn background_limit() -> usize {
    let max = background_max();
    let shed = adaptive_shed().map_or(0, AdaptiveShed::slots);
    if max == 0 && shed == 0 {
        return usize::MAX;
    }
    let live = LIVE_WORKERS.load(Acquire);
    let threads = THREADS.load(Acquire);
    let available = threads.min(live).min(live.saturating_sub(shed).max(1));
    if max == 0 { available } else { available.min(max) }
}

/// Whether a worker may take a recording nothing asks for now.
fn background_room() -> bool {
    let limit = background_limit();
    limit == usize::MAX || ACTIVE_WORKERS.load(Acquire) < limit
}

/// Whether a recording in [`READY`] is asked for (a waiting submission or a
/// thread waits for it).
fn asked_ready() -> bool {
    held(&READY).queue.iter().any(|r| r.asked.load(Acquire))
}

/// `DARNER_THIN_EARLY_LARGE=1`: a large speculative list ahead of a small
/// front one, alternating with the oldest (off by default).
fn early_large() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("DARNER_THIN_EARLY_LARGE").is_some_and(|v| v == "1"))
}

/// `DARNER_THIN_SHED=1`: hold back speculative translators in two steps
/// while the line has work waiting or the queue is backed up (off by
/// default).
fn adaptive_shed() -> Option<&'static AdaptiveShed> {
    static SHED: OnceLock<Option<AdaptiveShed>> = OnceLock::new();
    SHED.get_or_init(|| {
        let on = std::env::var_os("DARNER_THIN_SHED").is_some_and(|v| v == "1");
        on.then(AdaptiveShed::default)
    })
    .as_ref()
}

/// Two steps of withheld speculative slots, with hysteresis: one after
/// [`Self::FIRST_MS`] of pressure, another after [`Self::SECOND_MS`], and one
/// given back per [`Self::RECOVER_MS`] of calm.
#[derive(Default)]
struct AdaptiveShed {
    /// Low two bits: slots withheld, bit 2: rising, upper bits: next step in
    /// milliseconds.
    state: AtomicU64,
    recovered: AtomicBool,
    steps: [AtomicU64; 2],
}

impl AdaptiveShed {
    const FIRST_MS: u64 = 8;
    const SECOND_MS: u64 = 24;
    const RECOVER_MS: u64 = 50;
    const RISING: u64 = 4;

    fn slots(&self) -> usize {
        (self.state.load(Acquire) & 3) as usize
    }

    fn observe(&self) {
        if self.state.load(Acquire) == 0 && !shed_busy() {
            return;
        }
        self.sample_with(shed_busy, || crate::host::now_ms());
    }

    fn sample_with(&self, mut busy: impl FnMut() -> bool, mut clock: impl FnMut() -> u64) {
        let mut old = self.state.load(Acquire);
        loop {
            let now = clock();
            let is_busy = busy();
            let slots = old & 3;
            let rising = old & Self::RISING != 0;
            let deadline = old >> 3;
            let next = if is_busy != rising {
                slots
            } else if deadline == 0 || now < deadline {
                return;
            } else if is_busy {
                slots + 1
            } else {
                slots - 1
            };
            let new = match (is_busy, next) {
                (false, 0) => 0,
                (false, _) => ((now + Self::RECOVER_MS) << 3) | next,
                (true, 0) => ((now + Self::FIRST_MS) << 3) | Self::RISING,
                (true, 1) => ((now + Self::SECOND_MS) << 3) | Self::RISING | 1,
                (true, _) => Self::RISING | 2,
            };
            match self.state.compare_exchange_weak(old, new, AcqRel, Acquire) {
                Ok(_) => {
                    if next < slots {
                        self.recovered.store(true, Release);
                    } else if next > slots {
                        self.steps[slots as usize].fetch_add(1, Relaxed);
                    }
                    return;
                }
                Err(actual) => old = actual,
            }
        }
    }

    fn wake_recovered(&self, wake: impl FnOnce()) {
        if self.recovered.load(Acquire) && self.recovered.swap(false, AcqRel) {
            wake();
        }
    }
}

/// Whether the line has work waiting or the queue is backed up: the pressure
/// the shed reacts to. JustCity has no streaming read age or mip detile
/// markers, so this uses the line's queued submissions and the queue's depth.
fn shed_busy() -> bool {
    crate::queue::queued() > 0 || held(&READY).queue.len() >= 4
}

fn observe_shed() {
    if let Some(shed) = adaptive_shed() {
        shed.observe();
        shed.wake_recovered(|| {
            let wake = {
                let ready = held(&READY);
                ready.idle.min(ready.queue.len())
            };
            wake_on(&WORK, wake);
        });
    }
}

fn wake_on(work: &Condvar, wake: usize) {
    if wake > 1 {
        work.notify_all();
    } else if wake == 1 {
        work.notify_one();
    }
}

/// Marks `recordings` asked for and puts them ahead of the speculative ones
/// in [`READY`], waking a worker for each.
fn ask_many(recordings: &[Arc<Recording>]) {
    if recordings.is_empty() {
        return;
    }
    let mut fresh = false;
    for r in recordings {
        fresh |= !r.asked.swap(true, AcqRel);
    }
    if !fresh {
        return;
    }
    let wake = {
        let mut ready = held(&READY);
        let mut asked = VecDeque::new();
        let mut rest = VecDeque::with_capacity(ready.queue.len());
        for r in ready.queue.drain(..) {
            if r.asked.load(Acquire) {
                asked.push_back(r);
            } else {
                rest.push_back(r);
            }
        }
        let n = asked.len();
        asked.extend(rest);
        ready.queue = asked;
        n.min(ready.idle)
    };
    wake_on(&WORK, wake);
    observe_shed();
}

/// Turns off the thread's power throttling (EcoQoS) so a translating worker
/// is not held at a lower clock: `SetThreadInformation(ThreadPowerThrottling)`
/// with `EXECUTION_SPEED` cleared. A no-op where the call is not available.
fn disable_thread_power_throttling() {
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadInformation, THREAD_POWER_THROTTLING_CURRENT_VERSION,
        THREAD_POWER_THROTTLING_EXECUTION_SPEED, THREAD_POWER_THROTTLING_STATE, ThreadPowerThrottling,
    };
    let state = THREAD_POWER_THROTTLING_STATE {
        Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: 0,
    };
    // SAFETY: a plain query of the current thread with a valid state.
    unsafe {
        let _ = SetThreadInformation(
            GetCurrentThread(),
            ThreadPowerThrottling,
            (&raw const state).cast(),
            size_of::<THREAD_POWER_THROTTLING_STATE>() as u32,
        );
    }
}

fn timeline_on() -> bool {
    #[cfg(all(windows, feature = "diagnostics"))]
    {
        crate::timeline::on()
    }
    #[cfg(not(all(windows, feature = "diagnostics")))]
    {
        false
    }
}

fn repeat_on() -> bool {
    #[cfg(feature = "diagnostics")]
    {
        repeat::on()
    }
    #[cfg(not(feature = "diagnostics"))]
    {
        false
    }
}

fn start() {
    // Default workers: min(4, max(2, logical / 4)) so 16-thread machines keep
    // four translators and the title's own threads the rest.
    let default_threads = std::thread::available_parallelism()
        .map(|n| (n.get() / 4).clamp(2, 4))
        .unwrap_or(2);
    let threads = std::env::var("DARNER_THIN_THREADS")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default_threads)
        .clamp(1, 32);
    THREADS.store(threads, Release);
    if early_large() {
        held(&READY).early_large = EarlyLarge::Scan;
    }
    for i in 0..threads {
        let worker = move || {
            crate::cores::keep_list_worker("darner-list");
            crate::queue::no_drain_here();
            disable_thread_power_throttling();
            LIVE_WORKERS.fetch_add(1, AcqRel);
            loop {
                observe_shed();
                let recording = {
                    let mut ready = held(&READY);
                    loop {
                        if let Some(at) = ready.queue.iter().position(|r| r.asked.load(Acquire)) {
                            break ready.queue.remove(at).unwrap();
                        }
                        if !ready.queue.is_empty() && background_room() {
                            break ready.pick(early_large()).unwrap();
                        }
                        ready.idle += 1;
                        let timed = background_max() != 0 || adaptive_shed().is_some_and(|s| s.slots() != 0);
                        if timed {
                            let (guard, _) = WORK
                                .wait_timeout(ready, std::time::Duration::from_millis(20))
                                .unwrap_or_else(|e| e.into_inner());
                            ready = guard;
                        } else {
                            ready = WORK.wait(ready).unwrap_or_else(|e| e.into_inner());
                        }
                        ready.idle -= 1;
                    }
                };
                ACTIVE_WORKERS.fetch_add(1, AcqRel);
                crate::timeline::point("recording dequeued", std::sync::Arc::as_ptr(&recording) as u64);
                let keep_going = || {
                    observe_shed();
                    recording.asked.load(Acquire)
                        || (ACTIVE_WORKERS.load(Acquire) <= background_limit() && !asked_ready())
                };
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| recording.run_until(keep_going))).is_err() {
                    crate::host::fail(format_args!("a thread that translates lists panicked"));
                }
                ACTIVE_WORKERS.fetch_sub(1, Release);
                let wake = {
                    let ready = held(&READY);
                    if ready.idle == 0 || ready.queue.is_empty() {
                        0
                    } else if ready.queue.iter().any(|r| r.asked.load(Acquire)) || background_room() {
                        1
                    } else {
                        0
                    }
                };
                wake_on(&WORK, wake);
            }
        };
        if let Err(e) = std::thread::Builder::new().name(format!("darner-list-{i}")).spawn(worker) {
            tracing::warn!(error = %e, "a thread less to translate lists");
        }
    }
    tracing::info!(threads, "list calls are written down and translated by threads of ours (DARNER_THIN=1)");
}

/// The recordings of submitted lists, in order (one that was not begun, or
/// one left out as state-only, is left out).
pub(crate) fn submitted(lists: &[This]) -> Arc<[Arc<Recording>]> {
    let seq = crate::heap_twin::stamp();
    let recordings: Vec<Arc<Recording>> = lists
        .iter()
        .filter(|l| !l.is_null())
        .filter_map(|&l| {
            // SAFETY: the title passes its lists, which nobody records into now.
            let front = unsafe { &mut (*l.cast_mut().cast::<List>()).thin };
            front.close();
            front.submitted = true;
            let recording = front.recording.clone();
            if seq != 0
                && let Some(r) = &recording
            {
                r.twin_seq.store(seq, std::sync::atomic::Ordering::SeqCst);
            }
            recording.filter(|r| !(r.done() && r.back().is_null()))
        })
        .collect();
    ask_many(&recordings);
    recordings.into()
}

/// For the frame-rate line.
pub(crate) fn line(frames: f64) {
    if !wanted() || !on() {
        return;
    }
    observe_shed();
    let s: Vec<f64> = STATS.iter().map(|s| s.swap(0, Relaxed) as f64 / frames).collect();
    tracing::info!(
        "list calls translated by threads of ours per frame (DARNER_THIN): {:.0} in {:.1} ms (all threads), {:.1} lists, {:.1} pieces; left in the middle {:.2}; bake draws translated at the call {:.2} ({:.0} since the last line), the title waited {:.2} ms a frame before them (DARNER_THIN_BAKE={}); repeated state calls left out {:.0}; empty lists left out {:.1}",
        s[0],
        s[1] / 1000.0,
        s[2],
        CHUNKS.swap(0, Relaxed) as f64 / frames,
        s[3],
        s[4],
        s[4] * frames,
        s[5] / 1000.0,
        in_order(),
        REPEATS.swap(0, Relaxed) as f64 / frames,
        EMPTY_LISTS_ELIDED.swap(0, Relaxed) as f64 / frames
    );
    #[cfg(feature = "diagnostics")]
    if repeat::on() {
        repeat::line(frames);
    }
}

#[inline]
fn front<'a>(this: This) -> &'a mut Front {
    // SAFETY: the title passes one of our lists; a list is recorded by one
    // thread at a time.
    unsafe { &mut (*this.cast_mut().cast::<List>()).thin }
}

/// An argument as a word.
trait Word: Copy {
    fn word(self) -> u64;
    fn unword(w: u64) -> Self;
}
macro_rules! words {
    ($($t:ty),*) => { $(impl Word for $t {
        #[inline]
        fn word(self) -> u64 { self as u64 }
        #[inline]
        fn unword(w: u64) -> Self { w as $t }
    })* };
}
words!(u8, u32, i32, u64, This);
impl Word for f32 {
    #[inline]
    fn word(self) -> u64 {
        u64::from(self.to_bits())
    }
    #[inline]
    fn unword(w: u64) -> Self {
        f32::from_bits(w as u32)
    }
}

/// Whether a state call written again right after itself is left out of the
/// stream (`DARNER_THIN_COALESCE=1`, off by default).
fn coalesce() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("DARNER_THIN_COALESCE").is_some_and(|v| v == "1"))
}

/// Calls left out as repeats since the last line of the log.
static REPEATS: AtomicU64 = AtomicU64::new(0);

/// Whether the call `op` with `args` is the one that begins at `last` in
/// `words` once more, with nothing written since, and run twice in a row it
/// does what it does run once: true of the plain ops up to `SET_PIPELINE`
/// (root arguments, the pipeline, topology, stencil reference, depth
/// bounds). Draws, dispatches, copies, writes and waits behind them do their
/// work each time and are never left out.
fn repeats(words: &[u64], last: Option<usize>, op: u64, args: &[u64]) -> bool {
    op <= Plain::SET_PIPELINE as u64
        && last.is_some_and(|at| {
            words.len() == at + 1 + args.len()
                && words[at] == op | (args.len() as u64) << 16
                && words[at + 1..] == *args
        })
}

/// The methods whose arguments are all plain values: the one the title calls,
/// and the call made of it later.
macro_rules! plain {
    ($($op:ident $name:ident = $was:path, ($($a:ident: $t:ty),*);)*) => {
        #[allow(clippy::upper_case_acronyms, non_camel_case_types)]
        #[repr(u64)]
        enum Plain { $($op),* , END }
        $(pub(super) extern "system" fn $name(this: This $(, $a: $t)*) {
            front(this).put(Plain::$op as u64, &[$(Word::word($a)),*]);
        })*
        /// Whether `op` was one of them; done on `list`.
        #[inline]
        fn run_plain(op: u64, list: This, w: &[u64]) -> bool {
            match op {
                $(n if n == Plain::$op as u64 => {
                    let mut words = w.iter();
                    $(let $a: $t = Word::unword(words.next().copied().unwrap_or(0));)*
                    let _ = words;
                    $was(list $(, $a)*);
                })*
                _ => return false,
            }
            true
        }
    };
}

plain! {
    TOPOLOGY topology = state::topology, (v: u32);
    STENCIL_REF stencil_ref = state::stencil_ref, (v: u32);
    DEPTH_BOUNDS depth_bounds = state::depth_bounds, (min: f32, max: f32);
    COMPUTE_TABLE compute_table = state::compute_table, (slot: u32, handle: u64);
    GRAPHICS_TABLE graphics_table = state::graphics_table, (slot: u32, handle: u64);
    COMPUTE_CONSTANT compute_constant = state::compute_constant, (slot: u32, value: u32, offset: u32);
    GRAPHICS_CONSTANT graphics_constant = state::graphics_constant, (slot: u32, value: u32, offset: u32);
    COMPUTE_VIEW compute_view = state::compute_view, (slot: u32, address: u64);
    GRAPHICS_VIEW graphics_view = state::graphics_view, (slot: u32, address: u64);
    SET_PIPELINE put_pipeline = super::set_pipeline, (pipeline: This);
    CLEAR_STATE put_clear_state = super::clear_state, (pipeline: This);
    DRAW draw = state::draw, (vertices: u32, instances: u32, first: u32, first_instance: u32);
    DRAW_INDEXED draw_indexed = state::draw_indexed, (indices: u32, instances: u32, first: u32, base: i32, first_instance: u32);
    DISPATCH dispatch = state::dispatch, (x: u32, y: u32, z: u32);
    DISPATCH_X dispatch_x = super::dispatch_x, (x: u32, y: u32, z: u32, flags: u32);
    DISPATCH_MESH dispatch_mesh = state::dispatch_mesh, (x: u32, y: u32, z: u32);
    DISPATCH_MESH_X dispatch_mesh_x = state::dispatch_mesh_x, (x: u32, flags: u64, indirect: u64, payload: u64);
    COPY_BUFFER copy_buffer_region = super::copy_buffer_region, (dst: This, dst_offset: u64, src: This, src_offset: u64, len: u64);
    COPY_RESOURCE copy_resource = super::copy_resource, (dst: This, src: This);
    COPY_RESOURCE_X copy_resource_x = super::copy_resource_x, (dst: This, src: This, flags: u32);
    COPY_MEMORY copy_memory = super::copy_memory, (dst: u64, src: u64, len: u64, flags: u32);
    RESOLVE resolve = super::resolve, (dst: This, dst_sub: u32, src: This, src_sub: u32, format: u32);
    EXECUTE_INDIRECT execute_indirect = super::execute_indirect, (signature: This, max: u32, arguments: This, offset: u64, count: This, count_offset: u64);
    WRITE32 write32 = super::write32, (address: u64, value: u32, flush: u32, flags: u32);
    WRITE64 write64 = super::write64, (address: u64, value: u64, flush: u32, flags: u32);
    WAIT_VALUE wait_value = super::wait_value, (address: u64, comparison: u32, reference: u64);
    WAIT_VALUE64 wait_value64 = super::wait_value64, (address: u64, comparison: u32, reference: u64);
    SYNC sync = super::sync, (flags: u32, control: u32, address: u64, size: u64);
    SAMPLE_MASK sample_mask = super::sample_mask_x, (mask: u64);
    BEGIN_QUERY record_begin_query = super::begin_query, (heap: This, kind: u32, index: u32);
    END_QUERY record_end_query = super::end_query, (heap: This, kind: u32, index: u32);
    RESOLVE_QUERIES record_resolve_queries = super::resolve_queries, (heap: This, kind: u32, first: u32, count: u32, buffer: This, offset: u64);
}

fn hold_query_objects(this: This, heap: This, kind: u32, buffer: This) {
    if kind > 1 || !crate::query::enabled() {
        return;
    }
    if let Some(recording) = &front(this).recording {
        let mut inner = held(&recording.inner);
        if !heap.is_null() {
            inner.query_objects.entry(heap as usize).or_insert_with(|| crate::query::Reference::heap(heap));
        }
        if !buffer.is_null() {
            inner.query_objects.entry(buffer as usize).or_insert_with(|| crate::query::Reference::buffer(buffer));
        }
    }
}

extern "system" fn begin_query(this: This, heap: This, kind: u32, index: u32) {
    hold_query_objects(this, heap, kind, std::ptr::null());
    record_begin_query(this, heap, kind, index);
}

extern "system" fn end_query(this: This, heap: This, kind: u32, index: u32) {
    hold_query_objects(this, heap, kind, std::ptr::null());
    record_end_query(this, heap, kind, index);
}

extern "system" fn resolve_queries(this: This, heap: This, kind: u32, first: u32, count: u32, buffer: This, offset: u64) {
    hold_query_objects(this, heap, kind, buffer);
    record_resolve_queries(this, heap, kind, first, count, buffer, offset);
}

const fn after(n: u64) -> u64 {
    Plain::END as u64 + n
}
const RESET: u64 = after(0);
const CLOSE: u64 = after(1);
const UPLOAD: u64 = after(2);
const BARRIER: u64 = after(3);
const BARRIER_GROUPS: u64 = after(4);
const VIEWPORTS: u64 = after(5);
const SCISSORS: u64 = after(6);
const BLEND_FACTOR: u64 = after(7);
const HEAPS: u64 = after(8);
const COMPUTE_CONSTANTS: u64 = after(9);
const GRAPHICS_CONSTANTS: u64 = after(10);
const INDEX_BUFFER: u64 = after(11);
const VERTEX_BUFFERS: u64 = after(12);
const TARGETS: u64 = after(13);
const CLEAR_RTV: u64 = after(14);
const CLEAR_DSV: u64 = after(15);
const COPY_TEXTURE: u64 = after(16);
/// Work of ours (`super::external`), boxed.
const EXTERNAL: u64 = after(17);

/// Calls that only set state on the list: a list of them alone draws and
/// copies nothing, so it is not translated at all ([`Front::close`]).
/// RESET's initial pipeline is just stored; SET_PIPELINE logs first use,
/// TOPOLOGY can warn once, TABLE can populate persistent layouts and TARGETS
/// can publish G-buffer bindings, so those and every unknown opcode are
/// work. Barriers and waits are work too: they must not be lost.
#[inline]
const fn is_pure_state_op(op: u64) -> bool {
    matches!(
        op,
        RESET | CLOSE | VIEWPORTS | SCISSORS | BLEND_FACTOR | HEAPS | COMPUTE_CONSTANTS
            | GRAPHICS_CONSTANTS | INDEX_BUFFER | VERTEX_BUFFERS
    ) || op == Plain::COMPUTE_CONSTANT as u64
        || op == Plain::GRAPHICS_CONSTANT as u64
        || (!cfg!(feature = "diagnostics")
            && (op == Plain::STENCIL_REF as u64
                || op == Plain::DEPTH_BOUNDS as u64
                || op == Plain::COMPUTE_VIEW as u64
                || op == Plain::GRAPHICS_VIEW as u64))
}

/// Writes down work of ours at this place of a title list's stream
/// ([`super::external`]); gives it back if the list is not written down.
pub(super) fn put_external(this: This, work: super::External) -> Result<(), super::External> {
    if !wanted() || !on() {
        return Err(work);
    }
    let front = front(this);
    if front.closed || front.recording.is_none() {
        return Err(work);
    }
    front.put(EXTERNAL, &[Box::into_raw(Box::new(work)) as u64]);
    Ok(())
}

/// The bytes of `count` things at `items` (none if null).
fn bytes_of<'a, T>(items: *const T, count: usize) -> &'a [u8] {
    if items.is_null() || count == 0 {
        return &[];
    }
    // SAFETY: the title passes `count` items.
    unsafe { std::slice::from_raw_parts(items.cast(), count * size_of::<T>()) }
}

/// Where the things are in a stream (null for none).
fn at<T>(w: &[u64], from: usize, count: usize) -> *const T {
    if count == 0 || from >= w.len() { std::ptr::null() } else { w[from..].as_ptr().cast() }
}

/// [`at`] where an empty array is not null.
fn at_or<T>(w: &[u64], from: usize) -> *const T {
    // SAFETY: at most one past the end.
    unsafe { w.as_ptr().add(from.min(w.len())).cast() }
}

/// A view's record as it is now (zeros for no view), so that its slot may be
/// written again: the copy stands for the handle.
fn record(handle: u64) -> [u64; RECORD] {
    let mut words = [0u64; RECORD];
    if handle != 0 {
        // SAFETY: a descriptor slot the title passes (they are larger).
        unsafe {
            std::ptr::copy_nonoverlapping(handle as *const u8, words.as_mut_ptr().cast(), size_of::<RtvRecord>())
        };
    }
    words
}
const RECORD: usize = size_of::<RtvRecord>().div_ceil(8);

extern "system" fn set_pipeline(this: This, pipeline: This) {
    // Before it is written down: the bind is the first call translated at
    // the call, or the first written down again ([`in_order`]).
    front(this).bound(bakes(pipeline));
    put_pipeline(this, pipeline);
}
pub(super) extern "system" fn clear_state(this: This, pipeline: This) {
    front(this).bound(bakes(pipeline));
    put_clear_state(this, pipeline);
}
extern "system" fn list_close(this: This) -> HRESULT {
    front(this).close();
    S_OK
}
extern "system" fn list_reset(this: This, allocator: This, pipeline: This) -> HRESULT {
    if allocator.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: the title passes one of our lists.
    let kind = unsafe { (*this.cast::<List>()).kind };
    front(this).begin(kind, pipeline);
    S_OK
}
extern "system" fn list_reset_x(this: This, allocator: This, pipeline: This, _flags: u32) -> HRESULT {
    list_reset(this, allocator, pipeline)
}
extern "system" fn allocate_upload(this: This, size: u64, alignment: u64) -> *mut u8 {
    let align = usize::try_from(alignment).unwrap_or(0).max(16);
    let Some(len) = usize::try_from(size).ok().and_then(|s| s.checked_add(align)) else {
        return std::ptr::null_mut();
    };
    if this.is_null() || !align.is_power_of_two() {
        return std::ptr::null_mut();
    }
    let front = front(this);
    if front.closed || front.recording.is_none() {
        return std::ptr::null_mut();
    }
    let Some(mut block) = Upload::new(len) else {
        return std::ptr::null_mut();
    };
    let start = block.start();
    // SAFETY: the offset is below `align`, so `size` bytes fit after it.
    let place = unsafe { start.add(start.align_offset(align)) };
    front.put(UPLOAD, &[Box::into_raw(Box::new(block)) as u64]);
    place
}
extern "system" fn barrier(this: This, count: u32, barriers: *const Barrier) -> u32 {
    if !barriers.is_null() {
        front(this).put_with(BARRIER, &[u64::from(count)], &[bytes_of(barriers, count as usize)]);
    }
    0
}
extern "system" fn barrier_groups(this: This, count: u32, groups: *const u8) {
    if count > 0 && crate::host::place::narrow_groups() {
        match super::pack_barrier_groups(count, groups) {
            super::PackedGroups::Skip => {
                crate::host::place::NARROW_STATS[1].fetch_add(1, Relaxed);
                // Keep a zero-item marker so replay still invokes `state.synced()`.
                front(this).put(BARRIER_GROUPS, &[1u64 << 63]);
                return;
            }
            super::PackedGroups::Narrow(items) => {
                front(this).put_with(
                    BARRIER_GROUPS,
                    &[u64::from(items.len() as u32) | (1u64 << 63)],
                    &[bytes_of(items.as_ptr(), items.len())],
                );
                return;
            }
            super::PackedGroups::Global => {}
        }
    }
    front(this).put(BARRIER_GROUPS, &[u64::from(count)]);
}
extern "system" fn viewports(this: This, count: u32, items: *const D3D12_VIEWPORT) {
    let count = if items.is_null() { 0 } else { count };
    front(this).put_with(VIEWPORTS, &[u64::from(count)], &[bytes_of(items, count as usize)]);
}
extern "system" fn scissors(this: This, count: u32, items: *const RECT) {
    let count = if items.is_null() { 0 } else { count };
    front(this).put_with(SCISSORS, &[u64::from(count)], &[bytes_of(items, count as usize)]);
}
extern "system" fn blend_factor(this: This, factor: *const [f32; 4]) {
    let given = !factor.is_null();
    front(this).put_with(BLEND_FACTOR, &[u64::from(given)], &[bytes_of(factor, usize::from(given))]);
}
extern "system" fn heaps(this: This, count: u32, items: *const This) {
    let count = if items.is_null() { 0 } else { count };
    front(this).put_with(HEAPS, &[u64::from(count)], &[bytes_of(items, count as usize)]);
}
fn constants(this: This, op: u64, slot: u32, count: u32, values: *const u32, offset: u32) {
    let count = if values.is_null() { 0 } else { count };
    front(this).put_with(
        op,
        &[u64::from(slot) | u64::from(offset) << 32, u64::from(count)],
        &[bytes_of(values, count as usize)],
    );
}
extern "system" fn compute_constants(this: This, slot: u32, count: u32, values: *const u32, offset: u32) {
    constants(this, COMPUTE_CONSTANTS, slot, count, values, offset);
}
extern "system" fn graphics_constants(this: This, slot: u32, count: u32, values: *const u32, offset: u32) {
    constants(this, GRAPHICS_CONSTANTS, slot, count, values, offset);
}
extern "system" fn index_buffer(this: This, view: *const IndexView) {
    let given = !view.is_null();
    front(this).put_with(INDEX_BUFFER, &[u64::from(given)], &[bytes_of(view, usize::from(given))]);
}
extern "system" fn vertex_buffers(this: This, start: u32, count: u32, views: *const VertexView) {
    let given = !views.is_null();
    front(this).put_with(
        VERTEX_BUFFERS,
        &[u64::from(start) | u64::from(count) << 32, u64::from(given)],
        &[bytes_of(views, count as usize)],
    );
}
extern "system" fn targets(this: This, count: u32, handles: *const u64, one_range: i32, depth: *const u64) {
    let count = if handles.is_null() { 0 } else { (count as usize).min(8) };
    // SAFETY: the title passes a handle or null.
    let depth = unsafe { depth.as_ref() }.copied().unwrap_or(0);
    let mut records = [0u64; RECORD * 9];
    let mut present = 0u64;
    for i in 0..count {
        // SAFETY: the title passes `count` handles, or the first of a range
        // of views of 128 bytes.
        let handle = unsafe { if one_range != 0 { *handles + 128 * i as u64 } else { *handles.add(i) } };
        present |= u64::from(handle != 0) << i;
        records[i * RECORD..(i + 1) * RECORD].copy_from_slice(&record(handle));
    }
    records[count * RECORD..(count + 1) * RECORD].copy_from_slice(&record(depth));
    let records = &records[..(count + 1) * RECORD];
    front(this).put_with(
        TARGETS,
        &[count as u64, present, u64::from(depth != 0)],
        &[bytes_of(records.as_ptr(), records.len())],
    );
}
extern "system" fn clear_rtv(this: This, handle: u64, color: *const [f32; 4], count: u32, rects: *const Rect) {
    if handle == 0 || color.is_null() {
        return;
    }
    let count = if rects.is_null() { 0 } else { count };
    let view = record(handle);
    front(this).put_with(
        CLEAR_RTV,
        &[u64::from(count)],
        &[bytes_of(view.as_ptr(), RECORD), bytes_of(color, 1), bytes_of(rects, count as usize)],
    );
}
extern "system" fn clear_dsv(
    this: This,
    handle: u64,
    flags: u32,
    depth: f32,
    stencil: u8,
    count: u32,
    rects: *const Rect,
) {
    if handle == 0 || flags & 3 == 0 {
        return;
    }
    let count = if rects.is_null() { 0 } else { count };
    let view = record(handle);
    front(this).put_with(
        CLEAR_DSV,
        &[u64::from(count), u64::from(flags) | u64::from(stencil) << 32, Word::word(depth)],
        &[bytes_of(view.as_ptr(), RECORD), bytes_of(rects, count as usize)],
    );
}
extern "system" fn copy_texture_region(
    this: This,
    dst: *const CopyLocation,
    x: u32,
    y: u32,
    z: u32,
    src: *const CopyLocation,
    source_box: *const [u32; 6],
) {
    if dst.is_null() || src.is_null() {
        return;
    }
    let boxed = !source_box.is_null();
    front(this).put_with(
        COPY_TEXTURE,
        &[u64::from(x) | u64::from(y) << 32, u64::from(z) | u64::from(boxed) << 32],
        &[bytes_of(dst, 1), bytes_of(src, 1), bytes_of(source_box, usize::from(boxed))],
    );
}
#[allow(clippy::too_many_arguments)] // the method's own arguments
extern "system" fn copy_texture_region_x(
    this: This,
    dst: *const CopyLocation,
    x: u32,
    y: u32,
    z: u32,
    src: *const CopyLocation,
    source_box: *const [u32; 6],
    _flags: u32,
) {
    copy_texture_region(this, dst, x, y, z, src, source_box);
}

/// Calls that only bind or set state: the card runs nothing for them, so a
/// full wait after them waits for no more than one before them
/// ([`super::wait_share`]).
fn binds_only(op: u64) -> bool {
    [
        Plain::TOPOLOGY as u64,
        Plain::STENCIL_REF as u64,
        Plain::DEPTH_BOUNDS as u64,
        Plain::COMPUTE_TABLE as u64,
        Plain::GRAPHICS_TABLE as u64,
        Plain::COMPUTE_CONSTANT as u64,
        Plain::GRAPHICS_CONSTANT as u64,
        Plain::COMPUTE_VIEW as u64,
        Plain::GRAPHICS_VIEW as u64,
        Plain::SET_PIPELINE as u64,
        Plain::CLEAR_STATE as u64,
        Plain::SAMPLE_MASK as u64,
        VIEWPORTS,
        SCISSORS,
        BLEND_FACTOR,
        HEAPS,
        COMPUTE_CONSTANTS,
        GRAPHICS_CONSTANTS,
        INDEX_BUFFER,
        VERTEX_BUFFERS,
    ]
    .contains(&op)
}

/// The calls that may record a full wait, and nothing else on the card.
fn waits(op: u64) -> bool {
    op == BARRIER || op == BARRIER_GROUPS || op == Plain::SYNC as u64
}

/// Ends [`super::QUIET`] when a stream is done, also if it unwinds.
struct Quiet;

impl Drop for Quiet {
    fn drop(&mut self) {
        super::QUIET.set(None);
    }
}

/// Whether `stream` holds only state calls, RESET and CLOSE, and closes the
/// list: a final chunk with no work, whose state nothing reads.
fn state_only_close(stream: &[u64]) -> bool {
    let mut i = 0;
    let mut close = false;
    while i < stream.len() {
        let (op, len) = (stream[i] & 0xffff, (stream[i] >> 16) as usize);
        if i + 1 + len > stream.len() {
            return false;
        }
        i += 1 + len;
        if op == CLOSE {
            close = true;
        } else if op != RESET && !is_pure_state_op(op) {
            return false;
        }
    }
    close
}

/// Makes the calls of a stream on `list`: how many, and whether the last one
/// closed it. Once `left` says so only what must not be lost is done.
fn translate(list: This, stream: &[u64], left: impl Fn() -> bool) -> (u64, bool) {
    let (mut i, mut calls, mut closed) = (0, 0, false);
    let mut skip = left();
    let share = super::wait_share();
    let _quiet = share.then(|| {
        super::QUIET.set(Some(0));
        Quiet
    });
    while i < stream.len() {
        let (op, len) = (stream[i] & 0xffff, (stream[i] >> 16) as usize);
        let w = &stream[i + 1..i + 1 + len];
        i += 1 + len;
        calls += 1;
        if calls % 64 == 0 {
            skip = left();
        }
        if op == UPLOAD {
            // SAFETY: made by `allocate_upload`, named once.
            let block = *unsafe { Box::from_raw(w[0] as *mut Upload) };
            // SAFETY: a list of ours.
            let uploads = unsafe { &(*list.cast::<List>()).uploads };
            held(uploads).push(block);
            continue;
        }
        if op == EXTERNAL {
            // SAFETY: made by `put_external`, named once.
            let work = *unsafe { Box::from_raw(w[0] as *mut super::External) };
            if share {
                super::QUIET.set(Some(0));
            }
            // (A recording let go of drops it unrun.)
            if !skip {
                super::run_external(list, work);
            }
            continue;
        }
        if skip && op != CLOSE && op != RESET {
            continue;
        }
        if share && !binds_only(op) && !waits(op) {
            super::QUIET.set(Some(0));
        }
        if run_plain(op, list, w) {
            continue;
        }
        let n = w.first().map_or(0, |&n| n as usize);
        match op {
            RESET => {
                // (Only whether there is an allocator is looked at.)
                let allocator: This = std::ptr::NonNull::<u64>::dangling().as_ptr().cast_const().cast();
                super::reset(list, allocator, w[0] as This);
            }
            CLOSE => {
                super::close(list);
                closed = true;
            }
            BARRIER => {
                super::barrier(list, n as u32, at_or(w, 1));
            }
            BARRIER_GROUPS => {
                if w[0] & (1u64 << 63) != 0 {
                    super::replay_narrow_barrier_groups(list, (w[0] & 0xFFFF_FFFF) as usize, at_or(w, 1));
                } else {
                    super::barrier_groups(list, n as u32, std::ptr::null());
                }
            }
            VIEWPORTS => state::viewports(list, n as u32, at(w, 1, n)),
            SCISSORS => state::scissors(list, n as u32, at(w, 1, n)),
            BLEND_FACTOR => state::blend_factor(list, at(w, 1, n)),
            HEAPS => state::heaps(list, n as u32, at(w, 1, n)),
            COMPUTE_CONSTANTS => {
                state::compute_constants(list, w[0] as u32, w[1] as u32, at(w, 2, w[1] as usize), (w[0] >> 32) as u32)
            }
            GRAPHICS_CONSTANTS => {
                state::graphics_constants(list, w[0] as u32, w[1] as u32, at(w, 2, w[1] as usize), (w[0] >> 32) as u32)
            }
            INDEX_BUFFER => state::index_buffer(list, at(w, 1, n)),
            VERTEX_BUFFERS => {
                let views = if w[1] != 0 { at_or(w, 2) } else { std::ptr::null() };
                state::vertex_buffers(list, w[0] as u32, (w[0] >> 32) as u32, views);
            }
            TARGETS => {
                let mut handles = [0u64; 8];
                let place = |k: usize| w[3 + k * RECORD..].as_ptr() as u64;
                for (k, h) in handles.iter_mut().enumerate().take(n) {
                    if w[1] >> k & 1 != 0 {
                        *h = place(k);
                    }
                }
                let depth = if w[2] != 0 { place(n) } else { 0 };
                state::targets(list, n as u32, handles.as_ptr(), 0, &depth);
            }
            CLEAR_RTV => {
                super::clear_rtv(
                    list,
                    w[1..].as_ptr() as u64,
                    at_or(w, 1 + RECORD),
                    n as u32,
                    at(w, 1 + RECORD + 2, n),
                );
            }
            CLEAR_DSV => {
                super::clear_dsv(
                    list,
                    w[3..].as_ptr() as u64,
                    w[1] as u32,
                    Word::unword(w[2]),
                    (w[1] >> 32) as u8,
                    n as u32,
                    at(w, 3 + RECORD, n),
                );
            }
            COPY_TEXTURE => {
                let step = size_of::<CopyLocation>().div_ceil(8);
                let boxed = (w[1] >> 32) as usize;
                super::copy_texture_region(
                    list,
                    at_or(w, 2),
                    w[0] as u32,
                    (w[0] >> 32) as u32,
                    w[1] as u32,
                    at_or(w, 2 + step),
                    at(w, 2 + 2 * step, boxed),
                );
            }
            _ => {}
        }
    }
    (calls, closed)
}

/// The table of a list whose calls are written down: that of the others with
/// the methods that record replaced (slots as in [`super::METHODS`]).
pub(super) const fn table(newer: bool) -> [*const (); 160] {
    let mut f = super::list_table(newer);
    let mut i = 0;
    while i < MINE.len() {
        let (slot, method) = MINE[i];
        f[if newer { newer_slot(slot) } else { slot }] = method;
        i += 1;
    }
    if newer {
        f[142] = sample_mask as *const ();
        f[146] = barrier_groups as *const ();
        f[148] = allocate_upload as *const ();
    }
    f
}

const MINE: [(usize, *const ()); 55] = [
    (9, list_close as *const ()),
    (10, list_reset as *const ()),
    (11, clear_state as *const ()),
    (12, draw as *const ()),
    (13, draw_indexed as *const ()),
    (14, dispatch as *const ()),
    (15, copy_buffer_region as *const ()),
    (16, copy_texture_region as *const ()),
    (17, copy_resource as *const ()),
    (19, resolve as *const ()),
    (20, topology as *const ()),
    (21, viewports as *const ()),
    (22, scissors as *const ()),
    (23, blend_factor as *const ()),
    (24, stencil_ref as *const ()),
    (25, set_pipeline as *const ()),
    (26, barrier as *const ()),
    (28, begin_query as *const ()),
    (29, end_query as *const ()),
    (30, resolve_queries as *const ()),
    (32, heaps as *const ()),
    (35, compute_table as *const ()),
    (36, graphics_table as *const ()),
    (37, compute_constant as *const ()),
    (38, graphics_constant as *const ()),
    (39, compute_constants as *const ()),
    (40, graphics_constants as *const ()),
    (41, compute_view as *const ()),
    (42, graphics_view as *const ()),
    (43, compute_view as *const ()),
    (44, graphics_view as *const ()),
    (45, compute_view as *const ()),
    (46, graphics_view as *const ()),
    (47, index_buffer as *const ()),
    (48, vertex_buffers as *const ()),
    (50, targets as *const ()),
    (51, clear_dsv as *const ()),
    (52, clear_rtv as *const ()),
    // These go through `external`, which writes them down in their order.
    (53, super::clear_uav_uint as *const ()),
    (54, super::clear_uav_float as *const ()),
    (59, execute_indirect as *const ()),
    (60, copy_memory as *const ()),
    (68, depth_bounds as *const ()),
    (69, write32 as *const ()),
    (70, write64 as *const ()),
    (71, wait_value as *const ()),
    (72, wait_value64 as *const ()),
    (78, dispatch_x as *const ()),
    (83, copy_texture_region_x as *const ()),
    (84, copy_resource_x as *const ()),
    (98, dispatch_mesh_x as *const ()),
    (127, dispatch_mesh as *const ()),
    (129, sync as *const ()),
    (130, sync as *const ()),
    (137, list_reset_x as *const ()),
];

/// `DARNER_THIN_REPEAT=1`: counts what of each translated list came one to
/// three frames before word for word (an upload's block left out): whole
/// lists, lists of the same calls with other words, single calls, and draws
/// with the calls since the draw before. What translating a list once and
/// running it again could save. Off by default; it only counts.
#[cfg(feature = "diagnostics")]
mod repeat {
    use super::*;
    use std::collections::HashMap;
    use std::sync::LazyLock;

    pub(super) fn on() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| std::env::var_os("DARNER_THIN_REPEAT").is_some_and(|v| v == "1"))
    }

    /// Lists, again, their us; same calls again; calls, again; indirect, again;
    /// draws, again; draws with their state again, the calls of those.
    static COUNTS: [AtomicU64; 12] = [const { AtomicU64::new(0) }; 12];

    /// Hash to the frame it was last seen in.
    #[derive(Default)]
    struct Seen {
        frame: u64,
        lists: HashMap<u64, u64>,
        shapes: HashMap<u64, u64>,
        calls: HashMap<u64, u64>,
        groups: HashMap<u64, u64>,
    }
    static SEEN: LazyLock<Mutex<Seen>> = LazyLock::new(Mutex::default);

    fn mix(h: u64, w: u64) -> u64 {
        (h.rotate_left(5) ^ w).wrapping_mul(0x517c_c1b7_2722_0a95)
    }

    /// Seen in one of the three frames before `now`.
    fn again(m: &mut HashMap<u64, u64>, h: u64, now: u64) -> bool {
        m.insert(h, now).is_some_and(|f| f < now && f + 3 >= now)
    }

    fn is_draw(op: u64) -> bool {
        [Plain::DRAW, Plain::DRAW_INDEXED, Plain::DISPATCH, Plain::DISPATCH_X, Plain::DISPATCH_MESH]
            .into_iter()
            .chain([Plain::DISPATCH_MESH_X, Plain::EXECUTE_INDIRECT])
            .any(|p| p as u64 == op)
    }

    /// A list closed after `us` microseconds of translation; `kept` its words.
    pub(super) fn closed(kept: &[Vec<u64>], us: u64) {
        let (mut list, mut shape, mut group, mut in_group) = (0u64, 0u64, 0u64, 0u64);
        let mut calls: Vec<(u64, u64)> = Vec::new();
        let mut groups: Vec<(u64, u64)> = Vec::new();
        for stream in kept {
            let mut i = 0;
            while i < stream.len() {
                let head = stream[i];
                let (op, len) = (head & 0xffff, (head >> 16) as usize);
                let w = &stream[i + 1..i + 1 + len];
                i += 1 + len;
                if op == UPLOAD {
                    continue;
                }
                let call = w.iter().fold(mix(0, head), |h, &x| mix(h, x));
                list = mix(list, call);
                shape = mix(shape, op);
                group = mix(group, call);
                in_group += 1;
                calls.push((call, op));
                if is_draw(op) {
                    groups.push((group, in_group));
                    (group, in_group) = (0, 0);
                }
            }
        }
        let now = crate::queue::presented();
        let mut seen = held(&SEEN);
        let s = &mut *seen;
        if s.frame != now {
            s.frame = now;
            for m in [&mut s.lists, &mut s.shapes, &mut s.calls, &mut s.groups] {
                m.retain(|_, f| *f + 3 >= now);
            }
        }
        let mut c = [0u64; 12];
        c[0] = 1;
        if again(&mut s.lists, list, now) {
            c[1] = 1;
            c[2] = us;
        }
        c[3] = again(&mut s.shapes, shape, now) as u64;
        for &(h, op) in &calls {
            let a = again(&mut s.calls, h, now) as u64;
            c[4] += 1;
            c[5] += a;
            if op == Plain::EXECUTE_INDIRECT as u64 {
                c[6] += 1;
                c[7] += a;
            }
            if is_draw(op) {
                c[8] += 1;
                c[9] += a;
            }
        }
        for &(h, n) in &groups {
            if again(&mut s.groups, h, now) {
                c[10] += 1;
                c[11] += n;
            }
        }
        drop(seen);
        for (k, v) in c.into_iter().enumerate() {
            COUNTS[k].fetch_add(v, Relaxed);
        }
    }

    pub(super) fn line(frames: f64) {
        let c: Vec<f64> = COUNTS.iter().map(|c| c.swap(0, Relaxed) as f64 / frames).collect();
        tracing::info!(
            "translated lists word for word as one to three frames before, per frame (DARNER_THIN_REPEAT): lists {:.1} of {:.1} ({:.1} ms of translation), same calls {:.1}; calls {:.0} of {:.0}, indirect {:.0} of {:.0}, draws {:.0} of {:.0}; draws with the calls in front {:.0} ({:.0} calls)",
            c[1],
            c[0],
            c[2] / 1000.0,
            c[3],
            c[5],
            c[4],
            c[7],
            c[6],
            c[9],
            c[8],
            c[10],
            c[11]
        );
    }
}

#[cfg(test)]
mod repeat_tests {
    use super::{CLOSE, Plain, repeats};

    /// A stream holding one call, and where it begins (behind another word).
    fn written(op: u64, args: &[u64]) -> (Vec<u64>, Option<usize>) {
        let mut words = vec![7, op | (args.len() as u64) << 16];
        words.extend_from_slice(args);
        (words, Some(1))
    }

    fn after(first: (u64, &[u64]), op: u64, args: &[u64]) -> bool {
        let (words, last) = written(first.0, first.1);
        repeats(&words, last, op, args)
    }

    #[test]
    fn a_state_call_written_again_is_a_repeat() {
        let pipeline = Plain::SET_PIPELINE as u64;
        let table = Plain::GRAPHICS_TABLE as u64;
        assert!(after((pipeline, &[0x1000]), pipeline, &[0x1000]));
        assert!(after((table, &[2, 0x5000]), table, &[2, 0x5000]));
    }

    #[test]
    fn another_call_or_other_words_are_not() {
        let table = Plain::GRAPHICS_TABLE as u64;
        assert!(!after((table, &[2, 0x5000]), table, &[2, 0x5008]));
        assert!(!after(
            (table, &[2, 0x5000]),
            Plain::COMPUTE_TABLE as u64,
            &[2, 0x5000]
        ));
        // The words that end a call are not taken for a call: a draw whose
        // base vertex is 4 and first instance 0 (TOPOLOGY's number), then
        // topology 4.
        let draw = Plain::DRAW_INDEXED as u64;
        assert!(!after(
            (draw, &[36, 1, 0, 4, 0]),
            Plain::TOPOLOGY as u64,
            &[4]
        ));
        // A constant at the offset that is CLOSE's number, then the close.
        assert!(!after(
            (Plain::COMPUTE_CONSTANT as u64, &[0, 7, CLOSE]),
            CLOSE,
            &[]
        ));
    }

    #[test]
    fn work_is_done_each_time() {
        for op in [
            Plain::DRAW,
            Plain::DISPATCH,
            Plain::COPY_RESOURCE,
            Plain::WRITE32,
            Plain::SYNC,
        ] {
            let op = op as u64;
            assert!(!after((op, &[1, 1, 1]), op, &[1, 1, 1]));
        }
        assert!(!after((CLOSE, &[]), CLOSE, &[]));
    }

    #[test]
    fn nothing_may_be_written_between() {
        let table = Plain::GRAPHICS_TABLE as u64;
        let (mut words, last) = written(table, &[2, 0x5000]);
        words.push(0);
        assert!(!repeats(&words, last, table, &[2, 0x5000]));
        assert!(!repeats(&words, None, table, &[2, 0x5000]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// The pipeline the tests take for one of the bake's.
    pub(super) const BAKE: This = 0x1000 as This;

    /// What the tests' translation saw: the value of each `TOPOLOGY` call,
    /// and whether the title's thread translated it.
    static LOG: Mutex<Vec<(u64, bool)>> = Mutex::new(Vec::new());
    thread_local! { static TITLE: Cell<bool> = const { Cell::new(false) }; }

    /// [`super::translate`] in the tests: no list is made, the calls are
    /// written into [`LOG`].
    pub(super) fn translate(_list: This, stream: &[u64]) -> (u64, bool) {
        let (mut i, mut calls, mut closed) = (0, 0, false);
        while i < stream.len() {
            let (op, len) = (stream[i] & 0xffff, (stream[i] >> 16) as usize);
            let w = &stream[i + 1..i + 1 + len];
            i += 1 + len;
            calls += 1;
            if op == CLOSE {
                closed = true;
            } else if op == Plain::TOPOLOGY as u64 {
                held(&LOG).push((w[0], TITLE.get()));
            }
        }
        (calls, closed)
    }

    /// A list that binds a pipeline of the bake is translated at the
    /// title's calls from there on, after what it and other lists handed
    /// over before, and written down again once it binds another; the
    /// other lists are not.
    #[test]
    fn a_bake_is_translated_at_the_call_after_what_came_before() {
        TITLE.set(true);
        let stop = Arc::new(AtomicBool::new(false));
        // A slow thread of ours.
        let worker = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                loop {
                    let next = {
                        let ready = held(&READY);
                        let (mut ready, _) = WORK
                            .wait_timeout_while(ready, std::time::Duration::from_millis(10), |r| r.queue.is_empty())
                            .unwrap_or_else(|e| e.into_inner());
                        ready.queue.pop_front()
                    };
                    match next {
                        Some(r) => {
                            std::thread::sleep(std::time::Duration::from_millis(20));
                            r.run();
                        }
                        None if stop.load(Acquire) => break,
                        None => {}
                    }
                }
            })
        };
        let topology = Plain::TOPOLOGY as u64;
        let (mut a, mut b) = (Front::default(), Front::default());
        a.begin(0, std::ptr::null());
        b.begin(0, std::ptr::null());
        b.put(topology, &[1]);
        b.hand_over();
        a.put(topology, &[2]);
        assert!(held(&LOG).is_empty());
        a.bound(bakes(BAKE));
        {
            let mut log = held(&LOG).clone();
            log.sort();
            assert_eq!(log, [(1, false), (2, false)]);
        }
        a.put(topology, &[3]);
        assert_eq!(held(&LOG).last(), Some(&(3, true)));
        b.put(topology, &[4]);
        a.bound(bakes(std::ptr::null()));
        a.put(topology, &[5]);
        assert_eq!(held(&LOG).len(), 3);
        a.close();
        b.close();
        a.recording.as_ref().unwrap().wait();
        b.recording.as_ref().unwrap().wait();
        let log = held(&LOG).clone();
        assert_eq!(log.len(), 5);
        assert!(log[3..].contains(&(4, false)) && log[3..].contains(&(5, false)));
        stop.store(true, Release);
        worker.join().unwrap();
    }

    /// Every method of the tables that records is written down too: what is
    /// left in both tables alike records nothing.
    #[test]
    fn every_recording_method_is_written_down() {
        const NOTHING: [usize; 14] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 33, 34, 73, 99, 124];
        let mine: Vec<usize> = MINE.iter().map(|m| m.0).collect();
        for (slot, _) in METHODS.iter().chain(MORE_METHODS.iter()) {
            assert!(mine.contains(slot) != NOTHING.contains(slot), "slot {slot}");
        }
        for &slot in &mine {
            assert!(
                METHODS.iter().chain(MORE_METHODS.iter()).any(|m| m.0 == slot),
                "slot {slot} is written down and not there"
            );
        }
    }

    /// Arguments come out of a stream as they went in.
    #[test]
    fn a_stream_gives_back_what_was_written() {
        let mut f = Front::default();
        f.recording = Some(Arc::new(Recording::new(0)));
        f.put(Plain::DRAW_INDEXED as u64, &[3, 1, 0, Word::word(-7i32), 5]);
        let viewport = [1.0f32, 2.0, 3.0, 4.0, 0.0, 1.0];
        f.put_with(VIEWPORTS, &[1], &[bytes_of(viewport.as_ptr(), 6)]);
        f.put_with(COMPUTE_CONSTANTS, &[4 | 2 << 32, 3], &[bytes_of([7u32, 8, 9].as_ptr(), 3)]);
        let s = std::mem::take(&mut f.words);
        assert_eq!((s[0] & 0xffff, s[0] >> 16), (Plain::DRAW_INDEXED as u64, 5));
        assert_eq!(<i32 as Word>::unword(s[4]), -7);
        let w = &s[6..];
        assert_eq!((w[0] & 0xffff, w[0] >> 16, w[1]), (VIEWPORTS, 4, 1));
        // SAFETY: what was written just now.
        assert_eq!(unsafe { *at::<[f32; 6]>(&w[1..], 1, 1) }, viewport);
        let w = &w[5..];
        assert_eq!((w[0] & 0xffff, w[0] >> 16), (COMPUTE_CONSTANTS, 4));
        // SAFETY: as above.
        assert_eq!(unsafe { *at::<[u32; 3]>(&w[1..], 2, 3) }, [7, 8, 9]);
        assert!(at::<u32>(&w[1..], 2, 0).is_null());
    }

    /// Work of ours written down in a stream is taken out of it once: run
    /// on the list the stream is translated on, or dropped unrun when the
    /// recording was let go of (or there is no host list).
    #[test]
    fn external_work_is_taken_out_once() {
        use std::sync::atomic::AtomicUsize;
        struct Counted(Arc<AtomicUsize>);
        impl Drop for Counted {
            fn drop(&mut self) {
                self.0.fetch_add(1, Relaxed);
            }
        }
        let dropped = Arc::new(AtomicUsize::new(0));
        let ran = Arc::new(AtomicUsize::new(0));
        let make = || -> super::super::External {
            let guard = Counted(dropped.clone());
            let ran = ran.clone();
            Box::new(move |_| {
                let _kept = &guard;
                ran.fetch_add(1, Relaxed);
                true
            })
        };
        let mut f = Front::default();
        f.recording = Some(Arc::new(Recording::new(0)));
        f.put(EXTERNAL, &[Box::into_raw(Box::new(make())) as u64]);
        f.put(Plain::TOPOLOGY as u64, &[4]);
        f.put(EXTERNAL, &[Box::into_raw(Box::new(make())) as u64]);
        let s = std::mem::take(&mut f.words);
        let (calls, closed) = super::translate(std::ptr::null(), &s, || true);
        assert_eq!((calls, closed), (3, false));
        assert_eq!((ran.load(Relaxed), dropped.load(Relaxed)), (0, 2));
        // Not let go of, but without a host list behind it: dropped unrun.
        f.put(EXTERNAL, &[Box::into_raw(Box::new(make())) as u64]);
        let s = std::mem::take(&mut f.words);
        assert_eq!(super::translate(std::ptr::null(), &s, || false), (1, false));
        assert_eq!((ran.load(Relaxed), dropped.load(Relaxed)), (0, 3));
        f.recording = None;
    }

    /// Of the calls a stream holds, only those that leave the card idle
    /// count as bindings, and waits are told apart from them.
    #[test]
    fn bindings_record_no_work() {
        let work = [
            Plain::DRAW as u64,
            Plain::DRAW_INDEXED as u64,
            Plain::DISPATCH as u64,
            Plain::DISPATCH_X as u64,
            Plain::DISPATCH_MESH as u64,
            Plain::DISPATCH_MESH_X as u64,
            Plain::COPY_BUFFER as u64,
            Plain::COPY_RESOURCE as u64,
            Plain::COPY_RESOURCE_X as u64,
            Plain::COPY_MEMORY as u64,
            Plain::RESOLVE as u64,
            Plain::RESOLVE_QUERIES as u64,
            // (A query's begin and end bracket draws: counted as work, as the
            // waits take them, until someone shows the card runs nothing for them.)
            Plain::BEGIN_QUERY as u64,
            Plain::END_QUERY as u64,
            Plain::EXECUTE_INDIRECT as u64,
            Plain::WRITE32 as u64,
            Plain::WRITE64 as u64,
            Plain::WAIT_VALUE as u64,
            Plain::WAIT_VALUE64 as u64,
            RESET,
            CLOSE,
            UPLOAD,
            TARGETS,
            CLEAR_RTV,
            CLEAR_DSV,
            COPY_TEXTURE,
        ];
        for op in work {
            assert!(!binds_only(op) && !waits(op), "op {op}");
        }
        for op in [BARRIER, BARRIER_GROUPS, Plain::SYNC as u64] {
            assert!(waits(op) && !binds_only(op), "op {op}");
        }
        let named = (0..=COPY_TEXTURE).filter(|&op| binds_only(op) || waits(op) || work.contains(&op)).count();
        assert_eq!(named as u64, COPY_TEXTURE + 1, "a call is in no list");
    }

    /// A view's record is the one at the call, also if its slot is written
    /// again right after.
    #[test]
    #[allow(unused_assignments)] // slot[1] is written only to show the record keeps what was there at the call
    fn a_target_is_the_one_at_the_call() {
        let mut slot = [0x5256_5476u64, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
        let kept = record(slot.as_ptr() as u64);
        std::hint::black_box(&mut slot)[1] = 99;
        assert_eq!(kept[1], 2);
        assert_eq!(record(0), [0; RECORD]);
    }

    fn call(op: u64, args: &[u64]) -> Vec<u64> {
        let mut words = vec![op | (args.len() as u64) << 16];
        words.extend_from_slice(args);
        words
    }

    #[test]
    fn the_chunk_pool_hands_buffers_back_in_order() {
        let pool = ChunkPool::new();
        let mut a = Vec::with_capacity(CHUNK + 256);
        a.extend_from_slice(&[1, 2, 3]);
        a.clear();
        let b = Vec::with_capacity(CHUNK + 256);
        pool.try_push(a).unwrap();
        pool.try_push(b).unwrap();
        let first = pool.try_pop().unwrap();
        assert!(first.is_empty() && first.capacity() >= CHUNK);
        let second = pool.try_pop().unwrap();
        assert!(second.is_empty());
        assert!(pool.try_pop().is_none());
    }

    #[test]
    fn state_only_close_accepts_only_state_and_close() {
        let viewports = call(VIEWPORTS, &[1, 0, 0, 0, 0, 0, 0]);
        let mut reset = call(RESET, &[0]);
        let close = call(CLOSE, &[]);
        let mut stream = reset.clone();
        stream.extend_from_slice(&viewports);
        stream.extend_from_slice(&close);
        assert!(state_only_close(&stream));
        assert!(state_only_close(&close));
        assert!(state_only_close(&call(CLOSE, &[])));
        reset.extend_from_slice(&close);
        assert!(state_only_close(&reset));
        let mut constant = call(Plain::COMPUTE_CONSTANT as u64, &[0, 7, 0]);
        constant.extend_from_slice(&close);
        assert!(state_only_close(&constant));
        for work in [
            Plain::DRAW as u64,
            Plain::DISPATCH as u64,
            Plain::SET_PIPELINE as u64,
            Plain::TOPOLOGY as u64,
            Plain::GRAPHICS_TABLE as u64,
            Plain::CLEAR_STATE as u64,
            Plain::SAMPLE_MASK as u64,
            Plain::BEGIN_QUERY as u64,
            Plain::END_QUERY as u64,
            Plain::RESOLVE_QUERIES as u64,
            Plain::WRITE32 as u64,
            Plain::WAIT_VALUE as u64,
            Plain::SYNC as u64,
            BARRIER,
            BARRIER_GROUPS,
            TARGETS,
            CLEAR_RTV,
            CLEAR_DSV,
            COPY_TEXTURE,
            UPLOAD,
            EXTERNAL,
        ] {
            let mut s = call(work, &[0, 0, 0, 0, 0, 0, 0, 0]);
            s.extend_from_slice(&close);
            assert!(!state_only_close(&s), "op {work}");
        }
        assert!(!state_only_close(&viewports));
        assert!(!state_only_close(&[CLOSE | (5 << 16)]));
    }

    #[test]
    fn pure_state_ops_are_the_state_calls_only() {
        for op in [
            RESET,
            CLOSE,
            VIEWPORTS,
            SCISSORS,
            BLEND_FACTOR,
            HEAPS,
            COMPUTE_CONSTANTS,
            GRAPHICS_CONSTANTS,
            INDEX_BUFFER,
            VERTEX_BUFFERS,
            Plain::COMPUTE_CONSTANT as u64,
            Plain::GRAPHICS_CONSTANT as u64,
        ] {
            assert!(is_pure_state_op(op), "op {op}");
        }
        for op in [
            Plain::STENCIL_REF as u64,
            Plain::DEPTH_BOUNDS as u64,
            Plain::COMPUTE_VIEW as u64,
            Plain::GRAPHICS_VIEW as u64,
        ] {
            assert_eq!(is_pure_state_op(op), !cfg!(feature = "diagnostics"), "op {op}");
        }
        for op in [
            Plain::DRAW as u64,
            Plain::DISPATCH as u64,
            Plain::SET_PIPELINE as u64,
            Plain::TOPOLOGY as u64,
            Plain::GRAPHICS_TABLE as u64,
            Plain::CLEAR_STATE as u64,
            Plain::SAMPLE_MASK as u64,
            Plain::BEGIN_QUERY as u64,
            Plain::END_QUERY as u64,
            Plain::RESOLVE_QUERIES as u64,
            Plain::WRITE32 as u64,
            Plain::WAIT_VALUE as u64,
            Plain::SYNC as u64,
            BARRIER,
            BARRIER_GROUPS,
            TARGETS,
            CLEAR_RTV,
            CLEAR_DSV,
            COPY_TEXTURE,
            UPLOAD,
            EXTERNAL,
        ] {
            assert!(!is_pure_state_op(op), "op {op}");
        }
    }

    #[test]
    fn a_state_only_list_is_left_out_at_close() {
        let before = EMPTY_LISTS_ELIDED.load(Relaxed);
        let mut f = Front::default();
        f.begin(0, std::ptr::null());
        f.put(VIEWPORTS, &[1]);
        f.put(Plain::COMPUTE_CONSTANT as u64, &[0, 7, 0]);
        let recording = f.recording.clone().unwrap();
        f.close();
        assert!(recording.done());
        assert!(recording.back().is_null());
        assert!(EMPTY_LISTS_ELIDED.load(Relaxed) > before);
        assert_eq!(f.words.capacity(), 0);

        let mut g = Front::default();
        g.begin(0, std::ptr::null());
        g.put(Plain::DRAW as u64, &[3, 1, 0, 0]);
        let recording = g.recording.clone().unwrap();
        g.close();
        assert!(!recording.done());
        assert_eq!(held(&recording.inner).handed, 1);
        held(&READY).queue.retain(|r| !Arc::ptr_eq(r, &recording));
        recording.run();
        assert!(recording.done());
    }

    fn backlog(words: u64) -> Arc<Recording> {
        let r = Arc::new(Recording::new(0));
        r.handed_words.store(words, Relaxed);
        r
    }

    #[test]
    fn early_large_picks_a_large_speculative_list_and_alternates() {
        let jobs = [100, 100, 9000, 2000, 2000, 100, 100, 2500, 8000].map(backlog);
        jobs[2].translated_words.store(8900, Relaxed);
        let mut ready = Ready { queue: jobs.iter().cloned().collect(), idle: 0, early_large: EarlyLarge::Scan };
        for i in [7, 0, 8, 1, 3, 2, 4, 5, 6] {
            let picked = ready.pick(true).unwrap();
            assert!(Arc::ptr_eq(&picked, &jobs[i]), "expected job {i}");
        }
        assert!(ready.queue.is_empty());
        for (front, words, early) in [(1, 1535, false), (768, 1536, true), (900, 1799, false), (900, 1800, true)] {
            let jobs = [backlog(front), backlog(words)];
            let mut ready = Ready { queue: jobs.iter().cloned().collect(), idle: 0, early_large: EarlyLarge::Scan };
            let picked = ready.pick(true).unwrap();
            assert!(Arc::ptr_eq(&picked, &jobs[usize::from(early)]), "{front} vs {words}");
        }
        let jobs = [backlog(100), backlog(8000)];
        let mut ready = Ready { queue: jobs.iter().cloned().collect(), idle: 0, early_large: EarlyLarge::Off };
        assert!(Arc::ptr_eq(&ready.pick(true).unwrap(), &jobs[0]));
    }

    #[test]
    fn adaptive_shed_withholds_and_recovers_one_slot_at_a_time() {
        let shed = AdaptiveShed::default();
        let busy = Cell::new(true);
        let now = Cell::new(0u64);
        let check = |ms: u64, slots: usize| {
            now.set(ms);
            shed.sample_with(|| busy.get(), || now.get());
            assert_eq!(shed.slots(), slots, "at {ms}");
        };
        check(0, 0);
        check(7, 0);
        busy.set(false);
        check(8, 0);
        busy.set(true);
        check(9, 0);
        check(16, 0);
        check(17, 1);
        check(40, 1);
        check(41, 2);
        busy.set(false);
        check(50, 2);
        check(99, 2);
        busy.set(true);
        check(100, 2);
        busy.set(false);
        check(101, 2);
        shed.wake_recovered(|| panic!("a short lull cannot free a slot"));
        check(151, 1);
        let mut wakes = 0;
        shed.wake_recovered(|| wakes += 1);
        shed.wake_recovered(|| wakes += 1);
        assert_eq!(wakes, 1);
        check(200, 1);
        check(201, 0);
        shed.wake_recovered(|| wakes += 1);
        assert_eq!(wakes, 2);
    }
}
