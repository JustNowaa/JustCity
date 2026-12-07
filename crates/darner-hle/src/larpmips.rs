//! Mip streaming's functions that name memory, replaced whole (JustCity,
//! `DARNER_LARP_MIPS=2`; the supported Series image only, every entry compared first).
//!
//! After larp (GPL-3.0-or-later, a fork of VIctory): `apps/larp/src/mips.rs` (each function
//! here is larp's transcription of the title's, branch for branch, its slot, entry and
//! texture writes and its calls as the title's; the branch labels are the title's
//! addresses as larp gives them) and `crates/larp-game/src/mips.rs` (where the functions,
//! the title functions they call and the title's globals are, and the entries' first
//! instructions). Nothing here was read from the title by this project.
//!
//! The title kept the address of a range of its memory where a texture's levels lived: in
//! the texture's memory field (+0x18) and in a job entry's memory field (+8); it asked its
//! pager for the range, mapped and unmapped the levels' pages in it, read the levels' bytes
//! into it and gave it back. The six functions that did so are replaced: where the title
//! asked its allocator for a range, the layer hands one out (`darner_gpu::larpmips`); a
//! read's destination is the range's memory, and no read is made for a change the layer
//! answered from a range or from levels it kept; a mapping command is a change of the
//! range's level set; a free is the range's release. They run where the title's did: on
//! the stream tick's thread under the title's mip lock.
//!
//! **What is not larp's.** larp's handle is no address, so larp also replaces every title
//! function that reads a texture's memory field (the address getter, the two view writers,
//! the CPU readers, the loaded textures' place and release). Here a range is memory at an
//! address (`darner_gpu::larpmips` says why), so those functions stand: they are given an
//! address as they always were. Two things follow that larp's transcription does not have.
//! The address is the range's start, as larp's handle is (the title placed an in-place
//! texture at its range plus the class's base, and rounded such an address down to 64 KiB
//! to find the range again; nothing is added here, so nothing is rounded). And the range
//! is not in the title's pager windows: a guess that holds if the title's conversions of
//! an address between its two windows leave one outside them as it is, as larp describes
//! them (`crates/larp-gpu/src/streamed.rs`).
//!
//! The count of the stream pool (`xmem_stream_pool_release`) is the title's, as larp keeps
//! it: a small range (one whose rounded size is not a multiple of 64 KiB) is counted at its
//! size into the residency update's counter when it is handed out and taken from it, or
//! released, when it is given back. A kept range is never in the title's count.
//!
//! Notation (larp's): `cur` the levels an entry holds now (qword 0 bits 0-2), `w` the
//! levels it wants (bits 61-63), `n` the class's count of levels that reload whole (class
//! dword +4 bits 24-26), `E` the class's level entries (dword +4 bits 0-2, one more when
//! the class key is 0x10000000 or above); a count of `k` levels starts at entry `E - k`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock};

use darner_gpu::larpmips::{self as layer, Content, Kind, Range};

/// A title function to replace: its offset in the image and its first whole instructions.
#[derive(Debug, Clone, Copy)]
struct Function {
    rva: usize,
    entry: &'static [u8],
}

/// Title functions the replacements call, by offset in the image (larp's `Calls`).
#[derive(Debug, Clone, Copy)]
struct Calls {
    /// `xmem_stream_pool_release(bytes)`.
    pool_release: usize,
    /// `xmem_mip_round_alloc_size(bytes) -> bytes`.
    round_size: usize,
    /// `tex_mip_file_offset_q(texinfo, level entry) -> file offset`.
    file_offset: usize,
    /// `tex_mip_file_object_q(file index) -> file`.
    file_object: usize,
    /// `xmem_stream_read_to_address_q(file, file offset, destination, destination offset,
    /// size)`.
    read: usize,
    /// `xmem_stream_issued_seq() -> seq`.
    issued_seq: usize,
    /// `tex_create_thunk(owner, desc, cpu, mapping, placement, bind, gpu, clear, packed,
    /// existing) -> texture`.
    create_texture: usize,
    /// `tex_mip_texinfo_name_hash(texinfo) -> u64`.
    name_hash: usize,
    /// `tex_take_storage_or_release_deferred_q(texture, from)`.
    take_storage: usize,
    /// `tex_release_ref(texture)`.
    release_ref: usize,
    /// `desc_texture_srv_set_min_mip(texture, mode, first level)`.
    set_min_mip: usize,
    /// `tex_mip_slot_srv_set_min_mip(slot index, first level)`.
    slot_set_min_mip: usize,
    /// `tex_mip_class_level_bytes(class key, level entry) -> bytes`.
    level_bytes: usize,
    /// `tex_mip_slot_requested_bytes_q(class key, slot index) -> bytes`.
    requested_bytes: usize,
    /// `tex_mip_slot_push_free_q(texinfo)`.
    push_free: usize,
}

/// Title globals, by offset in the image (larp's `Globals`).
#[derive(Debug, Clone, Copy)]
struct Globals {
    /// `g_tex_mip_class_table` (56-byte classes, the array itself) and `g_tex_mip_slots`
    /// (a pointer to the 16-byte slots).
    classes: usize,
    slots: usize,
    /// `g_tex_mip_jobs_pending` and `g_tex_mip_jobs_reading` with its tail.
    jobs_pending: usize,
    jobs_reading: usize,
    jobs_reading_tail: usize,
    /// `g_tex_mip_files`: pointers to the registered mip files' records (+0 the file's
    /// texinfos, 8 bytes each; +36 the hash of the file's path), by a texinfo's byte +4.
    files: usize,
}

/// The replaced functions, the calls and the globals of one image.
#[derive(Debug, Clone, Copy)]
struct Mips {
    /// `tex_mip_residency_update_q(job) -> issued seq`.
    residency_update: Function,
    /// `tex_mip_release_levels_q(texinfo, entry)`.
    release_levels: Function,
    /// `tex_mip_release_ready_q(class key, levels, old memory) -> bool`.
    release_ready: Function,
    /// `tex_mip_drop_ready_q(texinfo, levels) -> bool`.
    drop_ready: Function,
    /// `tex_mip_swap_in_levels(texinfo, entry)`.
    swap_in: Function,
    /// `tex_mip_slot_free_memory_q(texinfo, &slot.texture) -> texture`.
    slot_free_memory: Function,
    calls: Calls,
    globals: Globals,
}

/// The supported Series image (larp's table of the build whose BLAKE3 starts b99f876b; the
/// same image `crate::texevents` hooks).
const SERIES: Mips = Mips {
    // push r15, r14, r13, r12.
    residency_update: Function { rva: 0x12_2CE0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54] },
    // push r14, rsi, rdi, rbx; sub rsp, 28h.
    release_levels: Function { rva: 0x12_1C70, entry: &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x28] },
    // push rsi; sub rsp, 20h; mov rsi, r8.
    release_ready: Function { rva: 0x4FD_2620, entry: &[0x56, 0x48, 0x83, 0xEC, 0x20, 0x4C, 0x89, 0xC6] },
    // push r15, r14, rsi, rdi, rbp, rbx.
    drop_ready: Function { rva: 0x4FD_26E0, entry: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53] },
    // push rsi, rdi, rbp, rbx; movzx eax, word [rcx+6].
    swap_in: Function { rva: 0x43C_4BF0, entry: &[0x56, 0x57, 0x55, 0x53, 0x0F, 0xB7, 0x41, 0x06] },
    // push r15, r14, rsi, rdi, rbx.
    slot_free_memory: Function { rva: 0x516_B5D0, entry: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53] },
    calls: Calls {
        pool_release: 0x221_C130,
        round_size: 0x4FD_2840,
        file_offset: 0x4ED_31E0,
        file_object: 0x55C_4FE0,
        read: 0x19_41B0,
        issued_seq: 0x19_40C0,
        create_texture: 0x520_4E60,
        name_hash: 0x50E_2130,
        take_storage: 0x545_4CA0,
        release_ref: 0x4FB_0380,
        set_min_mip: 0x555_EB70,
        slot_set_min_mip: 0x4EC_C4F0,
        level_bytes: 0x3BD_D2C0,
        requested_bytes: 0x43C_5080,
        push_free: 0x516_B6B0,
    },
    globals: Globals {
        classes: 0x9C3_E1D0,
        slots: 0x9C3_E108,
        jobs_pending: 0x9C3_D808,
        jobs_reading: 0x9C3_D818,
        jobs_reading_tail: 0x9C3_D820,
        files: 0x929_CF20,
    },
};

