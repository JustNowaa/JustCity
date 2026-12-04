//! JustCity: the window a double click on the program opens before the game.
//!
//! On the left the main picture settings of the F1 menu, saved into the same file
//! (`justcity-settings.txt`) as they are changed. On the right a rough guess of the frame
//! rate for those settings on this PC ([`crate::estimate`]) and how far the game is
//! prepared (shaders translated, pipelines compiled), with a button that prepares it. Play
//! on a game that is not prepared asks first: it stutters until its pipelines are made.
//!
//! Drawn by hand with GDI like the preload's window ([`crate::preload_ui`]), whose colours
//! and drawing helpers it uses: a sunset over a skyline at the top, the project's pink and
//! orange below.

use crate::estimate::{Estimate, Pc, estimate};
use crate::play::Prepared;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// What the player chose.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Choice {
    Play,
    /// Compile first (`all`: every known pipeline; else only the used ones), then play.
    Compile { all: bool },
    Quit,
}

struct Row {
    var: &'static str,
    label: &'static str,
    /// The value saved, and how the window names it.
    values: &'static [(&'static str, &'static str)],
}

const CONSOLE: &str = "DARNER_MENU_CONSOLE";
const RES: &str = "DARNER_MENU_RES";
const S_RES: &str = "DARNER_MENU_S_RES";
const DLSS: &str = "DARNER_MENU_DLSS";
const PRESET: &str = "DARNER_MENU_PRESET";

/// The rows, with the values the F1 menu has for them (`darner-gpu`, `host/menu.rs`).
const ROWS: &[Row] = &[
    Row { var: CONSOLE, label: "Grafik profili", values: &[("series-s", "Hızlı (Series S)"), ("series-x", "Kaliteli (Series X)")] },
    Row {
        var: S_RES,
        label: "Sahne çözünürlüğü (Hızlı)",
        values: &[("720", "1280x720"), ("626", "1113x626"), ("540", "960x540"), ("360", "640x360 (kollar titrer)")],
    },
    Row {
        var: RES,
        label: "Çözünürlük (Kaliteli)",
        values: &[("1440", "2560x1440"), ("1080to1440", "1920x1080 → 2560x1440"), ("4k", "3840x2160")],
    },
    Row {
        var: DLSS,
        label: "DLSS",
        values: &[
            ("quality", "Kalite"),
            ("balanced", "Dengeli"),
            ("performance", "Performans"),
            ("ultraperformance", "Ultra performans"),
            ("dlaa", "DLAA (yerel)"),
            ("off", "Kapalı"),
        ],
    },
    Row {
        var: "DARNER_TEXTURE_QUALITY",
        label: "Doku kalitesi",
        values: &[("", "Tam"), ("high", "Yüksek"), ("medium", "Orta"), ("half", "Yarım"), ("low", "Düşük (en az bellek)")],
    },
    Row {
        var: "DARNER_MENU_FRAMEGEN",
        label: "Frame generation",
        values: &[("0", "Kapalı"), ("2", "2x"), ("3", "3x"), ("4", "4x"), ("5", "5x"), ("6", "6x")],
    },
    Row {
        var: "DARNER_MENU_FG_TYPE",
        label: "Frame generation türü",
        values: &[("auto", "Otomatik"), ("dlss", "DLSS"), ("fsr", "FSR 3 (eski kartlar)"), ("fsr4", "FSR 4 (deneysel)")],
    },
    Row {
        var: "DARNER_MENU_FPS",
        label: "FPS sınırı",
        values: &[("1000", "Sınırsız"), ("120", "120"), ("60", "60"), ("30", "30")],
    },
];

struct State {
    file: PathBuf,
    /// The settings a start would read: the built-in ones, then the file's lines, then what
    /// was changed here.
    menu: Vec<(String, String)>,
    /// The title's pipeline book is there: there are pipelines to compile.
    book: bool,
    prepared: Prepared,
    /// Play asks first.
    warn: bool,
    pc: Pc,
    /// The last save failed: said in the window.
    failed: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// 0: nothing chosen; 1: play; 2: quit; 3: the quick compile; 4: compile all.
static CHOICE: AtomicU8 = AtomicU8::new(0);
/// What is under the pointer: 0 nothing, 1 to 4 the buttons ([`CHOICE`]), 5 to 7 the
/// question's (prepare, play anyway, back), `10 + 2 * row` the row's "previous", one more
/// its "next".
static HOVER: AtomicU8 = AtomicU8::new(0);
/// The question before playing unprepared is up.
static ASKING: AtomicBool = AtomicBool::new(false);

fn saved<'a>(menu: &'a [(String, String)], var: &str) -> &'a str {
    menu.iter().rev().find(|(k, _)| k == var).map_or("", |(_, v)| v.as_str())
}

