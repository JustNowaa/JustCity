//! JustCity (2026-12-07): the hardware ray tracing path's many small buffers (one per bottom
//! structure, one per decoded meshlet index buffer) placed in heaps of ours instead of each
//! being a committed resource of its own (`DARNER_HWRT_PLACED`, on unless 0).
//!
//! Why: a sampled profile on an RTX 4050 Laptop (127 s of open world, hardware ray tracing on)
//! had 15,763 samples inside `HwRtManager::execute_blas_batch` on the list threads, and 55% of
//! them were the creation of committed buffers: 29% `alloc_or_reuse_as` ->
//! `create_default_buffer`, 26% the meshlet index cache's upload buffers; their innermost frames
//! were the kernel's `CreateAllocation` and the wait for the allocation to be resident. 7,654
//! builds, 3,337 rehydrates and 2,018 compaction copies each made one. A placed buffer in a heap
//! that is resident already asks the kernel for nothing but an address.
//!
//! How: heaps of [`HEAP_BYTES`], given out in units of 64 KiB (a buffer's placement alignment,
//! which a committed buffer takes too, so nothing more of the card is used per buffer), first fit.
//! The pool keeps a reference of its own to every buffer it places; a range is free again when
//! that reference is the only one left, which is looked for when no range fits and before a new
//! heap is made. So whoever holds the buffer (a list in flight, a table of structures, the
//! retire queue past its fence) keeps the range, with no change to how they hold it. Heaps left
//! wholly free, but for one, are given back then.
//!
//! A buffer of more than [`LARGEST`] bytes, or any when a heap cannot be made, is `None`: the
//! caller makes a committed one as before.

use std::sync::Mutex;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::Interface;

const UNIT: u64 = 64 << 10;
const HEAP_BYTES: u64 = 32 << 20;
const HEAP_UNITS: u32 = (HEAP_BYTES / UNIT) as u32;
const LARGEST: u64 = 8 << 20;

/// Which of the two pools.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Of {
    /// Acceleration structures (the card's own memory).
    Structures,
    /// Decoded index buffers (upload memory).
    Uploads,
}

struct Heap {
    heap: ID3D12Heap,
    /// Free ranges, in units, sorted by start, none touching another.
    free: Vec<(u32, u32)>,
}

struct Placed {
    buffer: ID3D12Resource,
    heap: usize,
    start: u32,
    units: u32,
}

#[derive(Default)]
struct Pool {
    /// (`None`: given back.)
    heaps: Vec<Option<Heap>>,
    placed: Vec<Placed>,
    /// Counts for the log: buffers placed, heaps made, sweeps, ranges freed by them.
    made: [u64; 4],
}

// SAFETY: D3D12 heaps and resources are free-threaded.
unsafe impl Send for Pool {}

static POOLS: [Mutex<Option<Pool>>; 2] = [Mutex::new(None), Mutex::new(None)];

fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("DARNER_HWRT_PLACED").is_none_or(|v| v != "0"))
}

/// The first free range of `units` in `free`, taken out of it.
fn take(free: &mut Vec<(u32, u32)>, units: u32) -> Option<u32> {
    let i = free.iter().position(|&(_, n)| n >= units)?;
    let (start, n) = free[i];
    if n == units {
        free.remove(i);
    } else {
        free[i] = (start + units, n - units);
    }
    Some(start)
}

/// `start..start + units` is free again: joined with its neighbours.
fn give(free: &mut Vec<(u32, u32)>, start: u32, units: u32) {
    let i = free.partition_point(|&(s, _)| s < start);
    free.insert(i, (start, units));
    if i + 1 < free.len() && free[i].0 + free[i].1 == free[i + 1].0 {
        free[i].1 += free[i + 1].1;
        free.remove(i + 1);
    }
    if i > 0 && free[i - 1].0 + free[i - 1].1 == free[i].0 {
        free[i - 1].1 += free[i].1;
        free.remove(i);
    }
}

/// Whether the pool's reference to `buffer` is the only one.
fn only_ours(buffer: &ID3D12Resource) -> bool {
    let raw = buffer.as_raw();
    // SAFETY: a live COM object: its first word is its table, which starts with IUnknown's; a
    // reference taken and given back at once says how many there are.
    unsafe {
        let table = *(raw as *const *const windows::core::IUnknown_Vtbl);
        ((*table).AddRef)(raw);
        ((*table).Release)(raw) == 1
    }
}

impl Pool {
    /// Frees the ranges of buffers nobody else holds; gives back heaps left wholly free, but one.
    fn sweep(&mut self) {
        self.made[2] += 1;
        let mut i = 0;
        while i < self.placed.len() {
            if only_ours(&self.placed[i].buffer) {
                let p = self.placed.swap_remove(i);
                if let Some(h) = self.heaps[p.heap].as_mut() {
                    give(&mut h.free, p.start, p.units);
                }
                self.made[3] += 1;
                // (`p.buffer` is released here, before anything else is placed in its range.)
            } else {
                i += 1;
            }
        }
        let mut spare = false;
        for slot in &mut self.heaps {
            if slot.as_ref().is_some_and(|h| h.free == [(0, HEAP_UNITS)]) {
                if spare {
                    *slot = None;
                } else {
                    spare = true;
                }
            }
        }
    }