/// The table and where the image is.
struct At {
    m: Mips,
    base: usize,
}

static AT: OnceLock<At> = OnceLock::new();

fn at() -> &'static At {
    AT.get().expect("set before the replacements are placed")
}

/// The job entry's texinfo bits.
const TEXINFO: u64 = 0x1FFF_FFFF_FFFF_FFF8;

/// A value of `T` at `at` (title memory, any alignment).
///
/// # Safety
/// `at` is readable for `T`.
unsafe fn get<T: Copy>(at: usize) -> T {
    // SAFETY: by the caller.
    unsafe { (at as *const T).read_unaligned() }
}

/// # Safety
/// `at` is writable for `T`.
unsafe fn put<T>(at: usize, value: T) {
    // SAFETY: by the caller.
    unsafe { (at as *mut T).write_unaligned(value) }
}

/// A block handed to title code by address, as the title's own stack blocks: 16-byte
/// aligned, zeroed.
#[repr(C, align(16))]
struct Block<const N: usize>([u8; N]);

impl<const N: usize> Block<N> {
    fn new() -> Self {
        Self([0; N])
    }
    fn at(&self) -> usize {
        self.0.as_ptr() as usize
    }
    fn u64(&mut self, offset: usize, value: u64) {
        self.0[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }
}

/// The title's calls. Every argument goes as a full register or stack slot.
impl At {
    fn f(&self, rva: usize) -> usize {
        self.base.wrapping_add(rva)
    }
    fn g(&self, rva: usize) -> usize {
        self.base.wrapping_add(rva)
    }
    /// # Safety
    /// `rva` is a title function of no argument.
    unsafe fn call0(&self, rva: usize) -> u64 {
        // SAFETY: by the caller.
        let f: extern "system" fn() -> u64 = unsafe { std::mem::transmute(self.f(rva)) };
        f()
    }
    /// # Safety
    /// `rva` is a title function of these arguments.
    unsafe fn call1(&self, rva: usize, a: u64) -> u64 {
        // SAFETY: by the caller.
        let f: extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(self.f(rva)) };
        f(a)
    }
    /// # Safety
    /// As [`At::call1`].
    unsafe fn call2(&self, rva: usize, a: u64, b: u64) -> u64 {
        // SAFETY: by the caller.
        let f: extern "system" fn(u64, u64) -> u64 = unsafe { std::mem::transmute(self.f(rva)) };
        f(a, b)
    }
    /// # Safety
    /// As [`At::call1`].
    unsafe fn call3(&self, rva: usize, a: u64, b: u64, c: u64) -> u64 {
        // SAFETY: by the caller.
        let f: extern "system" fn(u64, u64, u64) -> u64 = unsafe { std::mem::transmute(self.f(rva)) };
        f(a, b, c)
    }

    fn pool_release(&self, bytes: u64) {
        // SAFETY: `xmem_stream_pool_release(bytes)`.
        unsafe { self.call1(self.m.calls.pool_release, bytes) };
    }
    fn round_size(&self, bytes: u32) -> u32 {
        // SAFETY: `xmem_mip_round_alloc_size(bytes) -> bytes`.
        unsafe { self.call1(self.m.calls.round_size, u64::from(bytes)) as u32 }
    }
    fn name_hash(&self, texinfo: usize) -> u64 {
        // SAFETY: `tex_mip_texinfo_name_hash(texinfo)`.
        unsafe { self.call1(self.m.calls.name_hash, texinfo as u64) }
    }
    /// `xmem_stream_read_to_address_q` of level entry `entry` (from `extra` bytes into it)
    /// of the texinfo's file into `destination`.
    fn read(&self, texinfo: usize, entry: u32, extra: u32, destination: usize, size: u32) {
        let c = &self.m.calls;
        // SAFETY: the title's texinfo; `tex_mip_file_offset_q(texinfo, entry)`,
        // `tex_mip_file_object_q(file index)` (byte +4), then the read of (file, offset,
        // destination, destination offset, size).
        unsafe {
            let offset = self.call2(c.file_offset, texinfo as u64, u64::from(entry)).wrapping_add(u64::from(extra));
            let file = self.call1(c.file_object, u64::from(get::<u8>(texinfo + 4)));
            let f: extern "system" fn(u64, u64, u64, u64, u64) -> u64 = std::mem::transmute(self.f(c.read));
            f(file, offset, destination as u64, 0, u64::from(size));
        }
    }
    /// [`At::read`] of level entry `entry` (from `extra` bytes into it) into the range at
    /// `range`, at `offset` of it, `size` bytes; when `wants` is false (the layer answered
    /// the change from what it kept, `layer::wants_reads`) no read is made, and that is
    /// counted. Nor is one made where the layer has no memory for it (said there).
    #[allow(clippy::too_many_arguments)]
    fn read_for(&self, range: u64, wants: bool, texinfo: usize, entry: u32, extra: u32, offset: u32, size: u32) {
        if !wants {
            return layer::not_read(u64::from(size));
        }
        let destination = layer::read_into(range as usize, u64::from(offset), u64::from(size));
        if destination != 0 && size != 0 {
            self.read(texinfo, entry, extra, destination, size);
        }
    }
    fn take_storage(&self, texture: u64, from: u64) {
        // SAFETY: `tex_take_storage_or_release_deferred_q(texture, from)`.
        unsafe { self.call2(self.m.calls.take_storage, texture, from) };
    }
    fn release_ref(&self, texture: u64) {
        // SAFETY: `tex_release_ref(texture)`.
        unsafe { self.call1(self.m.calls.release_ref, texture) };
    }
    fn set_min_mip(&self, texture: u64, first: u32) {
        // SAFETY: `desc_texture_srv_set_min_mip(texture, 2, first)`.
        unsafe { self.call3(self.m.calls.set_min_mip, texture, 2, u64::from(first)) };
    }
    fn slot_set_min_mip(&self, texinfo: usize, first: u32) {
        // SAFETY: `tex_mip_slot_srv_set_min_mip(slot index, first)`.
        unsafe { self.call2(self.m.calls.slot_set_min_mip, u64::from(get::<u16>(texinfo + 6)), u64::from(first)) };
    }
    /// `tex_create_thunk(owner, desc, cpu 1, mapping 2, placement, bind 8, gpu 0, clear,
    /// packed 0, existing 0)`, placed at `address` with a view of `view_size` bytes, as
    /// both mip sites build it.
    fn create_texture(&self, owner: u64, class: Class, address: u64, view_size: u64) -> u64 {
        let mut placement = Block::<48>::new();
        placement.u64(0x10, address);
        placement.u64(0x18, view_size);
        let clear = Block::<16>::new();
        // SAFETY: the title's function of ten arguments; the blocks live through the call.
        unsafe {
            let f: extern "system" fn(u64, u64, u64, u64, u64, u64, u64, u64, u64, u64) -> u64 =
                std::mem::transmute(self.f(self.m.calls.create_texture));
            f(owner, class.desc() as u64, 1, 2, placement.at() as u64, 8, 0, clear.at() as u64, 0, 0)
        }
    }
    fn class(&self, texinfo: usize) -> Class {
        // SAFETY: the title's texinfo.
        let key = unsafe { get::<u32>(texinfo) };
        Class(self.g(self.m.globals.classes) + 56 * (key as usize & 0xFFF))
    }
    /// What names the texinfo's content but its level set: the hash of its file's path
    /// (the file record's +36) and its index in the file's texinfos. None with no record,
    /// or a texinfo before the record's texinfos.
    fn content(&self, texinfo: usize) -> Option<Content> {
        // SAFETY: the title's texinfo and its array of file records.
        unsafe {
            let file = get::<usize>(self.g(self.m.globals.files) + 8 * usize::from(get::<u8>(texinfo + 4)));
            if file == 0 {
                return None;
            }
            let first = get::<usize>(file);
            let index = texinfo.checked_sub(first)? & 0x7_FFFF_FFF8;
            Some(Content { path: get::<u32>(file + 36), index: (index / 8) as u32 })
        }
    }
    fn slot(&self, texinfo: usize) -> Slot {
        // SAFETY: the title's slot array (a pointer to it) and texinfo.
        unsafe { Slot(get::<usize>(self.g(self.m.globals.slots)) + 16 * usize::from(get::<u16>(texinfo + 6))) }
    }
}