/// The lines to save when `var` becomes `value`, given the settings so far: the row itself,
/// the preset no longer one of the menu's, and the Series S scene size and the DLSS mode
/// kept matched as the F1 menu keeps them (with DLSS on, the size is its mode).
fn changes(menu: &[(String, String)], var: &str, value: &str) -> Vec<(String, String)> {
    let mut out = vec![(var.to_owned(), value.to_owned()), (PRESET.to_owned(), "custom".to_owned())];
    let pairs = crate::play::S_SIZES;
    if var == S_RES && saved(menu, DLSS) != "off" {
        if let Some((_, mode)) = pairs.iter().find(|(h, _)| *h == value) {
            out.push((DLSS.to_owned(), (*mode).to_owned()));
        }
    } else if var == DLSS {
        let size = pairs.iter().find(|(_, m)| *m == value).map(|(h, _)| *h).or((value == "dlaa").then_some("720"));
        if let Some(size) = size {
            out.push((S_RES.to_owned(), size.to_owned()));
        }
    }
    out
}

/// The value `steps` after (or before) the saved one in the row; the first for a saved value
/// the row does not have.
fn stepped(row: &Row, now: &str, steps: isize) -> &'static str {
    let n = row.values.len() as isize;
    let at = row.values.iter().position(|(v, _)| *v == now).map_or(0, |i| (i as isize + steps).rem_euclid(n));
    row.values[at as usize].0
}

fn step(row: usize, steps: isize) {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(state) = state.as_mut() else { return };
    let row = &ROWS[row];
    let value = stepped(row, saved(&state.menu, row.var), steps);
    let lines = changes(&state.menu, row.var, value);
    let pairs: Vec<(&str, &str)> = lines.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    state.failed = crate::play::save_menu(&state.file, &pairs).is_err();
    state.menu.extend(lines);
}

/// "18-23" for a range, "18" when it is one number.
fn range((from, to): (u32, u32)) -> String {
    if from == to { from.to_string() } else { format!("{from}–{to}") }
}

/// A card's or a processor's name without the maker's words around it.
fn short_name(name: &str) -> String {
    let mut out = name.to_owned();
    for word in ["NVIDIA ", "GeForce ", "(R)", "(TM)", "(tm)", " CPU", "Intel Core ", "AMD ", " Processor", "13th Gen ", "12th Gen ", "11th Gen ", "14th Gen "] {
        out = out.replace(word, "");
    }
    let out = out.split(" @").next().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
    if out.is_empty() { crate::lang::l("bilinmiyor").to_owned() } else { out }
}

/// What the window says of the guess: the big number, and the line under it.
fn guess_lines(e: &Estimate) -> (String, String) {
    let big = format!("{} FPS", range(e.rendered));
    let under = match e.shown {
        Some(shown) if crate::lang::turkish() => format!("Frame generation ile ekranda: {}", range(shown)),
        Some(shown) => format!("On screen with frame generation: {}", range(shown)),
        None => "Frame generation kapalı".to_owned(),
    };
    (big, under)
}

/// The state's name, its colour (0 good, 1 middling, 2 bad) and the line under it.
fn prepared_lines(prepared: Prepared, warn: bool, book: bool) -> (&'static str, u8, &'static str) {
    match prepared {
        Prepared::Yes => ("HAZIR", 0, "Oyun akıcı açılır. Tekrar hazırlamana gerek yok."),
        Prepared::Partly if warn => ("KISMEN HAZIR", 1, "Oyun bir kere açıldı: artık tam hazırlık yapılabilir. Hazırla'ya bas."),
        Prepared::Partly if !book => ("KISMEN HAZIR", 1, "İlk hazırlık tamam. Oyunu bir kere açıp kapat, sonra tekrar Hazırla'ya bas."),
        Prepared::Partly => ("KISMEN HAZIR", 1, "Hızlı hazırlık yapıldı. Tam hazırlık takılmayı en aza indirir."),
        Prepared::No => ("HAZIR DEĞİL", 2, "Hazırlamadan oynarsan oyun sık sık takılır. Bir kere yapılır, uzun sürebilir."),
    }
}

