//! JustCity: the title's script natives found by the id each one carries, and one of them
//! made to call code of ours first, so that the F1 cheat page has a call-in on the game's
//! script update thread (`DARNER_CHEATS`, on unless `0`; `darner_hle::title_natives`).
//!
//! The method is ViceHook's (https://github.com/0x000NULL/vicehook, MIT, Copyright 2026 Ethan
//! Aldrich; `src/core.cpp`, `scanNatives` and its tick on `PLAYER_PED_ID`), written again
//! here: nothing of its code is linked. What it found out about the title
//! (game_scarlett_master.exe 1.0.2.1): a native's handler takes one context
//! (`{ args: *u64, ret: *u64, argc: i32, retc: i32 }`), begins, within its first 0x50 bytes,
//! with `cmp dword [rcx+10h], 0 ; js <cold>`, and the cold block, for a negative `argc`,
//! writes the handler's own 64-bit id with a `mov r64, imm64`. Reading that id back finds a
//! native without any address from a table, and is the check: a handler is used only under
//! the id its own code states, and an id two functions state is used by none.
//!
//! Between the `cmp` and the `js` nearly every handler of this build keeps the context in a
//! register that lasts (`mov rsi, rcx`, three bytes: 6,500 or so of its 6,820 natives, read
//! from the image 2026-12-06 with `natscan.py`; `PLAYER_PED_ID` is
//! `56 57 53 48 83 ec 30 | 83 79 10 00 | 48 89 ce | 78 37`). The first call-in here took only
//! a `js` right behind the `cmp` and so found no place in the user's game ("the native's check
//! is not laid out as expected"). One such `mov` (64-bit, register to register: it changes no
//! flag and means the same anywhere) is now taken along.
//!
//! The call-in: the `cmp`, that `mov` if there is one, and the `js` (six, nine, ten or
//! thirteen bytes, whole instructions, exactly the ones looked for) become a jump to a stub
//! that keeps every register a call may change, calls ours with the context, then makes the
//! same `cmp`, the same `mov`, the same `js` to the same place, and goes on behind them. Made
//! before the title runs. Not made when ViceHook is loaded: it reads the same bytes to find
//! the native, and has its own tick there (the cheat page goes through ViceHook's exports
//! then).

use std::sync::OnceLock;

use crate::title_code::Patched;

/// A native found: its id, its handler, and the `cmp`/`js` in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    pub id: u64,
    /// The handler's first byte.
    pub handler: usize,
    /// The `cmp dword [rcx+10h], 0`.
    pub site: usize,
    /// How many bytes the `cmp`, the `mov` of [`Found::between`] and the `js` take; 0:
    /// something else stands between the `cmp` and the `js` (found, callable, but not a place
    /// for the call-in).
    pub taken: usize,
    /// The one `mov r64, r64` between the `cmp` and the `js`, if there is one.
    pub between: Option<[u8; 3]>,
    /// Where the `js` goes.
    pub cold: usize,
}

/// `cmp dword [rcx+10h], 0`.
const CMP: [u8; 4] = [0x83, 0x79, 0x10, 0x00];

/// Whether the three bytes are one `mov r64, r64` (REX.W with or without the registers' high
/// bits, `89` or `8b`, both operands registers): no flag changes, nothing in it depends on
/// where it stands.
fn register_mov(b: &[u8]) -> bool {
    b.len() == 3 && matches!(b[0], 0x48 | 0x49 | 0x4c | 0x4d) && matches!(b[1], 0x89 | 0x8b) && b[2] >> 6 == 3
}

fn u16_at(image: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_le_bytes(image.get(at..at + 2)?.try_into().ok()?)))
}

fn u32_at(image: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(image.get(at..at + 4)?.try_into().ok()?) as usize)
}