/// A class table entry (56 bytes).
#[derive(Clone, Copy)]
struct Class(usize);

impl Class {
    fn word(self, offset: usize) -> u16 {
        // SAFETY: inside the title's class entry.
        unsafe { get(self.0 + offset) }
    }
    fn key(self) -> u32 {
        // SAFETY: as above.
        unsafe { get(self.0) }
    }
    fn d1(self) -> u32 {
        // SAFETY: as above.
        unsafe { get(self.0 + 4) }
    }
    fn n(self) -> u32 {
        (self.d1() >> 24) & 7
    }
    /// Description flag 0x8000000: the view of a whole swap moves at the release, not at
    /// the swap-in.
    fn late_view(self) -> bool {
        self.d1() & 0x800_0000 != 0
    }
    /// `E`: the class's level entries.
    fn entries(self) -> u32 {
        (self.d1() & 7) + u32::from(self.key() >= 0x1000_0000)
    }
    /// The entry where a count of `k` levels starts.
    fn first(self, k: u32) -> u32 {
        self.entries().wrapping_sub(k)
    }
    /// The level entry's offset and pages in the full layout (4 KiB units).
    fn offset(self, entry: u32) -> u16 {
        self.word(24 + 2 * entry as usize)
    }
    fn pages(self, entry: u32) -> u16 {
        self.word(32 + 2 * entry as usize)
    }
    fn slices(self) -> u16 {
        self.word(40)
    }
    fn stride(self) -> u16 {
        self.word(42)
    }
    /// The full texture's bytes (+44) and the in-place base (+48).
    fn size(self) -> u32 {
        // SAFETY: inside the class entry.
        unsafe { get(self.0 + 44) }
    }
    fn base(self) -> u16 {
        self.word(48)
    }
    fn desc(self) -> usize {
        self.0 + 8
    }
    /// What each level set of the class's in-place range needs of it
    /// (`layer::in_place_ends`): the class's four offsets and page counts.
    fn ends(self) -> Vec<u64> {
        let offsets: [u16; 4] = std::array::from_fn(|e| self.offset(e as u32));
        let pages: [u16; 4] = std::array::from_fn(|e| self.pages(e as u32));
        layer::in_place_ends(&offsets, &pages, self.entries(), self.slices(), u64::from(self.size()))
    }
}

/// A mip slot (16 bytes): +0 the texture, +8 a dword, +11 the loads pending, +12 the levels
/// requested, +14 the levels resident.
#[derive(Clone, Copy)]
struct Slot(usize);

impl Slot {
    fn texture(self) -> u64 {
        // SAFETY: the title's slot.
        unsafe { get(self.0) }
    }
    fn set_texture(self, texture: u64) {
        // SAFETY: as above.
        unsafe { put(self.0, texture) }
    }
    fn dword8(self) -> u32 {
        // SAFETY: as above.
        unsafe { get(self.0 + 8) }
    }
    fn pending(self) -> &'static AtomicU8 {
        // SAFETY: the title's byte, which it changes with locked instructions.
        unsafe { &*((self.0 + 11) as *const AtomicU8) }
    }
    fn requested(self) -> u8 {
        // SAFETY: as above.
        unsafe { get(self.0 + 12) }
    }
    fn set_requested(self, levels: u32) {
        // SAFETY: as above.
        unsafe { put(self.0 + 12, levels as u8) }
    }
    fn resident(self) -> u8 {
        // SAFETY: as above.
        unsafe { get(self.0 + 14) }
    }
    fn set_resident(self, levels: u32) {
        // SAFETY: as above.
        unsafe { put(self.0 + 14, levels as u8) }
    }
    /// The first level the view shows: of min(requested, resident) levels, 15 (the
    /// coarsest only) for none.
    fn shown(self, class: Class) -> u32 {
        let levels = self.requested().min(self.resident());
        if levels != 0 { class.first(u32::from(levels)) } else { 15 }
    }
}

/// A job entry (16 bytes): the levels and the texinfo, then the memory.
#[derive(Clone, Copy)]
struct Entry(usize);

impl Entry {
    fn levels(self) -> u64 {
        // SAFETY: the title's job entry.
        unsafe { get(self.0) }
    }
    fn texinfo(self) -> usize {
        (self.levels() & TEXINFO) as usize
    }
    fn cur(self) -> u32 {
        (self.levels() & 7) as u32
    }
    fn wanted(self) -> u32 {
        (self.levels() >> 61) as u32
    }
    fn memory(self) -> u64 {
        // SAFETY: as above.
        unsafe { get(self.0 + 8) }
    }
    fn set_memory(self, memory: u64) {
        // SAFETY: as above.
        unsafe { put(self.0 + 8, memory) }
    }
}

/// A texture's memory field.
fn memory(texture: u64) -> u64 {
    // SAFETY: the title's texture.
    unsafe { get(texture as usize + 0x18) }
}

fn set_memory(texture: u64, value: u64) {
    // SAFETY: the title's texture.
    unsafe { put(texture as usize + 0x18, value) }
}

/// What a premise of these replacements that turns out wrong looks like; each said once.
#[derive(Clone, Copy)]
enum Warn {
    /// A value the title gives back, or asks about, as a range is none of the layer's.
    NotRange,
    /// A small range given back with no size counted for it, or at another size than it
    /// was counted at.
    SmallCount,
}

static WARNED: [AtomicBool; 2] = [const { AtomicBool::new(false) }; 2];

fn warn(kind: Warn, what: impl FnOnce() -> String) {
    if !WARNED[kind as usize].swap(true, Ordering::Relaxed) {
        tracing::warn!("larp mips (DARNER_LARP_MIPS=2): {}", what());
    }
}

/// A branch of the title's function that is not transcribed (each named where it stands):
/// one its callers cannot reach, or one where the title itself stops at a breakpoint. Said,
/// then the process stops.
fn unreached(address: u64, what: &str) -> ! {
    tracing::error!("larp mips (DARNER_LARP_MIPS=2): the title's branch at {address:#x} was reached ({what}), which is not transcribed; stopping");
    std::process::abort()
}

/// The size each small whole range was counted at.
static SMALL: LazyLock<Mutex<HashMap<u64, u32>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// The title's test at a release: a rounded size that is not a multiple of 64 KiB is a
/// small range (`(u16)size != 0`).
fn small(size: u32) -> bool {
    size as u16 != 0
}

/// A range for the class's texture at `texinfo`: `kind`, from level entry `first`, of
/// `size` bytes asked. The title's allocation could fail and give none; here that stops
/// the run (said by the layer first).
fn hand_out(t: &At, kind: Kind, texinfo: usize, class: Class, first: u32, size: u32) -> u64 {
    let ends = if kind == Kind::InPlace { class.ends() } else { Vec::new() };
    let range = Range { kind, texinfo, content: t.content(texinfo), first, size: u64::from(size), ends };
    let at = layer::hand_out(&range);
    if at == 0 {
        unreached(0x1_4520_4D60, "no memory for a mip range");
    }
    at as u64
}

/// A whole range of `size` (rounded) bytes, counted: a small one at its size into
/// `counter`.
fn hand_out_whole(t: &At, texinfo: usize, class: Class, first: u32, size: u32, counter: &mut i32) -> u64 {
    let range = hand_out(t, Kind::Whole, texinfo, class, first, size);
    if small(size) {
        SMALL.lock().unwrap_or_else(|e| e.into_inner()).insert(range, size);
        *counter = counter.wrapping_add(size as i32);
    }
    range
}

