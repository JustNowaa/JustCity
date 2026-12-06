//! JustCity: the lanes' payload rounds stepped 16 at a time with AVX2.
//!
//! Ported from ReVIctory's `victory-formats/src/bcpack/avx2.rs` (GPL-3.0-or-later,
//! ReTerryDavis and the ReVIctory contributors): whether a lane reads, decodes, takes a
//! byte or delivers is a mask instead of a branch the processor cannot foresee, the byte
//! budget of a round a count of mask bits, the bytes reach their lanes through one
//! shuffle, and the bucket search and the division of the rANS step are done for all the
//! lanes at once. Fitted to this decoder's order of a round (grant and publish, then
//! step) and kept to the stretch where no lane's fragment can begin or end: headers,
//! fragment ends, the stream's end and every error stay in the scalar code of
//! `lanes_strip`, which also takes over on a round this code will not do.
//!
//! `DARNER_BCPACK_FAST=0` turns it off; the tests hold it to the scalar rounds byte for
//! byte.

use super::{LOW, Lane, ModelTable, NONE, ROUND_BYTES, Tables};
use std::arch::x86_64::*;

/// For the tests: calls of [`rounds`], rounds done in them, and scalar rounds one at a time.
#[cfg(test)]
pub(super) static COUNTS: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];

/// Whether this processor runs [`rounds`].
pub(super) fn usable() -> bool {
    std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("popcnt")
}

/// 16 lanes of u32: lanes 0-7, lanes 8-15.
#[derive(Clone, Copy)]
struct V(__m256i, __m256i);

#[target_feature(enable = "avx2")]
fn load(a: &[u32; 16]) -> V {
    // SAFETY: 16 u32 in bounds; unaligned loads.
    unsafe { V(_mm256_loadu_si256(a.as_ptr().cast()), _mm256_loadu_si256(a.as_ptr().add(8).cast())) }
}

#[target_feature(enable = "avx2")]
fn store(a: &mut [u32; 16], v: V) {
    // SAFETY: as above.
    unsafe {
        _mm256_storeu_si256(a.as_mut_ptr().cast(), v.0);
        _mm256_storeu_si256(a.as_mut_ptr().add(8).cast(), v.1);
    }
}

macro_rules! each {
    ($f:expr, $($a:expr),*) => {
        V($f($($a.0),*), $f($($a.1),*))
    };
}

#[target_feature(enable = "avx2")]
fn splat(v: u32) -> V {
    let v = _mm256_set1_epi32(v as i32);
    V(v, v)
}

/// Lane bits to lane masks.
#[target_feature(enable = "avx2")]
fn mask(bits: u32) -> V {
    let lo = _mm256_setr_epi32(1, 2, 4, 8, 16, 32, 64, 128);
    let hi = _mm256_setr_epi32(256, 512, 1024, 2048, 4096, 8192, 16384, 32768);
    let b = _mm256_set1_epi32(bits as i32);
    V(_mm256_cmpeq_epi32(_mm256_and_si256(b, lo), lo), _mm256_cmpeq_epi32(_mm256_and_si256(b, hi), hi))
}

/// Lane masks to lane bits.
#[target_feature(enable = "avx2")]
fn bits(v: V) -> u32 {
    let lo = _mm256_movemask_ps(_mm256_castsi256_ps(v.0)) as u32;
    let hi = _mm256_movemask_ps(_mm256_castsi256_ps(v.1)) as u32;
    lo | hi << 8
}

/// `b` where `m`, else `a`.
#[target_feature(enable = "avx2")]
fn select(a: V, b: V, m: V) -> V {
    V(_mm256_blendv_epi8(a.0, b.0, m.0), _mm256_blendv_epi8(a.1, b.1, m.1))
}