/// The image's function table (offset, count of 12-byte entries) and its `.text` (from, to),
/// from its headers.
fn tables(image: &[u8]) -> Option<((usize, usize), (usize, usize))> {
    if image.get(..2)? != b"MZ" {
        return None;
    }
    let pe = u32_at(image, 0x3c)?;
    if image.get(pe..pe + 4)? != b"PE\0\0" {
        return None;
    }
    let sections = u16_at(image, pe + 6)?;
    let optional_len = u16_at(image, pe + 20)?;
    let optional = pe + 24;
    // PE32+ only; the exception directory is its fourth.
    if u16_at(image, optional)? != 0x20b || optional_len < 112 + 4 * 8 {
        return None;
    }
    let functions = (u32_at(image, optional + 112 + 3 * 8)?, u32_at(image, optional + 112 + 3 * 8 + 4)? / 12);
    let table = optional + optional_len;
    let text = (0..sections).find_map(|i| {
        let s = table + i * 40;
        (image.get(s..s + 8)? == b".text\0\0\0").then_some(())?;
        let (len, from) = (u32_at(image, s + 8)?, u32_at(image, s + 12)?);
        Some((from, from.checked_add(len)?))
    })?;
    (functions.0.checked_add(functions.1.checked_mul(12)?)? <= image.len() && text.1 <= image.len()).then_some((functions, text))
}

/// The natives of `wanted` in the image (its bytes as mapped, offsets from its base): each
/// under the id its own code states. An id stated by more than one function is left out.
pub fn scan(image: &[u8], wanted: &[u64]) -> Vec<Found> {
    let Some(((table, count), (t0, t1))) = tables(image) else {
        return Vec::new();
    };
    let mut found: Vec<(Found, u32)> = Vec::new();
    for i in 0..count {
        let (Some(begin), Some(end)) = (u32_at(image, table + i * 12), u32_at(image, table + i * 12 + 4)) else {
            break;
        };
        if begin < t0 || end > t1 || end < begin + 0x10 {
            continue;
        }
        let f = &image[begin..end];
        let len = f.len().min(0x50);
        let Some(o) = (0..len.saturating_sub(3)).find(|&o| f[o..o + 4] == CMP) else {
            continue;
        };
        // The `js` behind it, short or near.
        let mut cold = None;
        let mut k = o + 4;
        while k < o + 16 && k + 6 <= f.len() {
            if f[k] == 0x78 {
                cold = Some((k, 2, (begin + k + 2) as i64 + i64::from(f[k + 1] as i8)));
                break;
            }
            if f[k] == 0x0f && f[k + 1] == 0x88 {
                cold = Some((k, 6, (begin + k + 6) as i64 + i64::from(i32::from_le_bytes([f[k + 2], f[k + 3], f[k + 4], f[k + 5]]))));
                break;
            }
            k += 1;
        }
        let Some((k, js_len, to)) = cold else { continue };
        let Ok(to) = usize::try_from(to) else { continue };
        if to < t0 || to + 24 > t1 {
            continue;
        }
        // `mov r64, imm64` in the cold block's first bytes: the id.
        let block = &image[to..to + 24];
        let Some(at) = (0..14).find(|&j| (block[j] == 0x48 || block[j] == 0x49) && (0xb8..=0xbf).contains(&block[j + 1])) else {
            continue;
        };
        let id = u64::from_le_bytes(block[at + 2..at + 10].try_into().unwrap_or_default());
        if !wanted.contains(&id) {
            continue;
        }
        let gap = &f[o + 4..k];
        let (taken, between) = match gap.len() {
            0 => (4 + js_len, None),
            3 if register_mov(gap) => (7 + js_len, Some([gap[0], gap[1], gap[2]])),
            _ => (0, None),
        };
        let one = Found { id, handler: begin, site: begin + o, taken, between, cold: to };
        match found.iter_mut().find(|(f, _)| f.id == id) {
            Some((_, times)) => *times += 1,
            None => found.push((one, 1)),
        }
    }
    found.into_iter().filter(|(_, times)| *times == 1).map(|(f, _)| f).collect()
}

/// `rel32` from the end of an instruction at `end` to `to`.
fn rel(end: usize, to: usize) -> Option<[u8; 4]> {
    Some(i32::try_from(to as i64 - end as i64).ok()?.to_le_bytes())
}