/// Releases `range`, a whole range the title gives back at `size` (rounded) bytes: the
/// bytes it was counted at if it is small, None if not.
fn release_whole(range: u64, size: u32) -> Option<u32> {
    if !layer::is_range(range as usize) {
        warn(Warn::NotRange, || format!("a whole range given back is none of the layer's ({range:#x})"));
        return None;
    }
    let counted = SMALL.lock().unwrap_or_else(|e| e.into_inner()).remove(&range);
    layer::release(range as usize);
    match counted {
        Some(bytes) if bytes != size => {
            warn(Warn::SmallCount, || format!("a small range given back at {size:#x} bytes was counted at {bytes:#x}"));
            Some(bytes)
        }
        Some(bytes) => Some(bytes),
        None if small(size) => {
            warn(Warn::SmallCount, || format!("a small range given back at {size:#x} bytes was not counted"));
            Some(size)
        }
        None => None,
    }
}

/// Releases an in-place range.
fn release_in_place(range: u64) {
    if !layer::is_range(range as usize) {
        warn(Warn::NotRange, || format!("an in-place range given back is none of the layer's ({range:#x})"));
        return;
    }
    layer::release(range as usize);
}

/// The in-place range `range` holds the levels from entry `first` on.
fn set_levels(range: u64, first: u32) {
    if layer::is_range(range as usize) {
        layer::set_levels(range as usize, first);
    } else {
        warn(Warn::NotRange, || format!("an in-place texture's memory is no range of the layer's ({range:#x})"));
    }
}

/// In place of `tex_mip_residency_update_q(job) -> issued seq` 0x140122CE0, with
/// `tex_mip_drop_levels_q`, `tex_mip_commit_levels_q` and
/// `tex_mip_create_texture_fresh_range_q`, which only it calls: the job's drops, then its
/// loads, then the count and the job moved to the reading list, stamped with the reader's
/// issued sequence.
extern "system" fn residency_update(job: u64) -> u64 {
    let t = at();
    let job = job as usize;
    crate::texevents::heard_residency(job);
    let mut counter: i32 = 0;
    // SAFETY: the title's job, its ring and entries, its lists; under the title's lock.
    unsafe {
        let (read_at, write_at) = (get::<u32>(job + 0x68), get::<u32>(job + 0x6C));
        if write_at != read_at {
            let ring = get::<usize>(job + 0x60);
            let (capacity, entries) = (get::<u32>(ring + 0x10), get::<usize>(ring));
            let mut i = read_at;
            loop {
                let entry = Entry(entries + 16 * i as usize);
                let levels = entry.levels();
                // 0x140122D5C: drops (cur > w) to none, or of an in-place set.
                if (levels & 7) as u8 > (levels >> 61) as u8 {
                    let texinfo = entry.texinfo();
                    if levels < 1 << 61 || u64::from(t.class(texinfo).n()) < levels >> 61 {
                        drop_levels(t, texinfo, entry, &mut counter);
                    }
                }
                i += 1;
                if i == capacity {
                    i = 0;
                }
                if write_at == i {
                    break;
                }
            }
        }
        let out = get::<i32>(job + 0x7C);
        if out < 0 {
            // 0x140122DBB
            t.pool_release(out.wrapping_mul(-65536) as i64 as u64);
        }
        let mut i = get::<u32>(job + 0x68);
        let write_at = get::<u32>(job + 0x6C);
        if write_at != i {
            let ring = get::<usize>(job + 0x60);
            let (capacity, entries) = (get::<u32>(ring + 0x10), get::<usize>(ring));
            loop {
                let entry = Entry(entries + 16 * i as usize);
                let texinfo = entry.texinfo();
                let class = t.class(texinfo);
                let (cur, w, n) = (entry.cur(), entry.wanted(), class.n());
                if cur >= w {
                    // 0x140122E98: a drop to a coarser whole set (or the same): one read
                    // of the set into a new whole range.
                    if w >= 1 && n >= w {
                        let first = class.first(w);
                        let bytes = u32::from(class.pages(first)) << 12;
                        let size = t.round_size(bytes);
                        // (The title's name hash of the texinfo, asked here as there.)
                        t.name_hash(texinfo);
                        let range = hand_out_whole(t, texinfo, class, first, size, &mut counter);
                        entry.set_memory(range);
                        // 0x140122F1B (none for a set the layer kept)
                        t.read_for(range, layer::wants_reads(range as usize), texinfo, first, 0, 0, bytes);
                        layer::issued(range as usize);
                        t.slot(texinfo).set_requested(entry.wanted());
                    }
                } else {
                    if cur == 0 {
                        let texture = if n >= w {
                            // 0x140123043: the first residency, whole.
                            let size = t.round_size(u32::from(class.pages(class.first(w))) << 12);
                            fresh_range(t, texinfo, class.first(w), size, class.size(), &mut counter)
                        } else {
                            // 0x140122F52: the first residency, in place. The title placed
                            // the texture at its range plus class+48; nothing is added
                            // here (module comment).
                            let hash = t.name_hash(texinfo);
                            let range = hand_out(t, Kind::InPlace, texinfo, class, class.first(w), class.size());
                            let view = u64::from(class.size().wrapping_sub(u32::from(class.base())));
                            // 0x140122FF3
                            t.create_texture(hash, class, range, view)
                        };
                        if texture == 0 {
                            unreached(0x1_4012_3060, "tex_create gave no texture for a mip slot");
                        }
                        entry.set_memory(texture);
                    } else if n >= w {
                        // 0x140123015: whole -> whole.
                        let size = t.round_size(u32::from(class.pages(class.first(w))) << 12);
                        t.name_hash(texinfo);
                        let range = hand_out_whole(t, texinfo, class, class.first(w), size, &mut counter);
                        entry.set_memory(range);
                    } else if n >= cur {
                        // 0x140122E62: whole -> in place.
                        t.name_hash(texinfo);
                        let range = hand_out(t, Kind::InPlace, texinfo, class, class.first(w), class.size());
                        entry.set_memory(range);
                    }
                    // 0x14012306D (in place -> in place: the memory as it is).
                    commit_levels(t, entry.texinfo(), entry);
                }
                i += 1;
                if i == capacity {
                    i = 0;
                }
                if write_at == i {
                    break;
                }
            }
        }
        // 0x14012308B
        let pages_in = get::<i32>(job + 0x78);
        t.pool_release((i64::from(pages_in.wrapping_shl(16))).wrapping_sub(i64::from(counter)) as u64);
        put::<u64>(job + 0x58, u64::MAX);
        let pending = t.g(t.m.globals.jobs_pending);
        put::<usize>(pending, get::<usize>(get::<usize>(pending)));
        put::<usize>(job, 0);
        let reading = t.g(t.m.globals.jobs_reading);
        let tail = t.g(t.m.globals.jobs_reading_tail);
        let last = if get::<usize>(reading) != 0 { get::<usize>(tail) } else { reading };
        put::<usize>(last, job);
        put::<usize>(tail, job);
        let seq = t.call0(t.m.calls.issued_seq);
        put::<u64>(job + 0x58, seq);
        seq
    }
}

/// `tex_mip_create_texture_fresh_range_q(texinfo, size, view size, &counter)`
/// 0x145204D60: a whole range of `size` bytes holding the levels from entry `first` (the
/// residency update's wanted count; the title's function had no use for it), and the
/// texture placed at it with a view of `view` bytes (`size` when 0).
fn fresh_range(t: &At, texinfo: usize, first: u32, size: u32, view: u32, counter: &mut i32) -> u64 {
    let class = t.class(texinfo);
    let hash = t.name_hash(texinfo);
    let range = hand_out_whole(t, texinfo, class, first, size, counter);
    let view = if view != 0 { view } else { size };
    // 0x145204E12
    t.create_texture(hash, class, range, u64::from(view))
}