/// Per 8 lane bits, each set lane's rank among them, 0x80 for the others (a shuffle
/// control that sends consecutive bytes to the set lanes).
static RANKS: [[u8; 8]; 256] = {
    let mut t = [[0x80; 8]; 256];
    let mut m = 0;
    while m < 256 {
        let (mut j, mut rank) = (0, 0);
        while j < 8 {
            if m >> j & 1 != 0 {
                t[m][j] = rank;
                rank += 1;
            }
            j += 1;
        }
        m += 1;
    }
    t
};

/// Per count k (0-8) and 8 bits, the lowest k of the bits.
static LOWEST: [[u8; 256]; 9] = {
    let mut t = [[0; 256]; 9];
    let mut k = 0;
    while k <= 8 {
        let mut m = 0;
        while m < 256 {
            let (mut j, mut kept, mut v) = (0, 0, 0);
            while j < 8 {
                if m >> j & 1 != 0 && kept < k {
                    v |= 1 << j;
                    kept += 1;
                }
                j += 1;
            }
            t[k][m] = v as u8;
            m += 1;
        }
        k += 1;
    }
    t
};

/// The lowest `k` (at most 8) of 16 lane bits.
#[inline(always)]
fn lowest(bits: u32, k: u32) -> u32 {
    let lo = bits & 0xff;
    let c = lo.count_ones();
    let in_lo = u32::from(LOWEST[k as usize][lo as usize]);
    let both = lo | u32::from(LOWEST[k.saturating_sub(c) as usize][(bits >> 8 & 0xff) as usize]) << 8;
    if c >= k { in_lo } else { both }
}

/// 16 lanes of u16.
#[target_feature(enable = "avx2")]
fn load16(a: &[u16; 16]) -> __m256i {
    // SAFETY: 16 u16 in bounds; an unaligned load.
    unsafe { _mm256_loadu_si256(a.as_ptr().cast()) }
}

/// 16 lanes of u16 to u32.
#[target_feature(enable = "avx2")]
fn widen(v: __m256i) -> V {
    V(_mm256_cvtepu16_epi32(_mm256_castsi256_si128(v)), _mm256_cvtepu16_epi32(_mm256_extracti128_si256::<1>(v)))
}

/// 16 lanes of u32 below 256 to bytes.
#[target_feature(enable = "avx2")]
fn bytes(v: V) -> [u8; 16] {
    let packed = _mm256_permute4x64_epi64::<0b11_01_10_00>(_mm256_packus_epi32(v.0, v.1));
    let row = _mm_packus_epi16(_mm256_castsi256_si128(packed), _mm256_extracti128_si256::<1>(packed));
    let mut out = [0u8; 16];
    // SAFETY: 16 bytes in bounds; an unaligned store.
    unsafe { _mm_storeu_si128(out.as_mut_ptr().cast(), row) };
    out
}

/// The lanes' models for [`rans`], a lane per column: per bucket 0-7 its last slot (the
/// top bit flipped for a signed compare), and what changes from it to the next bucket
/// (`xor`) in the decode frequency, the start and the first symbol; and bucket 0's own.
struct Models {
    bound: [[u16; 16]; 8],
    freq: [[u16; 16]; 8],
    start: [[u16; 16]; 8],
    base: [[u16; 16]; 8],
    freq0: [u16; 16],
    start0: [u16; 16],
    base0: [u16; 16],
}

impl Models {
    fn new() -> Self {
        Models {
            bound: [[0x7fff; 16]; 8],
            freq: [[0; 16]; 8],
            start: [[0; 16]; 8],
            base: [[0; 16]; 8],
            freq0: [0; 16],
            start0: [0; 16],
            base0: [0; 16],
        }
    }

    /// Lane `j` decodes with `m`.
    fn set(&mut self, j: usize, m: &ModelTable) {
        let e = &m.buckets;
        self.freq0[j] = e[0].eff_freq;
        self.start0[j] = e[0].eff_start;
        self.base0[j] = e[0].base_sym.into();
        for b in 0..8 {
            self.bound[b][j] = e[b].last_slot ^ 0x8000;
            self.freq[b][j] = e[b].eff_freq ^ e[b + 1].eff_freq;
            self.start[b][j] = e[b].eff_start ^ e[b + 1].eff_start;
            self.base[b][j] = u16::from(e[b].base_sym ^ e[b + 1].base_sym);
        }
    }
}