/// The stub at `stub` for the `cmp`/`js` at `site` (`taken` bytes, with the `mov` `between`
/// them if there is one) whose `js` goes to `cold`: every register a call may change is kept
/// (`rax`, `rcx`, `rdx`, `r8`-`r11`, `xmm0`-`xmm5`), the stack is aligned whatever it was,
/// `callback(rcx)` is called, then the `cmp`, the `mov`, the `js` and a jump back behind
/// them. The flags need no keeping: the `cmp` makes them again, and the `mov` leaves them.
fn stub(stub: usize, site: usize, taken: usize, between: Option<[u8; 3]>, cold: usize, callback: usize) -> Option<Vec<u8>> {
    let mut code = vec![
        0x50, 0x51, 0x52, 0x41, 0x50, 0x41, 0x51, 0x41, 0x52, 0x41, 0x53, // push rax, rcx, rdx, r8-r11
        0x55, // push rbp
        0x48, 0x89, 0xe5, // mov rbp, rsp
        0x48, 0x83, 0xe4, 0xf0, // and rsp, -16
        0x48, 0x81, 0xec, 0x80, 0x00, 0x00, 0x00, // sub rsp, 80h
    ];
    // movdqu [rsp+20h+10h*n], xmm<n>
    for n in 0..6u8 {
        code.extend([0xf3, 0x0f, 0x7f, 0x44 | n << 3, 0x24, 0x20 + 0x10 * n]);
    }
    code.extend([0x48, 0xb8]); // mov rax, callback
    code.extend((callback as u64).to_le_bytes());
    code.extend([0xff, 0xd0]); // call rax
    for n in 0..6u8 {
        code.extend([0xf3, 0x0f, 0x6f, 0x44 | n << 3, 0x24, 0x20 + 0x10 * n]);
    }
    code.extend([
        0x48, 0x89, 0xec, // mov rsp, rbp
        0x5d, // pop rbp
        0x41, 0x5b, 0x41, 0x5a, 0x41, 0x59, 0x41, 0x58, 0x5a, 0x59, 0x58, // pop r11-r8, rdx, rcx, rax
    ]);
    code.extend(CMP);
    if let Some(mov) = between {
        code.extend(mov);
    }
    code.extend([0x0f, 0x88]); // js cold
    let end = stub + code.len() + 4;
    code.extend(rel(end, cold)?);
    code.push(0xe9); // jmp back
    let end = stub + code.len() + 4;
    code.extend(rel(end, site + taken)?);
    Some(code)
}

/// Makes the native `found` of the image at `base` call `callback(context)` first.
///
/// # Safety
/// The image stays mapped and no thread runs its code yet; `found` is of [`scan`] over this
/// image; `callback` is an `extern "system" fn(*const u8)` that lives as long as the image
/// and does not unwind.
#[cfg(windows)]
pub unsafe fn apply(base: usize, found: Found, callback: usize) -> Patched {
    use crate::title_code::write_code;
    // The `cmp` (4), the `mov` (3) if any, the `js` (2 or 6): nothing else is written over.
    let gap = match found.between {
        Some(mov) if register_mov(&mov) => 3,
        Some(_) => return Patched::Failed("the native's check is not laid out as expected"),
        None => 0,
    };
    if found.taken != 4 + gap + 2 && found.taken != 4 + gap + 6 {
        return Patched::Failed("the native's check is not laid out as expected");
    }
    let site = base + found.site;
    let Some(stub_at) = crate::console_insn::near(site) else {
        return Patched::Failed("no room for code near the title's");
    };
    let (Some(code), Some(to_stub)) = (stub(stub_at, site, found.taken, found.between, base + found.cold, callback), rel(site + 5, stub_at)) else {
        return Patched::Failed("out of reach");
    };
    let mut jump = vec![0xe9];
    jump.extend(to_stub);
    jump.resize(found.taken, 0x90);
    // SAFETY: our own fresh code memory, which nothing runs yet; then the two or three whole
    // instructions the scan found there.
    unsafe {
        std::ptr::copy_nonoverlapping(code.as_ptr(), stub_at as *mut u8, code.len());
        if let Err(why) = write_code(site, &jump) {
            return Patched::Failed(why);
        }
    }
    Patched::Done
}

/// What the start made of it: the natives found (addresses, not offsets), and whether the
/// tick native calls ours (`Err`: why not).
pub struct State {
    pub natives: Vec<(u64, usize)>,
    pub tick: Result<(), &'static str>,
}

static STATE: OnceLock<State> = OnceLock::new();

/// `None`: cheats are off (`DARNER_CHEATS=0`) or the start has not come here yet.
pub fn state() -> Option<&'static State> {
    STATE.get()
}

/// The handler of the native `id`, if the image has it under that id.
pub fn handler(id: u64) -> Option<usize> {
    STATE.get()?.natives.iter().find(|(n, _)| *n == id).map(|(_, at)| *at)
}