/// The slot takes the job's new texture (the residency update's, at `memory`): its storage
/// moves into the slot's texture if it has one, else it becomes the slot's texture.
fn slot_takes(t: &At, slot: Slot, memory: u64) {
    if slot.texture() != 0 {
        t.take_storage(slot.texture(), memory);
    } else {
        slot.set_texture(memory);
        slot.set_resident(0);
    }
}

/// `tex_mip_commit_levels_q(texinfo, entry)` 0x1443C4850: the reads of the job's new
/// levels. A whole set: one read of it into the whole range. In place: per new level entry
/// (one read of them all for a single slice). The title's mapping of the new levels' pages
/// (pager op 2, per slice) is the range's level set: set at its hand-out, or here for a
/// growth of the slot texture's range. Every read asked, the change is issued. A change the
/// layer answered from what it kept (`layer::wants_reads`) makes none of the reads; the
/// rest is as the title's (the job's stamp, lists and the pool's count are the residency
/// update's, unchanged).
fn commit_levels(t: &At, texinfo: usize, entry: Entry) {
    let slot = t.slot(texinfo);
    let (cur, w) = (entry.cur(), entry.wanted());
    if cur == 0 && w == 0 {
        // 0x1443C48CF
        slot.set_texture(entry.memory());
        slot.set_resident(0);
        return;
    }
    let class = t.class(texinfo);
    let n = class.n();
    if n >= w {
        // 0x1443C48DF: the whole set into the whole range.
        let memory = entry.memory();
        let range = if memory == 0 {
            // 0x1443C490B
            self::memory(slot.texture())
        } else if cur != 0 {
            memory
        } else {
            // The first residency: the range is the new texture's memory.
            let range = self::memory(memory);
            slot_takes(t, slot, memory);
            range
        };
        let first = class.first(entry.wanted());
        let bytes = u32::from(class.pages(first)) << 12;
        // 0x1443C4BD8
        t.read_for(range, layer::wants_reads(range as usize), texinfo, first, 0, 0, bytes);
        layer::issued(range as usize);
        return;
    }
    let (range, held) = if cur == 0 {
        // 0x1443C48F5: the first residency, in place.
        slot_takes(t, slot, entry.memory());
        (self::memory(slot.texture()), 0)
    } else if n < cur {
        // 0x1443C4945: in place -> in place, the slot texture's range grows.
        let range = self::memory(slot.texture());
        set_levels(range, class.first(w));
        (range, cur)
    } else {
        // 0x1443C48C1: whole -> in place, every level into the new range.
        (entry.memory(), 0)
    };
    // The layer may have kept the new levels: then no read.
    let wants = layer::wants_reads(range as usize);
    // 0x1443C4962
    let next = class.first(held + 1);
    let start = if held == 0 { 0 } else { class.offset(next) };
    let slices = class.slices();
    if slices != 0 {
        let to = u32::from(class.offset(next)) << 12;
        let last = class.first(w);
        let bytes = u32::from(class.pages(last).wrapping_add(class.offset(last)).wrapping_sub(start)) << 12;
        if slices == 1 {
            // 0x1443C4A7F: the new levels in one read.
            t.read_for(range, wants, texinfo, next, 0, to, bytes);
            layer::issued(range as usize);
            return;
        }
    }
    if (held as u8) < (w as u8) {
        let mut k = held;
        loop {
            k += 1;
            let at = class.first(k);
            // SAFETY: the title's texinfo; `tex_mip_class_level_bytes(its first dword,
            // level entry)`.
            let level = unsafe { t.call2(t.m.calls.level_bytes, u64::from(get::<u32>(texinfo)), u64::from(at)) } as u32;
            if slices != 0 {
                let part = level & 0xFFF_0000;
                let mut from = 0u32;
                for slice in 0..u32::from(slices) {
                    let to = u32::from(class.offset(at)).wrapping_add(slice.wrapping_mul(u32::from(class.stride()))) << 12;
                    // 0x1443C4B41
                    t.read_for(range, wants, texinfo, at, from, to, part);
                    from = from.wrapping_add(part);
                }
            }
            if k == w {
                break;
            }
        }
    }
    layer::issued(range as usize);
}

/// `tex_mip_drop_levels_q(texinfo, entry, &counter)` 0x1443C4D90: a drop to no level gives
/// the slot texture's range back and releases or empties the texture; a drop in place
/// shrinks the range's level set (the title unmapped the dropped levels' pages, pager op 5
/// per slice; the layer keeps them while its budget holds them).
fn drop_levels(t: &At, texinfo: usize, entry: Entry, counter: &mut i32) {
    let slot = t.slot(texinfo);
    let (cur, w) = (entry.cur(), entry.wanted());
    if cur == 0 && w == 0 {
        // 0x1443C4F03
        if slot.dword8() == 0 && slot.texture() != 0 {
            t.release_ref(slot.texture());
            slot.set_texture(0);
            slot.set_resident(0);
        }
        return;
    }
    let class = t.class(texinfo);
    let n = class.n();
    let keep = if n >= cur {
        // 0x1443C4F1E: a whole set dropped. The residency update calls the drop only for
        // w == 0 or n < w, so with n >= cur > w, w is 0.
        if w != 0 {
            unreached(0x1_443C_4F4E, "a whole set dropped to some levels");
        }
        let size = t.round_size(u32::from(class.pages(class.first(cur))) << 12);
        // 0x1443C4F49: `tex_mip_free_fresh_range_q`.
        let texture = slot.texture();
        if let Some(bytes) = release_whole(self::memory(texture), size) {
            *counter = counter.wrapping_sub(bytes as i32);
        }
        set_memory(texture, 0);
        entry.memory() != 0 || slot.dword8() != 0
    } else if w == 0 {
        // 0x1443C4EC9: in place, to none.
        let (dword8, memory) = (slot.dword8(), entry.memory());
        free_texture_va(slot.texture());
        memory != 0 || dword8 != 0
    } else {
        // 0x1443C4F6D: in place, to fewer.
        let range = self::memory(slot.texture());
        set_levels(range, class.first(w));
        layer::issued(range as usize);
        if u32::from(slot.resident()) > w {
            slot.set_resident(w);
        }
        return;
    };
    if keep {
        // 0x1443C4F88
        t.take_storage(slot.texture(), 0);
        t.set_min_mip(slot.texture(), 0);
    } else {
        // 0x1443C4F5F
        t.release_ref(slot.texture());
        slot.set_texture(0);
    }
    slot.set_resident(0);
}

/// `tex_mip_free_texture_va_q(texture)` 0x14041DB90: an in-place texture's range released
/// and its memory field cleared (the title gave the range's address space back), with no
/// count.
fn free_texture_va(texture: u64) {
    let range = memory(texture);
    if range != 0 {
        release_in_place(range);
        set_memory(texture, 0);
    }
}

/// In place of `tex_mip_release_levels_q(texinfo, entry)` 0x140121C70: a job whose memory
/// changed gives the old memory back (entry +8) after its swap-in; the slot's counters and
/// view as the title's.
extern "system" fn release_levels(texinfo: u64, entry: u64) -> u64 {
    let t = at();
    let (texinfo, entry) = (texinfo as usize, Entry(entry as usize));
    let cur = entry.cur();
    if cur == 0 {
        return 0;
    }
    let w = entry.wanted();
    let slot = t.slot(texinfo);
    let class = t.class(texinfo);
    let n = class.n();
    if n >= cur {
        // 0x140121D40: the old whole range.
        slot.set_requested(w);
        slot.pending().fetch_sub(1, Ordering::SeqCst);
        if slot.pending().load(Ordering::SeqCst) == 0 {
            slot.set_resident(entry.wanted());
            let first = slot.shown(class);
            if class.late_view() {
                // 0x140121E9A
                t.set_min_mip(slot.texture(), first);
            } else {
                // 0x140121E82
                t.slot_set_min_mip(texinfo, first);
            }
        }
        let size = t.round_size(u32::from(class.pages(class.first(entry.cur()))) << 12);
        // 0x140121EE7: `xmem_mip_free_gpu_only`; 0x140121F02 the count.
        if let Some(bytes) = release_whole(entry.memory(), size).or((!small(size)).then_some(size))
            && bytes != 0
        {
            t.pool_release(u64::from(bytes));
        }
    } else if n >= w {
        // 0x140121CD4: the old in-place memory (in place -> whole).
        slot.set_requested(w);
        slot.pending().fetch_sub(1, Ordering::SeqCst);
        if slot.pending().load(Ordering::SeqCst) == 0 {
            slot.set_resident(entry.wanted());
            // 0x140121DF5
            t.slot_set_min_mip(texinfo, slot.shown(class));
        }
        let at = class.first(entry.cur());
        let bytes = ((u32::from(class.offset(at)) + u32::from(class.pages(at))) << 12).wrapping_add(0xFFFF) & 0x3FFF_0000;
        // 0x140121E56, 0x140121E62: the unmap and the address space's free.
        release_in_place(entry.memory());
        // 0x140121E73
        t.pool_release(u64::from(bytes));
    }
    0
}