    fn fit(&mut self, units: u32) -> Option<(usize, u32)> {
        self.heaps
            .iter_mut()
            .enumerate()
            .find_map(|(i, h)| Some((i, take(&mut h.as_mut()?.free, units)?)))
    }
}

/// A buffer of `width` bytes placed in a heap of pool `of`, in `state`; `None` if it is not to
/// be placed (off, too large, no heap): the caller makes a committed one.
pub(crate) fn buffer(
    device: &ID3D12Device,
    of: Of,
    width: u64,
    flags: D3D12_RESOURCE_FLAGS,
    state: D3D12_RESOURCE_STATES,
) -> Option<ID3D12Resource> {
    if !on() || width == 0 || width > LARGEST {
        return None;
    }
    let units = width.div_ceil(UNIT) as u32;
    let mut guard = POOLS[of as usize].lock().unwrap_or_else(|e| e.into_inner());
    let pool = guard.get_or_insert_with(Pool::default);
    let (heap_index, start) = match pool.fit(units) {
        Some(at) => at,
        None => {
            pool.sweep();
            match pool.fit(units) {
                Some(at) => at,
                None => {
                    let (kind, ledger) = match of {
                        Of::Structures => (D3D12_HEAP_TYPE_DEFAULT, crate::cardledger::Kind::AccelStructure),
                        Of::Uploads => (D3D12_HEAP_TYPE_UPLOAD, crate::cardledger::Kind::Shared),
                    };
                    let desc = D3D12_HEAP_DESC {
                        SizeInBytes: HEAP_BYTES,
                        Properties: D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() },
                        Alignment: 0,
                        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
                    };
                    let mut heap: Option<ID3D12Heap> = None;
                    // SAFETY: plain heap creation.
                    if let Err(e) = unsafe { device.CreateHeap(&desc, &mut heap) } {
                        static SAID: std::sync::Once = std::sync::Once::new();
                        SAID.call_once(|| tracing::warn!(error = %e, ?of, "hwrt placed: no heap; committed buffers instead"));
                        return None;
                    }
                    let heap = heap?;
                    crate::cardledger::heap(&heap, ledger);
                    pool.made[1] += 1;
                    let mut free = vec![(0, HEAP_UNITS)];
                    let start = take(&mut free, units)?;
                    let made = Some(Heap { heap, free });
                    let index = match pool.heaps.iter().position(Option::is_none) {
                        Some(i) => {
                            pool.heaps[i] = made;
                            i
                        }
                        None => {
                            pool.heaps.push(made);
                            pool.heaps.len() - 1
                        }
                    };
                    (index, start)
                }
            }
        }
    };
    let heap = pool.heaps[heap_index].as_ref()?.heap.clone();
    let mut res: Option<ID3D12Resource> = None;
    // SAFETY: a buffer in a range of the heap nothing else is placed in.
    let made = unsafe {
        device.CreatePlacedResource(
            &heap,
            u64::from(start) * UNIT,
            &D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: width.max(256).next_multiple_of(256),
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: flags,
                ..Default::default()
            },
            state,
            None,
            &mut res,
        )
    };
    let Some(buffer) = made.ok().and(res) else {
        if let Some(h) = pool.heaps[heap_index].as_mut() {
            give(&mut h.free, start, units);
        }
        return None;
    };
    pool.placed.push(Placed { buffer: buffer.clone(), heap: heap_index, start, units });
    pool.made[0] += 1;
    Some(buffer)
}

/// For the log: of each pool, buffers placed, heaps made, heaps now, buffers held now, sweeps,
/// ranges freed.
pub(crate) fn counts() -> [[u64; 6]; 2] {
    let mut out = [[0; 6]; 2];
    for (o, pool) in out.iter_mut().zip(&POOLS) {
        if let Some(p) = pool.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let heaps = p.heaps.iter().flatten().count() as u64;
            *o = [p.made[0], p.made[1], heaps, p.placed.len() as u64, p.made[2], p.made[3]];
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_are_taken_first_fit_and_joined_when_given_back() {
        let mut free = vec![(0, 512)];
        assert_eq!(take(&mut free, 2), Some(0));
        assert_eq!(take(&mut free, 3), Some(2));
        assert_eq!(take(&mut free, 1), Some(5));
        assert_eq!(free, [(6, 506)]);
        // The middle one back: a hole; a request that fits it takes it, a larger one does not.
        give(&mut free, 2, 3);
        assert_eq!(free, [(2, 3), (6, 506)]);
        assert_eq!(take(&mut free, 4), Some(6));
        assert_eq!(take(&mut free, 3), Some(2));
        assert_eq!(free, [(10, 502)]);
        // Given back in any order, all is one range again.
        give(&mut free, 5, 1);
        give(&mut free, 0, 2);
        give(&mut free, 6, 4);
        give(&mut free, 2, 3);
        assert_eq!(free, [(0, 512)]);
        assert_eq!(take(&mut free, 513), None);
        assert_eq!(take(&mut free, 512), Some(0));
        assert!(free.is_empty());
        give(&mut free, 0, 512);
        assert_eq!(free, [(0, 512)]);
    }
}