/// The card, the processor and the memory of this PC, as far as they can be asked for.
mod pc {
    use super::Pc;
    use crate::preload_ui::window::wide;
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_ANY, RRF_RT_REG_SZ, RegGetValueW};
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    fn text(key: &str, value: &str) -> Option<String> {
        let (key, value) = (wide(key), wide(value));
        let mut buffer = [0u16; 256];
        let mut bytes = size_of_val(&buffer) as u32;
        // SAFETY: a buffer of the size the call is told.
        let answer = unsafe {
            RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buffer.as_mut_ptr().cast(), &mut bytes)
        };
        if answer != 0 {
            return None;
        }
        let len = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
        Some(String::from_utf16_lossy(&buffer[..len]).trim().to_owned())
    }

    fn number(key: &str, value: &str) -> Option<u64> {
        let (key, value) = (wide(key), wide(value));
        let mut buffer = [0u8; 8];
        let mut bytes = 8u32;
        // SAFETY: a buffer of the size the call is told.
        let answer = unsafe {
            RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_ANY, std::ptr::null_mut(), buffer.as_mut_ptr().cast(), &mut bytes)
        };
        (answer == 0).then(|| u64::from_le_bytes(buffer))
    }

    pub(super) fn find() -> Pc {
        // The display adapters Windows knows: the one with the most memory of its own is the game's.
        let mut best: Option<(u64, String)> = None;
        for i in 0..16 {
            let key = format!(r"SYSTEM\CurrentControlSet\Control\Class\{{4d36e968-e325-11ce-bfc1-08002be10318}}\{i:04}");
            let Some(name) = text(&key, "DriverDesc") else { continue };
            let memory = number(&key, "HardwareInformation.qwMemorySize").unwrap_or(0);
            if best.as_ref().is_none_or(|(most, _)| memory > *most) {
                best = Some((memory, name));
            }
        }
        let (memory, gpu) = best.unwrap_or_default();
        let cpu = text(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "ProcessorNameString").unwrap_or_default();
        // SAFETY: a structure of the size it says.
        let ram = unsafe {
            let mut status: MEMORYSTATUSEX = std::mem::zeroed();
            status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
            if GlobalMemoryStatusEx(&mut status) != 0 { status.ullTotalPhys } else { 0 }
        };
        Pc { gpu, vram_mb: memory >> 20, cpu, ram_gb: (ram + (1 << 29)) >> 30 }
    }
}

/// The TR/EN switch: the other language, saved as `DARNER_LANG` for this window, the preload's
/// and the F1 menu.
fn switch_language() {
    let code = if crate::lang::turkish() { "en" } else { "tr" };
    crate::lang::set(code);
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(state) = state.as_mut() else { return };
    state.failed = crate::play::save_menu(&state.file, &[("DARNER_LANG", code)]).is_err();
    state.menu.push(("DARNER_LANG".to_owned(), code.to_owned()));
}

/// Shows the launcher and returns the choice. Play when it cannot be shown.
pub(crate) fn run() -> Choice {
    let Some(start) = crate::play::launcher_start() else { return Choice::Play };
    crate::lang::set(saved(&start.menu, "DARNER_LANG"));
    *STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(State {
        file: start.file,
        menu: start.menu,
        book: start.book,
        prepared: start.prepared,
        warn: start.warn,
        pc: pc::find(),
        failed: false,
    });
    CHOICE.store(0, Ordering::Relaxed);
    HOVER.store(0, Ordering::Relaxed);
    ASKING.store(false, Ordering::Relaxed);
    if !window::show() {
        return Choice::Play;
    }
    match CHOICE.load(Ordering::Relaxed) {
        1 => Choice::Play,
        3 => Choice::Compile { all: false },
        4 => Choice::Compile { all: true },
        _ => Choice::Quit,
    }
}