/// One rANS decode per lane at states `x`, each lane with its model in `m`: the symbols
/// and the next states, as `Lane::decode_symbol` makes them.
#[target_feature(enable = "avx2")]
#[inline]
fn rans(m: &Models, x: V) -> (V, V) {
    // The bucket: the first whose last slot is at or above the slot (they ascend; the
    // last used one's and the tail's are 65535). All the buckets are compared at once;
    // the buckets passed are the first ones, so the `xor` of their changes leaves the
    // found bucket's frequency, start and first symbol, with no step waiting for the
    // one before. 16 bits each, so the 16 lanes search in one register.
    let slot = each!(_mm256_and_si256, x, splat(0xffff));
    let flip = _mm256_set1_epi16(i16::MIN);
    let slot16 = _mm256_xor_si256(_mm256_permute4x64_epi64::<0b11_01_10_00>(_mm256_packus_epi32(slot.0, slot.1)), flip);
    let zero = _mm256_setzero_si256();
    let (mut freq, mut start, mut base) = ([zero; 8], [zero; 8], [zero; 8]);
    for b in 0..8 {
        let passed = _mm256_cmpgt_epi16(slot16, load16(&m.bound[b]));
        freq[b] = _mm256_and_si256(passed, load16(&m.freq[b]));
        start[b] = _mm256_and_si256(passed, load16(&m.start[b]));
        base[b] = _mm256_and_si256(passed, load16(&m.base[b]));
    }
    let freq = widen(fold(freq, load16(&m.freq0)));
    let start = widen(fold(start, load16(&m.start0)));
    let base = widen(fold(base, load16(&m.base0)));
    // Offset and frequency are below 2^16, where a float division rounds the quotient
    // right. Bucket 0 holds symbol 0 alone, on fewer slots than its frequency: its
    // quotient is 0 without a mask.
    let offset = each!(_mm256_sub_epi32, slot, start);
    let q = V(
        _mm256_cvttps_epi32(_mm256_div_ps(_mm256_cvtepi32_ps(offset.0), _mm256_cvtepi32_ps(freq.0))),
        _mm256_cvttps_epi32(_mm256_div_ps(_mm256_cvtepi32_ps(offset.1), _mm256_cvtepi32_ps(freq.1))),
    );
    let sym = each!(_mm256_add_epi32, base, q);
    // The quotient times the frequency is at most the offset: 16 bits. The state's upper
    // half times the frequency has 32: the two halves of a 16-bit multiply.
    let rem = each!(_mm256_sub_epi32, offset, each!(_mm256_mullo_epi16, q, freq));
    let upper = each!(_mm256_srli_epi32::<16>, x);
    let scaled = each!(
        _mm256_or_si256,
        each!(_mm256_mullo_epi16, upper, freq),
        each!(_mm256_slli_epi32::<16>, each!(_mm256_mulhi_epu16, upper, freq))
    );
    (sym, each!(_mm256_add_epi32, scaled, rem))
}

/// The `xor` of eight registers and `first`, in pairs.
#[target_feature(enable = "avx2")]
#[inline]
fn fold(v: [__m256i; 8], first: __m256i) -> __m256i {
    let a = _mm256_xor_si256(_mm256_xor_si256(v[0], v[1]), _mm256_xor_si256(v[2], v[3]));
    let b = _mm256_xor_si256(_mm256_xor_si256(v[4], v[5]), _mm256_xor_si256(v[6], v[7]));
    _mm256_xor_si256(_mm256_xor_si256(a, b), first)
}

