//! `DARNER_SKIP_TITLE_CLWB` (on unless `0`, `off`, `false` or `no`): the
//! title's `xmem_cache_writeback_range` is a `clwb` loop over the range it is
//! given. On the console that hands CPU-written lines to the GPU. Here the
//! range is ordinary memory whose bytes the heap feed has just been told of,
//! so the loop changes nothing a later read returns and costs a pass over
//! frame heaps 1 to 3 and the gpupool region every frame. The detour returns
//! what the function leaves in `rax` (address + len - 1, from its first
//! instruction) without running it, once the range is followed by the write
//! watch or has a host copy in the shadow (`darner_title_range_followed`).
//! Otherwise the function runs as it was, through a trampoline that runs its
//! prologue and jumps back into it.
//!
//! Only the known build's `xmem_cache_writeback_range` is hooked, and only
//! when its first bytes are the expected `lea rax, [rdx + rcx - 1]`; an
//! unknown build or other bytes leave the title as it is.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use darner_loader::callhook;

/// `xmem_cache_writeback_range` in the known build.
const WRITEBACK_RVA: usize = 0x4E4_B670;
/// `lea rax, [rdx + rcx - 1]` (rcx: address, rdx: len).
const WRITEBACK_PROLOGUE: [u8; 5] = [0x48, 0x8D, 0x44, 0x0A, 0xFF];

/// The trampoline that runs the original function, made by [`install`].
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" {
    /// `crate::list::darner_title_range_followed` in `darner-gpu` (linked
    /// through `darner-hle`; `darner` does not depend on it directly).
    fn darner_title_range_followed(address: usize, len: usize) -> bool;
}

/// `DARNER_SKIP_TITLE_CLWB` (on unless `0`, `off`, `false` or `no`): while
/// the range is followed, `xmem_cache_writeback_range` is not run after its
/// range is heard ([`written_back`]). Read once, when the hooks go in.
fn skip_title_clwb() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| skip_title_clwb_asked(std::env::var("DARNER_SKIP_TITLE_CLWB").ok().as_deref()))
}

fn skip_title_clwb_asked(value: Option<&str>) -> bool {
    !value.is_some_and(|v| ["0", "off", "false", "no"].iter().any(|s| v.trim().eq_ignore_ascii_case(s)))
}

/// What `xmem_cache_writeback_range(address, len)` returns: its first
/// instruction is `lea rax, [rdx + rcx - 1]` and nothing after it writes
/// `rax` (the loop is `and rcx, -64`, then `clwb [rcx]`, `add rcx, 64`,
/// `cmp rcx, rax`, `jbe`, and `ret`), so the address of the range's last
/// byte, wrapping as the `lea` does.
const fn writeback_result(address: usize, len: usize) -> u64 {
    address.wrapping_add(len).wrapping_sub(1) as u64
}

/// In place of `xmem_cache_writeback_range(address, len)`: while the range is
/// followed by the write watch or the shadow, return what the function would
/// leave in `rax` without running its `clwb` loop; otherwise run the original
/// through [`ORIGINAL`].
extern "system" fn written_back(address: usize, len: usize) -> u64 {
    if skip_title_clwb() && unsafe { darner_title_range_followed(address, len) } {
        return writeback_result(address, len);
    }
    let original = ORIGINAL.load(Ordering::Acquire);
    if original == 0 {
        return writeback_result(address, len);
    }
    // SAFETY: the trampoline runs the original prologue and jumps into the
    // original function; the signature is the title's.
    let f: extern "system" fn(usize, usize) -> u64 = unsafe { std::mem::transmute(original) };
    f(address, len)
}

/// Hooks `xmem_cache_writeback_range` of the known build at `base`, if its
/// first bytes are [`WRITEBACK_PROLOGUE`]. Returns whether the hook went in.
pub(crate) fn install(base: usize, build: Option<&darner_game::KnownBuild>) -> bool {
    if build.is_none() {
        return false;
    }
    let entry = base + WRITEBACK_RVA;
    // SAFETY: the image stays mapped and nothing of it has run yet.
    let trampoline = match unsafe { callhook::original_trampoline(entry, &WRITEBACK_PROLOGUE) } {
        Ok(t) => t,
        Err(e) => {
            println!("cache writeback  xmem_cache_writeback_range: left as the title wrote it ({e})");
            return false;
        }
    };
    ORIGINAL.store(trampoline, Ordering::Release);
    // SAFETY: as above; the routine has the title function's signature.
    match unsafe { callhook::replace_entries(&[(entry, &WRITEBACK_PROLOGUE, written_back as *const () as usize)]) } {
        Ok(()) => {
            if skip_title_clwb() {
                println!(
                    "cache writeback  xmem_cache_writeback_range: clwb loop skipped for ranges the heap feed follows (DARNER_SKIP_TITLE_CLWB=0 runs it)"
                );
            } else {
                println!(
                    "cache writeback  xmem_cache_writeback_range: clwb loop runs as the title wrote it (DARNER_SKIP_TITLE_CLWB=0)"
                );
            }
            true
        }
        Err((_, e)) => {
            ORIGINAL.store(0, Ordering::Release);
            println!("cache writeback  xmem_cache_writeback_range: left as the title wrote it ({e})");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{skip_title_clwb_asked, writeback_result};

    #[test]
    fn skipped_writeback_returns_what_the_titles_lea_leaves_in_rax() {
        // `lea rax, [rdx + rcx - 1]` with rcx the address and rdx the length.
        assert_eq!(writeback_result(0x2_4000_0000, 0x1000), 0x2_4000_0fff);
        assert_eq!(writeback_result(0x2_4000_003f, 2), 0x2_4000_0040);
        assert_eq!(writeback_result(0x2_4000_0000, 0x0AE0_0000), 0x2_4ADF_FFFF);
        // A length of zero (the title's loop still writes one line back):
        // the byte before the address.
        assert_eq!(writeback_result(0x2_4000_0040, 0), 0x2_4000_003f);
        // Wrapping as the `lea` does, never a panic on a title thread.
        assert_eq!(writeback_result(0, 0), u64::MAX);
        assert_eq!(writeback_result(usize::MAX, 2), 0);
    }

    #[test]
    fn title_clwb_is_skipped_unless_asked_not_to() {
        for on in [None, Some(""), Some("1"), Some("on"), Some("yes"), Some("anything")] {
            assert!(skip_title_clwb_asked(on), "{on:?}");
        }
        for off in ["0", " 0 ", "off", "OFF", "false", "no"] {
            assert!(!skip_title_clwb_asked(Some(off)), "{off:?}");
        }
    }
}