mod window {
    use super::{
        ASKING, CHOICE, CONSOLE, HOVER, Ordering, Prepared, RES, ROWS, S_RES, STATE, State, estimate, guess_lines, prepared_lines,
        saved, short_name, step, switch_language,
    };
    use crate::preload_ui::window::{
        BACK, DIM, DT_CENTER, DT_LEFT, DT_NOPREFIX, DT_VCENTER, EDGE, GREEN, GREEN_HOT, INK, SOFT, TRACK, VK_RETURN, WHITE, fill,
        rect, rgb, scaled, text, wide,
    };
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen, CreateSolidBrush, DeleteDC,
        DeleteObject, DrawTextW, EndPaint, HDC, InvalidateRect, PAINTSTRUCT, PS_SOLID, RoundRect, SRCCOPY, SelectObject,
        SetBkMode, SetTextColor,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AdjustWindowRect, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
        GetClientRect, GetMessageW, GetSystemMetrics, IDC_ARROW, LoadCursorW, LoadIconW, MSG, PostQuitMessage, RegisterClassExW,
        SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, SetForegroundWindow, ShowWindow, TranslateMessage, WM_CLOSE, WM_DESTROY,
        WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WNDCLASSEXW, WS_CAPTION, WS_MINIMIZEBOX, WS_SYSMENU,
    };

    const VK_ESCAPE: usize = 0x1B;
    const DT_WORDBREAK: u32 = 0x10;
    /// The client area at 96 dots an inch.
    const SIZE: (i32, i32) = (860, 612);
    const HEADER: i32 = 150;
    const LEFT: i32 = 28;
    const RIGHT: i32 = SIZE.0 - 28;
    const ROW_TOP: i32 = 196;
    const ROW_STEP: i32 = 38;
    const ROW_HEIGHT: i32 = 32;
    const VALUE: (i32, i32) = (244, 512);
    /// The right column: the guess and the preparing.
    const SIDE: i32 = 536;
    const GUESS: [i32; 4] = [SIDE, 166, RIGHT, 356];
    const READY: [i32; 4] = [SIDE, 368, RIGHT, 530];
    /// The question, over the middle of the window.
    const ASK: [i32; 4] = [150, 166, 710, 474];

    const PINK: u32 = GREEN;
    const ORANGE: u32 = GREEN_HOT;
    const MINT: u32 = rgb(96, 230, 170);
    const AMBER: u32 = rgb(255, 196, 84);
    const CARD: u32 = rgb(32, 16, 54);
    const PANEL: u32 = rgb(40, 16, 62);

    /// The buttons by their number in `HOVER`, where they are and what they say: play,
    /// quit, the quick compile, compile all.
    const BUTTONS: [(u8, [i32; 4], &str); 4] = [
        (1, [RIGHT - 190, 550, RIGHT, 592], "OYNA"),
        (2, [LEFT, 550, LEFT + 96, 592], "Çık"),
        (3, [RIGHT - 16 - 112, READY[3] - 50, RIGHT - 16, READY[3] - 16], "Hızlı hazırla"),
        (4, [SIDE + 16, READY[3] - 50, RIGHT - 16 - 112 - 10, READY[3] - 16], "Hazırla (önerilen)"),
    ];
    /// The TR/EN switch, in the sky. 8 in `HOVER`.
    const LANGUAGE: [i32; 4] = [RIGHT - 78, 10, RIGHT, 36];
    /// The question's: prepare, back.
    const ANSWERS: [(u8, [i32; 4], &str); 2] = [
        (5, [ASK[0] + 28, ASK[3] - 66, ASK[0] + 300, ASK[3] - 24], "Hazırla ve oyna"),
        (7, [ASK[2] - 28 - 130, ASK[3] - 66, ASK[2] - 28, ASK[3] - 24], "Vazgeç"),
    ];

    /// The value box of a row.
    fn value_box(row: usize) -> [i32; 4] {
        let top = ROW_TOP + ROW_STEP * row as i32;
        [VALUE.0, top, VALUE.1, top + ROW_HEIGHT]
    }

    /// What is at a point of the client area (pixels), as `HOVER` numbers it.
    fn thing_at(x: i32, y: i32) -> u8 {
        let inside = |r: RECT| x >= r.left && x < r.right && y >= r.top && y < r.bottom;
        if ASKING.load(Ordering::Relaxed) {
            return ANSWERS.iter().find(|(_, at, _)| inside(rect(*at))).map_or(0, |(id, _, _)| *id);
        }
        if let Some((id, _, _)) = BUTTONS.iter().find(|(_, at, _)| inside(rect(*at))) {
            return *id;
        }
        if inside(rect(LANGUAGE)) {
            return 8;
        }
        for row in 0..ROWS.len() {
            let r = rect(value_box(row));
            if inside(r) {
                return 10 + 2 * row as u8 + u8::from(x >= (r.left + r.right) / 2);
            }
        }
        0
    }

    /// The colour `t` of the way (0 to 1) from `a` to `b`, each red, green, blue.
    fn mix(a: (u32, u32, u32), b: (u32, u32, u32), t: f32) -> u32 {
        let part = |a: u32, b: u32| (a as f32 + (b as f32 - a as f32) * t.clamp(0.0, 1.0)).round() as u32;
        rgb(part(a.0, b.0), part(a.1, b.1), part(a.2, b.2))
    }

    /// A box with round corners.
    ///
    /// # Safety
    /// `dc` is a device context to draw into.
    unsafe fn round(dc: HDC, at: [i32; 4], radius: i32, inside: u32, edge: u32) {
        unsafe {
            let brush = CreateSolidBrush(inside);
            let pen = CreatePen(PS_SOLID, scaled(1), edge);
            let (old_brush, old_pen) = (SelectObject(dc, brush), SelectObject(dc, pen));
            let r = rect(at);
            RoundRect(dc, r.left, r.top, r.right, r.bottom, scaled(radius), scaled(radius));
            SelectObject(dc, old_brush);
            SelectObject(dc, old_pen);
            DeleteObject(brush);
            DeleteObject(pen);
        }
    }

    /// Text over several lines, broken at words.
    ///
    /// # Safety
    /// `dc` is a device context to draw into.
    unsafe fn para(dc: HDC, what: &str, at: [i32; 4], size: i32, colour: u32) {
        unsafe {
            let face = wide("Segoe UI");
            let font = CreateFontW(-scaled(size), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr());
            let old = SelectObject(dc, font);
            SetTextColor(dc, colour);
            let mut r = rect(at);
            let w = wide(crate::lang::l(what));
            DrawTextW(dc, w.as_ptr(), -1, &mut r, DT_WORDBREAK | DT_NOPREFIX);
            SelectObject(dc, old);
            DeleteObject(font);
        }
    }

    /// A button: filled (`strong`) or an outline.
    ///
    /// # Safety
    /// `dc` is a device context to draw into.
    unsafe fn button(dc: HDC, at: [i32; 4], label: &str, strong: bool, hot: bool, size: i32) {
        unsafe {
            if strong {
                let colour = if hot { ORANGE } else { PINK };
                round(dc, at, 12, colour, colour);
                text(dc, label, at, size, 700, INK, DT_CENTER | DT_VCENTER);
            } else {
                round(dc, at, 12, if hot { TRACK } else { CARD }, if hot { PINK } else { EDGE });
                text(dc, label, at, size, 600, if hot { WHITE } else { SOFT }, DT_CENTER | DT_VCENTER);
            }
        }
    }

    /// The top of the window: an evening sky, the sun going down in stripes, a skyline.
    ///
    /// # Safety
    /// `dc` is a device context `width` pixels wide.
    unsafe fn header(dc: HDC, width: i32) {
        const SKY: [(u32, u32, u32); 4] = [(46, 14, 86), (150, 34, 138), (240, 78, 140), (255, 164, 84)];
        /// The buildings from the left: width and height, repeated.
        const BLOCKS: [(i32, i32); 14] =
            [(34, 18), (22, 30), (40, 12), (18, 34), (30, 22), (26, 8), (20, 28), (44, 16), (16, 32), (36, 10), (24, 24), (30, 14), (18, 30), (38, 20)];
        let height = scaled(HEADER);
        unsafe {
            for y in 0..height {
                let t = y as f32 / height as f32 * 3.0;
                let i = (t as usize).min(2);
                fill(dc, &RECT { left: 0, top: y, right: width, bottom: y + 1 }, mix(SKY[i], SKY[i + 1], t - i as f32));
            }
            let (cx, cy, r) = (scaled(SIZE.0 - 170), scaled(HEADER - 34), scaled(82));
            for y in (cy - r)..height.min(cy + r) {
                let below = y - (cy - r / 3);
                // Gaps that widen towards the horizon.
                if below > 0 && below % scaled(13) < scaled(2) + below * scaled(7) / r.max(1) {
                    continue;
                }
                let dy = (y - cy) as f32;
                let half = ((r * r) as f32 - dy * dy).max(0.0).sqrt() as i32;
                let colour = mix((255, 238, 140), (255, 92, 150), (y - (cy - r)) as f32 / (2 * r) as f32);
                fill(dc, &RECT { left: cx - half, top: y, right: cx + half, bottom: y + 1 }, colour);
            }
            let (mut x, mut i) = (0, 0);
            while x < width {
                let (w, h) = BLOCKS[i % BLOCKS.len()];
                fill(dc, &RECT { left: x, top: height - scaled(h), right: x + scaled(w), bottom: height }, BACK);
                x += scaled(w);
                i += 1;
            }
            text(dc, "JustCity", [LEFT + 2, 30, RIGHT, 92], 50, 800, rgb(96, 16, 96), DT_LEFT);
            text(dc, "JustCity", [LEFT, 28, RIGHT, 90], 50, 800, WHITE, DT_LEFT);
            text(dc, "Darner motoru üzerine geliştirilmiştir", [LEFT + 2, 90, RIGHT, 110], 13, 600, rgb(255, 226, 238), DT_LEFT);
        }
    }

    /// # Safety
    /// `dc` is a device context to draw into.
    unsafe fn guess(dc: HDC, state: &State) {
        let e = estimate(&state.pc, |name| saved(&state.menu, name));
        let (big, under) = guess_lines(&e);
        let (x, y, right) = (GUESS[0] + 16, GUESS[1], GUESS[2] - 16);
        unsafe {
            round(dc, GUESS, 14, CARD, EDGE);
            text(dc, "TAHMİNİ FPS", [x, y + 12, right, y + 30], 12, 700, PINK, DT_LEFT);
            text(dc, "kalabalık yer – sakin yer", [x, y + 12, right, y + 30], 12, 400, DIM, 0x2);
            text(dc, &big, [x, y + 32, right, y + 86], 42, 800, ORANGE, DT_LEFT);
            text(dc, &under, [x, y + 88, right, y + 108], 13, 400, if e.shown.is_some() { WHITE } else { DIM }, DT_LEFT);
            let limit = if e.cpu_bound { "Hızı işlemci sınırlıyor" } else { "Hızı ekran kartı sınırlıyor" };
            text(dc, limit, [x, y + 108, right, y + 128], 13, 400, SOFT, DT_LEFT);
            text(dc, "kabaca tahmin", [x, y + 108, right, y + 128], 12, 400, DIM, 0x2);
            if e.short_of_memory {
                text(dc, "Ekran kartı belleği az gelebilir: doku kalitesini düşür", [x, y + 128, right, y + 146], 12, 400, AMBER, DT_LEFT);
            }
            let memory = if state.pc.vram_mb == 0 { String::new() } else { format!("  ·  {} GB", (state.pc.vram_mb + 512) / 1024) };
            text(dc, &format!("{}{memory}", short_name(&state.pc.gpu)), [x, y + 150, right, y + 168], 12, 400, DIM, DT_LEFT);
            text(dc, &format!("{}  ·  {} GB RAM", short_name(&state.pc.cpu), state.pc.ram_gb), [x, y + 166, right, y + 184], 12, 400, DIM, DT_LEFT);
        }
    }

    /// # Safety
    /// `dc` is a device context to draw into.
    unsafe fn ready(dc: HDC, state: &State, hover: u8) {
        let (name, colour, line) = prepared_lines(state.prepared, state.warn, state.book);
        let colour = [MINT, AMBER, PINK][usize::from(colour)];
        let (x, y, right) = (READY[0] + 16, READY[1], READY[2] - 16);
        unsafe {
            round(dc, READY, 14, CARD, EDGE);
            text(dc, "OYUN HAZIRLIĞI", [x, y + 12, right, y + 30], 12, 700, PINK, DT_LEFT);
            round(dc, [x, y + 41, x + 12, y + 53], 12, colour, colour);
            text(dc, name, [x + 20, y + 34, right, y + 60], 18, 800, colour, DT_LEFT | DT_VCENTER);
            para(dc, line, [x, y + 64, right, y + 104], 12, SOFT);
            for (id, at, label) in BUTTONS.iter().filter(|(id, _, _)| *id >= 3) {
                button(dc, *at, label, *id == 4 && state.prepared != Prepared::Yes, hover == *id, 13);
            }
        }
    }

    /// The question before playing unprepared.
    ///
    /// # Safety
    /// `dc` is a device context to draw into.
    unsafe fn ask(dc: HDC, state: &State, hover: u8) {
        // Not prepared, the game does not start from here: what to do is said, and one button does it.
        let t = crate::lang::t;
        let why = if state.prepared == Prepared::No {
            t(
                "Hazırlamadan girersen görüntü gelmez ya da oyun sürekli takılır. Bu yüzden oyun önce hazırlanır:",
                "Unprepared, the game shows no picture or stutters all the time. So it is prepared first:",
            )
        } else {
            t(
                "Oyun bu bilgisayarda bir kere açıldı; artık tam hazırlık yapılabilir. Yapılmazsa oyun takılır:",
                "The game has run once on this PC; it can be prepared in full now. Without it the game stutters:",
            )
        };
        let steps = t(
            "1.  Aşağıdaki \"Hazırla ve oyna\" butonuna bas.\n\
             2.  Açılan pencerede çubuk dolana kadar bekle. Bir kere yapılır, uzun sürebilir; bilgisayarı kapatma.\n\
             3.  Bitince oyun kendiliğinden açılır. Sonraki açılışlarda OYNA doğrudan başlatır.",
            "1.  Press \"Prepare and play\" below.\n\
             2.  Wait until the bar in the window that opens is full. It is done once and can take long; leave the PC on.\n\
             3.  The game starts by itself when it is done. After that PLAY starts it at once.",
        );
        unsafe {
            round(dc, [ASK[0] - 3, ASK[1] - 3, ASK[2] + 3, ASK[3] + 3], 20, BACK, BACK);
            round(dc, ASK, 18, PANEL, PINK);
            text(dc, "Önce oyunu hazırlaman gerekiyor", [ASK[0] + 28, ASK[1] + 24, ASK[2] - 28, ASK[1] + 58], 24, 800, WHITE, DT_LEFT);
            para(dc, why, [ASK[0] + 28, ASK[1] + 70, ASK[2] - 28, ASK[1] + 116], 15, SOFT);
            para(dc, steps, [ASK[0] + 28, ASK[1] + 122, ASK[2] - 28, ASK[3] - 76], 15, WHITE);
            for (id, at, label) in ANSWERS {
                button(dc, at, label, id == 5, hover == id, 15);
            }
        }
    }

    /// # Safety
    /// `dc` is a device context the size of the client area.
    unsafe fn paint(dc: HDC, client: &RECT) {
        let hover = HOVER.load(Ordering::Relaxed);
        let asking = ASKING.load(Ordering::Relaxed);
        let state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(state) = state.as_ref() else { return };
        let series_s = saved(&state.menu, CONSOLE) != "series-x";
        unsafe {
            fill(dc, client, BACK);
            SetBkMode(dc, 1);
            header(dc, client.right);
            text(dc, "GRAFİK AYARLARI", [LEFT, 166, VALUE.1, 186], 12, 700, PINK, DT_LEFT);
            for (i, row) in ROWS.iter().enumerate() {
                // The size of the profile that is not chosen changes nothing: dimmed.
                let unused = (row.var == S_RES && !series_s) || (row.var == RES && series_s);
                let at = value_box(i);
                text(dc, row.label, [LEFT, at[1], VALUE.0 - 8, at[3]], 14, 400, if unused { DIM } else { SOFT }, DT_LEFT | DT_VCENTER);
                let over = (!asking && hover >= 10 && usize::from(hover - 10) / 2 == i).then_some((hover - 10) % 2);
                round(dc, at, 12, if over.is_some() { TRACK } else { CARD }, if over.is_some() { PINK } else { EDGE });
                let now = saved(&state.menu, row.var);
                let shown = row.values.iter().find(|(v, _)| *v == now).map_or(now, |(_, s)| *s);
                text(dc, shown, at, 14, 600, if unused { DIM } else { WHITE }, DT_CENTER | DT_VCENTER);
                let arrow = |side: u8| if over == Some(side) { ORANGE } else { DIM };
                text(dc, "‹", [at[0] + 2, at[1], at[0] + 32, at[3] - 3], 20, 700, arrow(0), DT_CENTER | DT_VCENTER);
                text(dc, "›", [at[2] - 32, at[1], at[2] - 2, at[3] - 3], 20, 700, arrow(1), DT_CENTER | DT_VCENTER);
            }
            let under = ROW_TOP + ROW_STEP * ROWS.len() as i32 + 2;
            if state.failed {
                text(dc, "Ayar kaydedilemedi: ayar dosyasına yazılamıyor.", [LEFT, under, VALUE.1, under + 20], 12, 400, AMBER, DT_LEFT);
            } else {
                text(dc, "Değişiklikler anında kaydedilir. Daha fazla ayar: oyunda F1.", [LEFT, under, VALUE.1, under + 20], 12, 400, DIM, DT_LEFT);
            }
            // The language switch: the one in use is bright.
            let turkish = crate::lang::turkish();
            round(dc, LANGUAGE, 12, PANEL, if !asking && hover == 8 { PINK } else { EDGE });
            let middle = (LANGUAGE[0] + LANGUAGE[2]) / 2;
            text(dc, "TR", [LANGUAGE[0], LANGUAGE[1], middle, LANGUAGE[3]], 13, 700, if turkish { WHITE } else { DIM }, DT_CENTER | DT_VCENTER);
            text(dc, "EN", [middle, LANGUAGE[1], LANGUAGE[2], LANGUAGE[3]], 13, 700, if turkish { DIM } else { WHITE }, DT_CENTER | DT_VCENTER);
            guess(dc, state);
            ready(dc, state, if asking { 0 } else { hover });
            for (id, at, label) in BUTTONS.iter().filter(|(id, _, _)| *id < 3) {
                button(dc, *at, label, *id == 1, !asking && hover == *id, if *id == 1 { 18 } else { 14 });
            }
            if asking {
                ask(dc, state, hover);
            }
        }
    }

    unsafe extern "system" fn proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let point = || ((lparam & 0xFFFF) as i16 as i32, (lparam >> 16 & 0xFFFF) as i16 as i32);
        let choose = |choice: u8| {
            CHOICE.store(choice, Ordering::Relaxed);
            // SAFETY: the window this procedure was called for.
            unsafe { DestroyWindow(hwnd) };
        };
        let redraw = || {
            // SAFETY: the window this procedure was called for.
            unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
        };
        // Play: at once, or the question first.
        let play = || {
            let warn = STATE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|s| s.warn);
            if warn {
                ASKING.store(true, Ordering::Relaxed);
                HOVER.store(0, Ordering::Relaxed);
                redraw();
            } else {
                choose(1);
            }
        };
        let back = || {
            ASKING.store(false, Ordering::Relaxed);
            HOVER.store(0, Ordering::Relaxed);
            redraw();
        };
        unsafe {
            match message {
                WM_ERASEBKGND => return 1,
                WM_PAINT => {
                    let mut ps: PAINTSTRUCT = std::mem::zeroed();
                    let dc = BeginPaint(hwnd, &mut ps);
                    let mut client: RECT = std::mem::zeroed();
                    GetClientRect(hwnd, &mut client);
                    // Drawn off screen and copied over, so nothing flickers.
                    let mem = CreateCompatibleDC(dc);
                    let bitmap = CreateCompatibleBitmap(dc, client.right, client.bottom);
                    let old = SelectObject(mem, bitmap);
                    paint(mem, &client);
                    BitBlt(dc, 0, 0, client.right, client.bottom, mem, 0, 0, SRCCOPY);
                    SelectObject(mem, old);
                    DeleteObject(bitmap);
                    DeleteDC(mem);
                    EndPaint(hwnd, &ps);
                    return 0;
                }
                WM_MOUSEMOVE => {
                    let (x, y) = point();
                    let over = thing_at(x, y);
                    if HOVER.swap(over, Ordering::Relaxed) != over {
                        redraw();
                    }
                    return 0;
                }
                WM_LBUTTONUP => {
                    let (x, y) = point();
                    match thing_at(x, y) {
                        0 => {}
                        1 => play(),
                        button @ 2..=4 => choose(button),
                        5 => choose(4),
                        7 => back(),
                        8 => {
                            switch_language();
                            redraw();
                        }
                        arrow => {
                            let arrow = usize::from(arrow - 10);
                            step(arrow / 2, if arrow % 2 == 1 { 1 } else { -1 });
                            redraw();
                        }
                    }
                    return 0;
                }
                WM_KEYDOWN if wparam == VK_RETURN => {
                    if ASKING.load(Ordering::Relaxed) { choose(4) } else { play() }
                    return 0;
                }
                WM_KEYDOWN if wparam == VK_ESCAPE => {
                    if ASKING.load(Ordering::Relaxed) { back() } else { choose(2) }
                    return 0;
                }
                WM_CLOSE => {
                    choose(2);
                    return 0;
                }
                WM_DESTROY => {
                    PostQuitMessage(0);
                    return 0;
                }
                _ => {}
            }
            DefWindowProcW(hwnd, message, wparam, lparam)
        }
    }

    /// Shows the window and returns once it is gone; false when none could be made.
    pub(super) fn show() -> bool {
        // SAFETY: a window of our own class on this thread, with its message loop.
        unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let class = wide("JustCityLauncher");
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(proc),
                hInstance: instance,
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                // The program's own icon (the first in its resources, `build.rs`).
                hIcon: LoadIconW(instance, 1 as *const u16),
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassExW(&wc);
            let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let mut r = RECT { left: 0, top: 0, right: scaled(SIZE.0), bottom: scaled(SIZE.1) };
            AdjustWindowRect(&mut r, style, 0);
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            let (x, y) = ((GetSystemMetrics(SM_CXSCREEN) - w) / 2, (GetSystemMetrics(SM_CYSCREEN) - h) / 2);
            let title = wide("JustCity");
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                style,
                x.max(0),
                y.max(0),
                w,
                h,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                println!("(The launcher's window could not be made: {}. Starting the game.)", std::io::Error::last_os_error());
                return false;
            }
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu(lines: &[(&str, &str)]) -> Vec<(String, String)> {
        lines.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    }

    #[test]
    fn a_row_steps_through_its_values_and_wraps() {
        let dlss = ROWS.iter().find(|r| r.var == DLSS).unwrap();
        assert_eq!(stepped(dlss, "quality", 1), "balanced");
        assert_eq!(stepped(dlss, "quality", -1), "off");
        assert_eq!(stepped(dlss, "off", 1), "quality");
        // a value the row does not have: its first
        assert_eq!(stepped(dlss, "something", 1), "quality");
    }

    #[test]
    fn the_scene_size_and_the_dlss_mode_stay_matched() {
        let has = |out: &[(String, String)], k: &str, v: &str| out.iter().any(|(a, b)| a == k && b == v);
        let on = menu(&[(DLSS, "quality"), (S_RES, "720")]);
        let out = changes(&on, S_RES, "540");
        assert!(has(&out, S_RES, "540") && has(&out, DLSS, "performance") && has(&out, PRESET, "custom"));
        let out = changes(&on, DLSS, "balanced");
        assert!(has(&out, DLSS, "balanced") && has(&out, S_RES, "626"));
        let out = changes(&on, DLSS, "off");
        assert_eq!(out.len(), 2);
        // DLSS off: the size alone
        let off = menu(&[(DLSS, "off")]);
        assert_eq!(changes(&off, S_RES, "540").len(), 2);
    }

    #[test]
    fn names_and_numbers_are_said_shortly() {
        assert_eq!(short_name("NVIDIA GeForce RTX 4050 Laptop GPU"), "RTX 4050 Laptop GPU");
        assert_eq!(short_name("13th Gen Intel(R) Core(TM) i5-13500H"), "Intel Core i5-13500H");
        assert_eq!(short_name(""), "bilinmiyor");
        assert_eq!(range((18, 23)), "18–23");
        let e = Estimate { rendered: (16, 21), shown: Some((27, 35)), cpu_bound: true, short_of_memory: false };
        assert_eq!(guess_lines(&e), ("16–21 FPS".to_owned(), "Frame generation ile ekranda: 27–35".to_owned()));
    }
}