/// [`rans`] in every lane with model `model`, at the states `x` (16 at a time), for the
/// tests: the symbols and next states.
///
/// # Safety
/// The processor has AVX2.
#[cfg(test)]
#[target_feature(enable = "avx2")]
pub(super) unsafe fn rans_all(t: &Tables, model: u8, x: &[u32]) -> Vec<(u32, u32)> {
    let mut models = Models::new();
    for j in 0..16 {
        models.set(j, &t.models[usize::from(model)]);
    }
    let mut decoded = Vec::with_capacity(x.len());
    for x in x.chunks_exact(16) {
        let (sym, next) = rans(&models, load(x.try_into().unwrap()));
        let (mut a, mut b) = ([0; 16], [0; 16]);
        store(&mut a, sym);
        store(&mut b, next);
        decoded.extend(a.into_iter().zip(b));
    }
    decoded
}

/// Up to `most` rounds of the schedule, as the scalar rounds of `lanes_strip` do them:
/// every lane is in a payload (phase 3, bytes left) or draining one (phase 4), and at
/// least `most` symbols are left to each. Stops before a round it will not do (fewer than
/// 16 input bytes left, nothing to grant or publish, a lane reading its fragment's last
/// byte, a draining lane at or below 2^24, a state on the unused slot), with the state as
/// that round finds it, and after the strip's last position. Whether a round was done.
///
/// # Safety
/// The processor has AVX2 and POPCNT ([`usable`]).
#[target_feature(enable = "avx2,popcnt")]
#[allow(clippy::too_many_arguments)]
pub(super) unsafe fn rounds<const LANES: usize, const PER: usize, const STRIDE: usize>(
    t: &Tables,
    lanes: &mut [Lane; LANES],
    src: &[u8],
    src_pos: &mut usize,
    records: &mut [[u8; STRIDE]],
    pos: &mut usize,
    slots: &mut u32,
    most: usize,
) -> bool {
    let positions = records.len() * PER;
    if LANES > 16 || STRIDE != LANES * PER || *pos >= positions {
        return false;
    }
    let live = (1u32 << LANES) - 1;
    let (mut xa, mut la, mut lt, mut oa, mut ra) = ([0u32; 16], [0u32; 16], [0u32; 16], [0u32; 16], [0u32; 16]);
    let (mut latched, mut holding, mut payload) = (0u32, 0u32, 0u32);
    let mut models = Models::new();
    for (j, lane) in lanes.iter().enumerate() {
        xa[j] = lane.x;
        la[j] = lane.left;
        if lane.phase == 3 {
            payload |= 1 << j;
        }
        if lane.latch >= 0 {
            lt[j] = lane.latch as u32;
            latched |= 1 << j;
        }
        if lane.out >= 0 {
            oa[j] = lane.out as u32;
            holding |= 1 << j;
        }
        models.set(j, &t.models[usize::from(lane.model)]);
    }
    // The current position's symbols, those published already among them.
    {
        let rec = &records[*pos / PER];
        for j in 0..LANES {
            ra[j] = u32::from(rec[j * PER + *pos % PER]);
        }
    }
    let (zero, one, sign, low) = (splat(0), splat(1), splat(0x8000_0000), splat(LOW ^ 0x8000_0000));
    let payload_v = mask(payload);
    let mut rounds = most;
    let (mut x, mut left, mut latch, mut out, mut symbols) = (load(&xa), load(&la), load(&lt), load(&oa), load(&ra));
    // Symbols decoded per lane.
    let mut decodes = zero;
    let mut done = *slots;
    let mut next = *src_pos;
    let mut ran = false;
    while rounds > 0 && src.len() - next >= 16 {
        // Grant and publish: a lane holding a symbol of a position it has delivered
        // waits; of the others, those without a byte ask, in order, 8 at most, and
        // those past the 8th byte wait for the next round.
        let free = !(holding & done) & live;
        let asking = free & !latched & payload;
        let fetch = lowest(asking, ROUND_BYTES as u32);
        let active = free & !(asking & !fetch);
        let deliver = active & holding;
        if fetch | deliver == 0 {
            break;
        }
        let taken = fetch.count_ones() as usize;
        let latch1 = if fetch != 0 {
            // SAFETY: 16 bytes from `next` are in bounds (the loop's condition).
            let input = unsafe { _mm_loadu_si128(src.as_ptr().add(next).cast()) };
            let ranks_lo = u64::from_le_bytes(RANKS[(fetch & 0xff) as usize]);
            // The upper lanes' ranks follow the lower lanes' bytes (0x80 plus a count
            // keeps its top bit).
            let ranks_hi =
                u64::from_le_bytes(RANKS[(fetch >> 8) as usize]) + 0x0101_0101_0101_0101 * u64::from((fetch & 0xff).count_ones());
            let spread = _mm_shuffle_epi8(input, _mm_set_epi64x(ranks_hi as i64, ranks_lo as i64));
            let fresh = V(_mm256_cvtepu8_epi32(spread), _mm256_cvtepu8_epi32(_mm_srli_si128::<8>(spread)));
            select(latch, fresh, mask(fetch))
        } else {
            latch
        };
        // Step: every lane in a payload that did not wait has a byte now, and takes it
        // while below 2^24 ...
        let active_v = mask(active);
        let below = each!(_mm256_cmpeq_epi32, each!(_mm256_srli_epi32::<24>, x), zero);
        let read_v = each!(_mm256_and_si256, below, each!(_mm256_and_si256, active_v, payload_v));
        let read = bits(read_v);
        let x1 = select(x, each!(_mm256_or_si256, each!(_mm256_slli_epi32::<8>, x), latch1), read_v);
        // ... and decodes while above.
        let above = bits(each!(_mm256_cmpgt_epi32, each!(_mm256_xor_si256, x1, sign), low));
        let decoded_v = mask(active & above);
        let unused = each!(_mm256_and_si256, decoded_v, each!(_mm256_cmpeq_epi32, each!(_mm256_slli_epi32::<16>, x1), zero));
        let last = bits(each!(_mm256_cmpeq_epi32, left, one));
        if bits(unused) != 0 || read & last != 0 || active & !payload & !above != 0 {
            // A fragment's end or an error: the scalar round's.
            break;
        }
        let (sym, next_x) = rans(&models, x1);
        // The round is done from here on.
        latch = latch1;
        latched = (latched | fetch) & !read;
        next += taken;
        left = each!(_mm256_add_epi32, left, read_v);
        if deliver != 0 {
            symbols = select(symbols, out, mask(deliver));
            holding &= !deliver;
            done |= deliver;
        }
        x = select(x1, next_x, decoded_v);
        out = select(out, sym, decoded_v);
        holding |= bits(decoded_v);
        decodes = each!(_mm256_sub_epi32, decodes, decoded_v);
        rounds -= 1;
        ran = true;
        if done == live {
            let row = bytes(symbols);
            let rec = &mut records[*pos / PER];
            for j in 0..LANES {
                rec[j * PER + *pos % PER] = row[j];
            }
            done = 0;
            *pos += 1;
            if *pos == positions {
                break;
            }
        }
    }
    #[cfg(test)]
    {
        COUNTS[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        COUNTS[1].fetch_add((most - rounds) as u64, std::sync::atomic::Ordering::Relaxed);
    }
    if !ran {
        return false;
    }
    if done != 0 {
        let row = bytes(symbols);
        let rec = &mut records[*pos / PER];
        for j in 0..LANES {
            if done >> j & 1 != 0 {
                rec[j * PER + *pos % PER] = row[j];
            }
        }
    }
    let mut da = [0u32; 16];
    store(&mut xa, x);
    store(&mut la, left);
    store(&mut lt, latch);
    store(&mut oa, out);
    store(&mut da, decodes);
    for (j, lane) in lanes.iter_mut().enumerate() {
        lane.x = xa[j];
        lane.left = la[j];
        lane.latch = if latched >> j & 1 != 0 { lt[j] as i16 } else { NONE };
        lane.out = if holding >> j & 1 != 0 { oa[j] as i16 } else { NONE };
        lane.remaining -= da[j] as usize;
    }
    *slots = done;
    *src_pos = next;
    true
}