/// Looks for the natives `wanted` and, unless `leave` says why not (ViceHook is loaded),
/// makes the native `tick` call `callback` first; says what was done.
///
/// # Safety
/// As [`apply`]; the image of `size` bytes at `base` is mapped whole.
#[cfg(windows)]
pub unsafe fn apply_asked(base: usize, size: usize, wanted: &[u64], tick: u64, callback: usize, leave: Option<&'static str>) {
    if !crate::queue_hook::asked() || STATE.get().is_some() {
        return;
    }
    if let Some(why) = leave {
        tracing::info!(why, "title natives: not looked for and nothing patched");
        let _ = STATE.set(State { natives: Vec::new(), tick: Err(why) });
        return;
    }
    // SAFETY: the mapped image, read only.
    let image = unsafe { std::slice::from_raw_parts(base as *const u8, size) };
    let found = scan(image, wanted);
    let natives: Vec<(u64, usize)> = found.iter().map(|f| (f.id, base + f.handler)).collect();
    let tick_bytes = found.iter().find(|f| f.id == tick).map(|f| (f.taken, f.between.is_some()));
    let tick = match found.iter().find(|f| f.id == tick) {
        None => Err("the game's code has no native of the id expected (another build?)"),
        // SAFETY: as the caller says; `f` is of this image's scan.
        Some(f) => match unsafe { apply(base, *f, callback) } {
            Patched::Done => Ok(()),
            Patched::Differs => Err("the game's code is not the one expected"),
            Patched::Failed(why) => Err(why),
        },
    };
    tracing::info!(
        found = natives.len(),
        wanted = wanted.len(),
        tick = ?tick,
        tick_bytes_taken_and_mov_between = ?tick_bytes,
        "title natives: found by the id each handler states (after ViceHook); the tick native calls ours first if `tick` is Ok (DARNER_CHEATS)"
    );
    let _ = STATE.set(State { natives, tick });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small image: headers, a `.text` with five handlers (`js` short and near, each with
    /// and without the `mov` between, and one with something else between) and a function
    /// that is none, and their table.
    fn image() -> Vec<u8> {
        let mut m = vec![0u8; 0x3000];
        m[..2].copy_from_slice(b"MZ");
        m[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        m[0x80..0x84].copy_from_slice(b"PE\0\0");
        m[0x86..0x88].copy_from_slice(&1u16.to_le_bytes()); // sections
        m[0x94..0x96].copy_from_slice(&240u16.to_le_bytes()); // optional header's length
        let optional = 0x98;
        m[optional..optional + 2].copy_from_slice(&0x20bu16.to_le_bytes());
        let directory = optional + 112 + 3 * 8;
        m[directory..directory + 4].copy_from_slice(&0x2000u32.to_le_bytes());
        m[directory + 4..directory + 8].copy_from_slice(&72u32.to_le_bytes());
        let section = optional + 240;
        m[section..section + 8].copy_from_slice(b".text\0\0\0");
        m[section + 8..section + 12].copy_from_slice(&0x1000u32.to_le_bytes());
        m[section + 12..section + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        // Handler one at 0x1000: push rbx ; cmp ; js +0x20 ; ... ; cold at 0x1027.
        m[0x1000] = 0x53;
        m[0x1001..0x1005].copy_from_slice(&CMP);
        m[0x1005..0x1007].copy_from_slice(&[0x78, 0x20]);
        m[0x1027..0x1029].copy_from_slice(&[0x48, 0xb8]);
        m[0x1029..0x1031].copy_from_slice(&0x1111_2222_3333_4444u64.to_le_bytes());
        // Handler two at 0x1100: cmp ; js near to 0x1180.
        m[0x1100..0x1104].copy_from_slice(&CMP);
        m[0x1104..0x1106].copy_from_slice(&[0x0f, 0x88]);
        m[0x1106..0x110a].copy_from_slice(&(0x1180i32 - 0x110a).to_le_bytes());
        m[0x1180..0x1182].copy_from_slice(&[0x49, 0xba]);
        m[0x1182..0x118a].copy_from_slice(&0x5555_6666_7777_8888u64.to_le_bytes());
        // A function without the check at 0x1200.
        m[0x1200] = 0xc3;
        // Handler three at 0x1300, the game's own layout (`PLAYER_PED_ID`'s first bytes):
        // push rsi ; push rdi ; push rbx ; sub rsp, 30h ; cmp ; mov rsi, rcx ; js +0x37.
        m[0x1300..0x1310].copy_from_slice(&[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x30, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xce, 0x78, 0x37]);
        m[0x1347..0x1349].copy_from_slice(&[0x48, 0xb8]);
        m[0x1349..0x1351].copy_from_slice(&0xaaaa_bbbb_cccc_ddddu64.to_le_bytes());
        // Handler four at 0x1400: cmp ; mov r14, rcx ; js near to 0x1480.
        m[0x1400..0x1404].copy_from_slice(&CMP);
        m[0x1404..0x1407].copy_from_slice(&[0x49, 0x89, 0xce]);
        m[0x1407..0x1409].copy_from_slice(&[0x0f, 0x88]);
        m[0x1409..0x140d].copy_from_slice(&(0x1480i32 - 0x140d).to_le_bytes());
        m[0x1480..0x1482].copy_from_slice(&[0x48, 0xb9]);
        m[0x1482..0x148a].copy_from_slice(&0x1234_5678_9abc_def0u64.to_le_bytes());
        // Handler five at 0x1500: cmp ; mov rsi, [rcx] (from memory, not a register) ; js.
        m[0x1500..0x1504].copy_from_slice(&CMP);
        m[0x1504..0x1507].copy_from_slice(&[0x48, 0x8b, 0x31]);
        m[0x1507..0x1509].copy_from_slice(&[0x78, 0x20]);
        m[0x1529..0x152b].copy_from_slice(&[0x48, 0xb8]);
        m[0x152b..0x1533].copy_from_slice(&0x0f0f_0f0f_0f0f_0f0fu64.to_le_bytes());
        let functions = [(0x1000u32, 0x1040u32), (0x1100, 0x11a0), (0x1200, 0x1220), (0x1300, 0x1360), (0x1400, 0x14a0), (0x1500, 0x1540)];
        for (i, (from, to)) in functions.into_iter().enumerate() {
            m[0x2000 + i * 12..0x2004 + i * 12].copy_from_slice(&from.to_le_bytes());
            m[0x2004 + i * 12..0x2008 + i * 12].copy_from_slice(&to.to_le_bytes());
        }
        m
    }

    #[test]
    fn natives_are_found_by_the_id_they_state() {
        let m = image();
        let found = scan(&m, &[0x1111_2222_3333_4444, 0x5555_6666_7777_8888, 0x9999]);
        assert_eq!(
            found,
            vec![
                Found { id: 0x1111_2222_3333_4444, handler: 0x1000, site: 0x1001, taken: 6, between: None, cold: 0x1027 },
                Found { id: 0x5555_6666_7777_8888, handler: 0x1100, site: 0x1100, taken: 10, between: None, cold: 0x1180 },
            ]
        );
        // One `mov r64, r64` between the two is taken along (the game's own layout); anything
        // else there leaves the native found but without a place for the call-in.
        assert_eq!(
            scan(&m, &[0xaaaa_bbbb_cccc_dddd, 0x1234_5678_9abc_def0, 0x0f0f_0f0f_0f0f_0f0f]),
            vec![
                Found { id: 0xaaaa_bbbb_cccc_dddd, handler: 0x1300, site: 0x1307, taken: 9, between: Some([0x48, 0x89, 0xce]), cold: 0x1347 },
                Found { id: 0x1234_5678_9abc_def0, handler: 0x1400, site: 0x1400, taken: 13, between: Some([0x49, 0x89, 0xce]), cold: 0x1480 },
                Found { id: 0x0f0f_0f0f_0f0f_0f0f, handler: 0x1500, site: 0x1500, taken: 0, between: None, cold: 0x1529 },
            ]
        );
        // Only what is asked for; an image that is none gives nothing.
        assert_eq!(scan(&m, &[0x9999]), Vec::new());
        assert_eq!(scan(&m[..0x100], &[0x1111_2222_3333_4444]), Vec::new());
        // An id two functions state is no one's.
        let mut twice = m.clone();
        twice[0x1182..0x118a].copy_from_slice(&0x1111_2222_3333_4444u64.to_le_bytes());
        assert_eq!(scan(&twice, &[0x1111_2222_3333_4444]), Vec::new());
    }

    #[test]
    fn only_a_register_to_register_mov_is_taken_along() {
        for yes in [[0x48, 0x89, 0xce], [0x49, 0x89, 0xce], [0x4c, 0x8b, 0xf1], [0x4d, 0x89, 0xc7], [0x48, 0x8b, 0xf1]] {
            assert!(register_mov(&yes), "{yes:02x?}");
        }
        // From or to memory, 32-bit, another instruction, another length.
        for no in [[0x48, 0x8b, 0x31], [0x48, 0x89, 0x0e], [0x40, 0x89, 0xce], [0x48, 0x01, 0xce], [0x48, 0x85, 0xc9], [0x90, 0x89, 0xce]] {
            assert!(!register_mov(&no), "{no:02x?}");
        }
        assert!(!register_mov(&[0x89, 0xce]));
    }

    #[test]
    fn the_stub_with_the_mov_makes_it_between_the_check_and_the_ways_on() {
        let code = stub(0x9000, 0x5007, 9, Some([0x48, 0x89, 0xce]), 0x5047, 0x1122_3344_5566_7788).unwrap();
        let n = code.len();
        assert_eq!(&code[n - 18..n - 14], &CMP);
        assert_eq!(&code[n - 14..n - 11], &[0x48, 0x89, 0xce]);
        assert_eq!(&code[n - 11..n - 9], &[0x0f, 0x88]);
        assert_eq!((0x9000 + n - 5) as i64 + i64::from(i32::from_le_bytes(code[n - 9..n - 5].try_into().unwrap())), 0x5047);
        assert_eq!(code[n - 5], 0xe9);
        assert_eq!((0x9000 + n) as i64 + i64::from(i32::from_le_bytes(code[n - 4..].try_into().unwrap())), 0x5010);
        // The same but for the three bytes.
        assert_eq!(n, stub(0x9000, 0x5007, 6, None, 0x5047, 0x1122_3344_5566_7788).unwrap().len() + 3);
    }

    #[test]
    fn the_stub_ends_with_the_check_and_both_ways_on() {
        let code = stub(0x9000, 0x5001, 6, None, 0x5027, 0x1122_3344_5566_7788).unwrap();
        let n = code.len();
        assert_eq!(&code[n - 15..n - 11], &CMP);
        assert_eq!(&code[n - 11..n - 9], &[0x0f, 0x88]);
        let js_end = 0x9000 + n - 5;
        assert_eq!(js_end as i64 + i64::from(i32::from_le_bytes(code[n - 9..n - 5].try_into().unwrap())), 0x5027);
        assert_eq!(code[n - 5], 0xe9);
        assert_eq!((0x9000 + n) as i64 + i64::from(i32::from_le_bytes(code[n - 4..].try_into().unwrap())), 0x5007);
        assert!(code.windows(8).any(|w| w == 0x1122_3344_5566_7788u64.to_le_bytes()));
    }

    /// The patched handler runs ours with its context, then itself as before, both ways of
    /// its `js`, with the registers it had.
    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn the_patched_handler_calls_ours_then_goes_on() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree};
        static SEEN: AtomicUsize = AtomicUsize::new(0);
        extern "system" fn ours(context: *const u8) {
            SEEN.store(context as usize, SeqCst);
        }
        let ours: extern "system" fn(*const u8) = ours;
        // cmp dword [rcx+10h], 0 ; js +6 ; lea eax, [rdx+1] ; ret ; (cold) lea eax, [rdx+2] ; ret
        let function = [0x83, 0x79, 0x10, 0x00, 0x78, 0x04, 0x8d, 0x42, 0x01, 0xc3, 0x8d, 0x42, 0x02, 0xc3];
        // SAFETY: fresh memory of our own, written and run inside it.
        unsafe {
            let image = VirtualAlloc(std::ptr::null(), 0x10000, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) as *mut u8;
            assert!(!image.is_null());
            std::ptr::copy_nonoverlapping(function.as_ptr(), image.add(0x100), function.len());
            let run: extern "system" fn(*const [u32; 6], u32) -> u32 = std::mem::transmute(image.add(0x100));
            let (plus, minus) = ([0u32, 0, 0, 0, 3, 0], [0u32, 0, 0, 0, -1i32 as u32, 0]);
            assert_eq!((run(&plus, 10), run(&minus, 10)), (11, 12));
            let found = Found { id: 1, handler: 0x100, site: 0x100, taken: 6, between: None, cold: 0x10a };
            assert_eq!(apply(image as usize, found, ours as usize), Patched::Done);
            assert_eq!(run(&plus, 10), 11);
            assert_eq!(SEEN.load(SeqCst), &plus as *const _ as usize);
            assert_eq!(run(&minus, 20), 22);
            assert_eq!(SEEN.load(SeqCst), &minus as *const _ as usize);
            VirtualFree(image.cast(), 0, MEM_RELEASE);
        }
    }

    /// The same with the game's own layout, `PLAYER_PED_ID`'s first bytes: the `mov rsi, rcx`
    /// between the `cmp` and the `js` is made by the stub, so both ways on find the context
    /// in `rsi`, and what a call of ours may change (`rdx`, `r8`, `r9`) is as it was.
    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn the_patched_handler_of_the_games_layout_goes_on_with_its_registers() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree};
        static SEEN: AtomicUsize = AtomicUsize::new(0);
        static TIMES: AtomicUsize = AtomicUsize::new(0);
        extern "system" fn ours(context: *const u8) {
            SEEN.store(context as usize, SeqCst);
            TIMES.fetch_add(1, SeqCst);
        }
        let ours: extern "system" fn(*const u8) = ours;
        #[rustfmt::skip]
        let function = [
            0x56, 0x57, 0x53, // push rsi ; push rdi ; push rbx
            0x48, 0x83, 0xec, 0x30, // sub rsp, 30h
            0x83, 0x79, 0x10, 0x00, // cmp dword [rcx+10h], 0
            0x48, 0x89, 0xce, // mov rsi, rcx
            0x78, 0x0d, // js cold
            0x8b, 0x46, 0x14, // mov eax, [rsi+14h]
            0x01, 0xd0, // add eax, edx
            0x44, 0x01, 0xc0, // add eax, r8d
            0x44, 0x01, 0xc8, // add eax, r9d
            0xeb, 0x0a, // jmp out
            0x8b, 0x46, 0x14, // cold: mov eax, [rsi+14h]
            0x29, 0xd0, // sub eax, edx
            0x05, 0xe8, 0x03, 0x00, 0x00, // add eax, 1000
            0x48, 0x83, 0xc4, 0x30, // out: add rsp, 30h
            0x5b, 0x5f, 0x5e, 0xc3, // pop rbx ; pop rdi ; pop rsi ; ret
        ];
        // SAFETY: fresh memory of our own, written and run inside it.
        unsafe {
            let image = VirtualAlloc(std::ptr::null(), 0x10000, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) as *mut u8;
            assert!(!image.is_null());
            std::ptr::copy_nonoverlapping(function.as_ptr(), image.add(0x100), function.len());
            let run: extern "system" fn(*const [u32; 6], u32, u32, u32) -> u32 = std::mem::transmute(image.add(0x100));
            // [.., argc at +10h, a value at +14h]
            let (plus, minus) = ([0u32, 0, 0, 0, 3, 100], [0u32, 0, 0, 0, -1i32 as u32, 100]);
            assert_eq!((run(&plus, 1, 20, 300), run(&minus, 1, 20, 300)), (421, 1099));
            let found = Found { id: 1, handler: 0x100, site: 0x107, taken: 9, between: Some([0x48, 0x89, 0xce]), cold: 0x11d };
            assert_eq!(apply(image as usize, found, ours as usize), Patched::Done);
            // A jump and four bytes of nothing where the three instructions were.
            let now = std::slice::from_raw_parts(image.add(0x107), 9);
            assert_eq!((now[0], &now[5..]), (0xe9, &[0x90u8; 4][..]));
            assert_eq!(run(&plus, 1, 20, 300), 421);
            assert_eq!(SEEN.load(SeqCst), &plus as *const _ as usize);
            assert_eq!(run(&minus, 2, 20, 300), 1098);
            assert_eq!(SEEN.load(SeqCst), &minus as *const _ as usize);
            assert_eq!(TIMES.load(SeqCst), 2);
            // Something that is no such `mov` is not written over.
            let other = Found { id: 1, handler: 0x100, site: 0x107, taken: 9, between: Some([0x48, 0x8b, 0x31]), cold: 0x11d };
            assert_eq!(apply(image as usize, other, ours as usize), Patched::Failed("the native's check is not laid out as expected"));
            VirtualFree(image.cast(), 0, MEM_RELEASE);
        }
    }
}