/// In place of `tex_mip_release_ready_q(class key, levels, old memory)` 0x144FD2620:
/// whether the old memory of a releasing job has no read still to land (the title asked
/// whether its pages were I/O-pinned).
extern "system" fn release_ready(key: u64, levels: u64, old: u64) -> u64 {
    let t = at();
    let cur = (levels & 7) as u32;
    if cur == 0 {
        return 1;
    }
    let class = Class(t.g(t.m.globals.classes) + 56 * (key as usize & 0xFFF));
    let n = class.n();
    if n < cur && u64::from(n) < levels >> 61 {
        return 1;
    }
    // 0x144FD2697
    if !layer::is_range(old as usize) {
        warn(Warn::NotRange, || format!("a releasing job's old memory is no range of the layer's ({old:#x})"));
        return 1;
    }
    u64::from(!layer::reads_pending(old as usize))
}

/// In place of `tex_mip_drop_ready_q(texinfo, levels)` 0x144FD26E0: whether the slot
/// texture's range has no read still to land (the title asked whether the dropped levels'
/// pages were I/O-pinned).
extern "system" fn drop_ready(texinfo: u64, levels: u64) -> u64 {
    let t = at();
    let texinfo = texinfo as usize;
    let (cur, w) = ((levels & 7) as u32, (levels >> 61) as u32);
    if cur == 0 && w == 0 {
        return 1;
    }
    let class = t.class(texinfo);
    if class.n() < cur {
        // 0x144FD2783
        if class.slices() == 0 {
            return 1;
        }
    } else if w != 0 {
        // 0x144FD272C
        return 1;
    }
    // 0x144FD2818, 0x144FD2762
    let range = memory(t.slot(texinfo).texture());
    if !layer::is_range(range as usize) {
        warn(Warn::NotRange, || format!("a dropping texture's memory is no range of the layer's ({range:#x})"));
        return 1;
    }
    u64::from(!layer::reads_pending(range as usize))
}

/// In place of `tex_mip_swap_in_levels(texinfo, entry)` 0x1443C4BF0: the slot texture takes
/// the job's levels. A whole set or a switch to a whole set: the texture's memory becomes
/// the job's range and the job keeps the old one for its release (the title rounded an old
/// in-place address down to 64 KiB; a range's start is kept as it is). The view as the
/// title's. What `crate::texevents` hooked this function for is told first.
extern "system" fn swap_in(texinfo: u64, entry: u64) -> u64 {
    crate::texevents::heard_swap_in(texinfo as usize, entry as usize);
    swap_levels(at(), texinfo as usize, Entry(entry as usize));
    0
}

/// The body of `tex_mip_swap_in_levels`.
fn swap_levels(t: &At, texinfo: usize, entry: Entry) {
    let slot = t.slot(texinfo);
    let texture = slot.texture();
    if texture == 0 {
        return;
    }
    let (cur, w) = (entry.cur(), entry.wanted());
    let class = t.class(texinfo);
    let n = class.n();
    if cur != 0 && (n >= cur || n >= w) {
        let old = memory(texture);
        let pitch = if n >= cur {
            // 0x1443C4C78
            let bytes = if n >= w {
                u32::from(class.pages(class.first(w))) << 12
            } else {
                class.size().wrapping_sub(u32::from(class.base()))
            };
            bytes >> 10
        } else {
            // 0x1443C4C9C
            4 * u32::from(class.pages(class.first(w)))
        };
        set_memory(texture, entry.memory());
        // SAFETY: the title's texture: the word +0xC and the dword +8.
        unsafe {
            let at = texture as usize;
            put::<u16>(at + 0xC, get::<u16>(at + 0xC) & 0xF000 | 0x400);
            put::<u32>(at + 8, pitch);
        }
        entry.set_memory(old);
        slot.pending().fetch_add(1, Ordering::SeqCst);
    } else {
        // 0x1443C4C52: the first residency, or in place -> in place.
        if slot.pending().load(Ordering::SeqCst) == 0 {
            slot.set_resident(entry.wanted());
        }
        entry.set_memory(0);
        slot.set_requested(entry.wanted());
    }
    // 0x1443C4D1E
    if !class.late_view() || entry.memory() == 0 {
        // 0x1443C4D8B
        t.set_min_mip(slot.texture(), slot.shown(class));
    }
}

/// In place of `tex_mip_slot_free_memory_q(texinfo, &slot.texture) -> texture`
/// 0x14516B5D0, with `tex_mip_free_fresh_range_q`: the slot texture's range released and
/// the count given back (a small range at its size), the slot returned to the free list.
extern "system" fn slot_free_memory(texinfo: u64, at_texture: u64) -> u64 {
    let t = at();
    let texinfo = texinfo as usize;
    // SAFETY: the title's slot field.
    let texture = unsafe { get::<u64>(at_texture as usize) };
    if memory(texture) != 0 {
        let class = t.class(texinfo);
        // SAFETY: the title's texinfo.
        let index = unsafe { get::<u16>(texinfo + 6) };
        let slot = t.slot(texinfo);
        let requested = u32::from(slot.requested());
        let in_place = if requested != 0 { class.n() < requested } else { class.n() == 0 };
        if in_place {
            // 0x14516B649
            free_texture_va(texture);
        } else {
            // SAFETY: the title's texinfo; `tex_mip_slot_requested_bytes_q(its first dword,
            // slot index)`.
            let bytes = unsafe { t.call2(t.m.calls.requested_bytes, u64::from(get::<u32>(texinfo)), u64::from(index)) } as u32;
            let size = t.round_size(bytes);
            // 0x14516B682: `tex_mip_free_fresh_range_q`, of the slot's texture.
            let owner = slot.texture();
            let given = release_whole(memory(owner), size).or((!small(size)).then_some(size));
            set_memory(owner, 0);
            if let Some(bytes) = given
                && bytes != 0
            {
                // 0x14516B69D
                t.pool_release(u64::from(bytes));
            }
        }
    }
    // SAFETY: as above; `tex_mip_slot_push_free_q(texinfo)`.
    unsafe {
        put::<u64>(at_texture as usize, 0);
        t.call1(t.m.calls.push_free, texinfo as u64);
    }
    texture
}

/// The ranges' memory: the layer's own console memory calls, so that the GPU side's books
/// of title memory hold a range as they hold memory the title asked for itself
/// (`modules::xmem`: watched for writes, below the placed views' address limit, noted when
/// it is made and before it goes).
///
/// A range's address space is cut from reservations of [`CHUNK`] bytes ([`CHUNKS`],
/// `layer::Space`), not asked of the system per range: the console call finds a place in
/// the title's window by a walk of every region there (`modules::xmem`'s
/// `reserve_first_fit`), and each range adds regions to it. In the first run with the switch
/// (RTX 4050, 2026-12-07) the hand-outs came 27 to 37 ms apart, a residency update of some
/// 180 entries held the title's mip lock and the ranges' lock for seconds with the storage
/// workers waiting on the latter, and the loading screen never ended. A range given back is
/// decommitted and its address space is free for the next.
struct Xmem;

/// The address space asked of the system at a time: 2 GiB (2,048 ranges of that run
/// reserved 748 MB).
const CHUNK: usize = 2 << 30;

/// The reservations the ranges are cut from: each one's start, length and free space.
static CHUNKS: Mutex<Vec<(usize, usize, layer::Space)>> = Mutex::new(Vec::new());

impl layer::Memory for Xmem {
    fn reserve(&self, len: usize) -> usize {
        use windows_sys::Win32::System::Memory::{MEM_RESERVE, PAGE_READWRITE};
        let mut chunks = CHUNKS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = chunks.iter_mut().find_map(|(_, _, space)| space.take(len)) {
            return at;
        }
        // A new reservation: a chunk, or what is asked alone where the window has no room
        // for a chunk.
        let ask = |size: usize| crate::modules::xmem::XMemVirtualAlloc(std::ptr::null_mut(), size, MEM_RESERVE, 0, PAGE_READWRITE) as usize;
        let mut size = len.max(CHUNK);
        let mut base = ask(size);
        if base == 0 && size != len {
            size = len;
            base = ask(size);
        }
        if base == 0 {
            return 0;
        }
        tracing::info!(
            "larp mips (DARNER_LARP_MIPS=2): {} MB of address space reserved at {base:#x} for mip ranges (reservation {} of them)",
            size >> 20,
            chunks.len() + 1
        );
        let mut space = layer::Space::new(base, size);
        let at = space.take(len).unwrap_or(0);
        chunks.push((base, size, space));
        at
    }
    fn commit(&self, at: usize, len: usize) -> bool {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, PAGE_READWRITE};
        len == 0 || !crate::modules::xmem::XMemVirtualAlloc(at as *mut std::ffi::c_void, len, MEM_COMMIT, 0, PAGE_READWRITE).is_null()
    }
    fn decommit(&self, at: usize, len: usize) {
        use windows_sys::Win32::System::Memory::MEM_DECOMMIT;
        if len != 0 {
            crate::modules::xmem::layer_virtual_free(at, len, MEM_DECOMMIT);
        }
    }
    fn release(&self, at: usize, len: usize) {
        // All of it decommitted (what the GPU side noted of it goes first), then its
        // address space is free for another range.
        self.decommit(at, len);
        let mut chunks = CHUNKS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, _, space)) = chunks.iter_mut().find(|(base, size, _)| at >= *base && at - *base < *size) {
            space.give(at, len);
        }
    }
}

/// Replaces mip streaming's functions that name memory in the image at `base`. All or
/// none: every entry is compared before the first is written, and an image whose entries
/// are not the code the table names is refused with nothing changed (the caller then runs
/// as stage 1). Entries half written (the system refusing a write after the compare) would
/// leave a range's address with title code that takes it for its pager's: the run stops.
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub(crate) unsafe fn install(base: usize) -> Result<(), String> {
    let m = SERIES;
    let replacements: [(&str, &Function, usize); 6] = [
        ("tex_mip_residency_update_q", &m.residency_update, residency_update as *const () as usize),
        ("tex_mip_release_levels_q", &m.release_levels, release_levels as *const () as usize),
        ("tex_mip_release_ready_q", &m.release_ready, release_ready as *const () as usize),
        ("tex_mip_drop_ready_q", &m.drop_ready, drop_ready as *const () as usize),
        ("tex_mip_swap_in_levels", &m.swap_in, swap_in as *const () as usize),
        ("tex_mip_slot_free_memory_q", &m.slot_free_memory, slot_free_memory as *const () as usize),
    ];
    // SAFETY: the image is mapped at `base`; each entry's bytes are read.
    let differs =
        replacements.iter().find(|(_, f, _)| unsafe { std::slice::from_raw_parts((base + f.rva) as *const u8, f.entry.len()) } != f.entry);
    if let Some((name, f, _)) = differs {
        return Err(format!("{name} at title+{:#x} is not the code the table names: another title or build", f.rva));
    }
    let _ = AT.set(At { m, base });
    layer::start(&Xmem);
    let list: Vec<(usize, &[u8], usize)> = replacements.iter().map(|(_, f, hook)| (base + f.rva, f.entry, *hook)).collect();
    // SAFETY: the caller's promise; the entries were compared above and are compared again
    // there; each routine has the signature of the function it replaces.
    match unsafe { darner_loader::callhook::replace_entries(&list) } {
        Ok(()) => {
            tracing::info!(
                "larp mips (DARNER_LARP_MIPS=2): the title's six mip functions that name memory are replaced (residency update, release of levels and its two ready tests, swap-in, a slot's free)"
            );
            Ok(())
        }
        Err((0, e)) => Err(format!("no entry was changed: {e}")),
        Err((written, e)) => {
            tracing::error!("larp mips (DARNER_LARP_MIPS=2): {written} of 6 mip functions were replaced and the next was not ({e}): mip streaming would be half replaced; stopping");
            std::process::abort()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, AtomicUsize};

    /// What the stand-ins for the title's functions were asked: reads made, their bytes,
    /// bytes given to the pool's release (as the signed sum), textures made and released.
    static READS: AtomicU64 = AtomicU64::new(0);
    static READ_BYTES: AtomicU64 = AtomicU64::new(0);
    static POOL: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
    static RELEASED: AtomicU64 = AtomicU64::new(0);
    static LAST_READ: AtomicUsize = AtomicUsize::new(0);

    extern "system" fn pool_release(bytes: u64) -> u64 {
        POOL.fetch_add(bytes as i64, Ordering::Relaxed);
        0
    }
    extern "system" fn round_size(bytes: u64) -> u64 {
        bytes.next_multiple_of(0x1000)
    }
    extern "system" fn file_offset(_texinfo: u64, entry: u64) -> u64 {
        0x1000 * entry
    }
    extern "system" fn file_object(index: u64) -> u64 {
        0x77 + index
    }
    /// Fills the destination and says it landed, as the storage queue's worker does.
    extern "system" fn read(file: u64, offset: u64, destination: u64, _at: u64, size: u64) -> u64 {
        assert_eq!(file, 0x77);
        // SAFETY: the range's memory, committed for the read.
        unsafe { std::ptr::write_bytes(destination as *mut u8, offset as u8 | 1, size as usize) };
        READS.fetch_add(1, Ordering::Relaxed);
        READ_BYTES.fetch_add(size, Ordering::Relaxed);
        LAST_READ.store(destination as usize, Ordering::Relaxed);
        layer::landed(destination as usize, size as usize, true);
        0
    }
    extern "system" fn issued_seq() -> u64 {
        41
    }
    /// A texture of 0x60 bytes whose memory field is the placement's address.
    #[allow(clippy::too_many_arguments)]
    extern "system" fn create_texture(_owner: u64, _desc: u64, _cpu: u64, _mapping: u64, placement: u64, _bind: u64, _gpu: u64, _clear: u64, _packed: u64, _existing: u64) -> u64 {
        let texture = Box::leak(Box::new([0u64; 12])).as_mut_ptr() as u64;
        // SAFETY: the caller's placement block; the texture just made.
        set_memory(texture, unsafe { get::<u64>(placement as usize + 0x10) });
        texture
    }
    extern "system" fn name_hash(texinfo: u64) -> u64 {
        texinfo ^ 0x5555
    }
    extern "system" fn nothing2(_a: u64, _b: u64) -> u64 {
        0
    }
    extern "system" fn nothing3(_a: u64, _b: u64, _c: u64) -> u64 {
        0
    }
    extern "system" fn release_ref(_texture: u64) -> u64 {
        RELEASED.fetch_add(1, Ordering::Relaxed);
        0
    }
    extern "system" fn nothing1(_a: u64) -> u64 {
        0
    }

    /// Heap memory in place of the console calls: a reservation is all there at once.
    struct Heap;

    impl layer::Memory for Heap {
        fn reserve(&self, len: usize) -> usize {
            Box::leak(vec![0u8; len].into_boxed_slice()).as_mut_ptr() as usize
        }
        fn commit(&self, _at: usize, _len: usize) -> bool {
            true
        }
        fn decommit(&self, _at: usize, _len: usize) {}
        fn release(&self, _at: usize, _len: usize) {}
    }

    /// The title's structures, as much as the replacements read: one class (three level
    /// entries that reload whole), one slot, one texinfo in one file, one job of one entry.
    #[repr(C, align(16))]
    struct Title {
        classes: [u8; 56],
        slots_at: usize,
        slots: [u8; 16],
        jobs_pending: usize,
        jobs_reading: usize,
        jobs_reading_tail: usize,
        files: [usize; 1],
        file: [u8; 56],
        texinfo: [u8; 8],
        job: [u8; 0x80],
        ring: [u8; 0x18],
        entry: [u8; 16],
    }

    fn fn_at(f: usize) -> usize {
        f
    }

    #[test]
    fn a_whole_set_dropped_and_asked_again_is_answered_with_no_read() {
        let title: &'static mut Title = Box::leak(Box::new(Title {
            classes: [0; 56],
            slots_at: 0,
            slots: [0; 16],
            jobs_pending: 0,
            jobs_reading: 0,
            jobs_reading_tail: 0,
            files: [0],
            file: [0; 56],
            texinfo: [0; 8],
            job: [0; 0x80],
            ring: [0; 0x18],
            entry: [0; 16],
        }));
        let p = |x: &u8| x as *const u8 as usize;
        let (class, texinfo, job, ring, entry, file) =
            (p(&title.classes[0]), p(&title.texinfo[0]), p(&title.job[0]), p(&title.ring[0]), p(&title.entry[0]), p(&title.file[0]));
        title.slots_at = p(&title.slots[0]);
        title.files[0] = file;
        // SAFETY: the structure above, written at the offsets the replacements read.
        unsafe {
            // The class: key 0, three level entries, all three reload whole (n = 3); the
            // entries' offsets 6, 2, 0 and pages 16, 4, 2 (4 KiB units), one slice, a full
            // size of 22 pages.
            put::<u32>(class + 4, 3 | 3 << 24);
            for (e, (offset, pages)) in [(6u16, 16u16), (2, 4), (0, 2)].into_iter().enumerate() {
                put::<u16>(class + 24 + 2 * e, offset);
                put::<u16>(class + 32 + 2 * e, pages);
            }
            put::<u16>(class + 40, 1);
            put::<u32>(class + 44, 22 << 12);
            // The file record: its texinfos start at ours; its path's hash.
            put::<usize>(file, texinfo);
            put::<u32>(file + 36, 0xABCD);
            // The job: a ring of one entry, read from 0 and written to... one entry is a
            // ring of capacity 2 read at 0 and written at 1.
            put::<usize>(job + 0x60, ring);
            put::<usize>(ring, entry);
            put::<u32>(ring + 0x10, 2);
            put::<u32>(job + 0x68, 0);
            put::<u32>(job + 0x6C, 1);
        }
        title.jobs_pending = job;
        let g = |x: &usize| x as *const usize as usize;
        let m = Mips {
            calls: Calls {
                pool_release: fn_at(pool_release as *const () as usize),
                round_size: fn_at(round_size as *const () as usize),
                file_offset: fn_at(file_offset as *const () as usize),
                file_object: fn_at(file_object as *const () as usize),
                read: fn_at(read as *const () as usize),
                issued_seq: fn_at(issued_seq as *const () as usize),
                create_texture: fn_at(create_texture as *const () as usize),
                name_hash: fn_at(name_hash as *const () as usize),
                take_storage: fn_at(nothing2 as *const () as usize),
                release_ref: fn_at(release_ref as *const () as usize),
                set_min_mip: fn_at(nothing3 as *const () as usize),
                slot_set_min_mip: fn_at(nothing2 as *const () as usize),
                level_bytes: fn_at(nothing2 as *const () as usize),
                requested_bytes: fn_at(nothing2 as *const () as usize),
                push_free: fn_at(nothing1 as *const () as usize),
            },
            globals: Globals {
                classes: class,
                slots: g(&title.slots_at),
                jobs_pending: g(&title.jobs_pending),
                jobs_reading: g(&title.jobs_reading),
                jobs_reading_tail: g(&title.jobs_reading_tail),
                files: g(&title.files[0]),
            },
            ..SERIES
        };
        // An image at 0: every offset is an address.
        assert!(AT.set(At { m, base: 0 }).is_ok());
        layer::start(&Heap);
        let slot = Slot(title.slots_at);
        let entry = Entry(entry);
        let ask = |cur: u64, w: u64| {
            // SAFETY: the entry and the job's lists, as the title's tick leaves them.
            unsafe {
                put::<u64>(entry.0, cur | w << 61 | texinfo as u64);
                put::<u64>(entry.0 + 8, 0);
            }
            title_lists(job, g(&title.jobs_pending), g(&title.jobs_reading));
            residency_update(job as u64)
        };

        // Two levels of none, whole: a range of entry 1's pages, one read of them.
        assert_eq!(ask(0, 2), 41);
        let texture = slot.texture();
        let range = memory(texture);
        assert!(texture != 0 && layer::is_range(range as usize));
        assert_eq!((READS.load(Ordering::Relaxed), READ_BYTES.load(Ordering::Relaxed)), (1, 4 << 12));
        assert_eq!(LAST_READ.load(Ordering::Relaxed), range as usize);
        // SAFETY: the range's first byte, read above from file offset 0x1000 (entry 1).
        assert_eq!(unsafe { get::<u8>(range as usize) }, 1);
        assert_eq!(release_ready(0, 2 | 3 << 61, range), 1);
        assert_eq!(swap_in(texinfo as u64, entry.0 as u64), 0);
        assert_eq!((slot.resident(), slot.requested(), entry.memory()), (2, 2, 0));
        assert_eq!(drop_ready(texinfo as u64, 2), 1);

        // Dropped to none: the range is given back (kept by the layer), the texture freed.
        ask(2, 0);
        assert_eq!((slot.texture(), RELEASED.load(Ordering::Relaxed)), (0, 1));
        assert!(!layer::is_range(range as usize));

        // Asked again: the same range, and no read.
        ask(0, 2);
        let again = slot.texture();
        assert!(again != 0 && again != texture);
        assert_eq!(memory(again), range);
        assert!(layer::is_range(range as usize));
        assert_eq!((READS.load(Ordering::Relaxed), READ_BYTES.load(Ordering::Relaxed)), (1, 4 << 12));
        // SAFETY: as above: the bytes the first read left.
        assert_eq!(unsafe { get::<u8>(range as usize + 0x3FFF) }, 1);
        swap_in(texinfo as u64, entry.0 as u64);

        // Three levels of two, whole to whole: a new range and a read; the swap-in gives
        // the job the old range, which the release gives back.
        ask(2, 3);
        let wider = entry.memory();
        assert!(wider != range && layer::is_range(wider as usize));
        assert_eq!((READS.load(Ordering::Relaxed), READ_BYTES.load(Ordering::Relaxed)), (2, (4 + 16) << 12));
        swap_in(texinfo as u64, entry.0 as u64);
        assert_eq!((memory(slot.texture()), entry.memory()), (wider, range));
        assert_eq!(slot.pending().load(Ordering::SeqCst), 1);
        assert_eq!(release_ready(0, 2 | 3 << 61, range), 1);
        release_levels(texinfo as u64, entry.0 as u64);
        assert_eq!((slot.pending().load(Ordering::SeqCst), slot.resident()), (0, 3));
        assert!(!layer::is_range(range as usize));
        // The pool's count: what each hand-out of the small range counted, its giving back
        // released; nothing is left.
        assert_eq!(POOL.load(Ordering::Relaxed), 0);
    }

    /// The job at the head of the pending list and no job reading, as before each update.
    fn title_lists(job: usize, pending: usize, reading: usize) {
        // SAFETY: the test's own structure.
        unsafe {
            put::<usize>(pending, job);
            put::<usize>(job, 0);
            put::<usize>(reading, 0);
        }
    }
}
