//! What a run's log needs to say why a moving character leaves a halo with
//! DLSS in place of the title's upscaler (JustCity, 2026-12-07; the user,
//! RTX 4050: "as if frame generation were on" around the walking character,
//! frame generation off). Two lines about every ten seconds, from what the
//! evaluation is given anyway and one small copy:
//!
//! - The inputs ([`note_inputs`], from `crate::streamline`'s `evaluate`): how
//!   many evaluations, how many with the title's reset, how many with a reset
//!   of ours after a dispatch DLSS never got, how many different colour, depth,
//!   motion vector and output textures the title named, and the range of its
//!   pre-exposure. A history that is never reset at a cut, or inputs that
//!   alternate between textures, show here.
//! - The motion vectors themselves ([`after_evaluate`]): once a line the
//!   texture DLSS was just given is copied into a read-back buffer in the
//!   title's list, right after the evaluation, and read once that list has run
//!   ([`line`]). Said: the share of vectors that are exactly zero, the most
//!   common vector, the share that differs from it by more than half a render
//!   pixel and where in the picture those lie, the range and what is not
//!   finite. With a still camera the most common vector is (0, 0) and the rest
//!   is what moves by itself (people, cars, the player's limbs): a rest of
//!   0.0 % while something moves in view says the vectors hold the camera's
//!   motion only, and then every upscaler smears moving characters. A most
//!   common vector that is small, not zero and changes from line to line with
//!   a still camera says the jitter is in the vectors (the title's context
//!   says it is not: no `FFX_UPSCALE_ENABLE_MOTION_VECTORS_JITTER_CANCELLATION`).
//!
//! `DARNER_MV_PROBE=0`: neither line, no copy. `DARNER_MV_DUMP=<folder>` (off
//! unless set; a folder outside the source tree): each copy also as a PNG
//! there, `mv-<number>-f<frame>.png`, red and green the vector's x and y
//! around 128 (16 steps a render pixel), blue 255 where the vector is not
//! zero: a moving character with vectors of its own shows as a shape. These
//! are the game's pixels, so the tree is refused (the rule of
//! `darner_core::ensure_outside_repo`, which this crate does not depend on).
//!
//! shortcut: a list that is reset without having run leaves the buffer as it
//! was made, all zero; the line then says 100 % zero for that one sample.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use crate::host::HostList;
use crate::object::This;

/// `DARNER_MV_PROBE`, on unless 0.
pub(crate) fn on() -> bool {
    crate::toggled!("DARNER_MV_PROBE")
}

/// `DARNER_MV_DUMP=<folder>`: where the pictures go, if anywhere.
fn dump_folder() -> Option<&'static PathBuf> {
    static FOLDER: OnceLock<Option<PathBuf>> = OnceLock::new();
    FOLDER
        .get_or_init(|| {
            let folder = PathBuf::from(std::env::var_os("DARNER_MV_DUMP").filter(|v| !v.is_empty() && v != "0")?);
            if in_source_tree(&folder) {
                tracing::warn!(folder = %folder.display(), "DARNER_MV_DUMP: a folder in the source tree is refused (the game's pixels); no pictures are written");
                return None;
            }
            if let Err(error) = std::fs::create_dir_all(&folder) {
                tracing::warn!(folder = %folder.display(), %error, "DARNER_MV_DUMP: the folder cannot be made; no pictures are written");
                return None;
            }
            Some(folder)
        })
        .as_ref()
}

/// Whether `path` or a folder above it holds the tree's marker.
fn in_source_tree(path: &std::path::Path) -> bool {
    let absolute = match (path.is_absolute(), std::env::current_dir()) {
        (true, _) => path.to_path_buf(),
        (false, Ok(here)) => here.join(path),
        // Cannot tell: refuse.
        (false, Err(_)) => return true,
    };
    let resolved = std::fs::canonicalize(&absolute).unwrap_or(absolute);
    resolved.ancestors().any(|a| a.join(".darner-root").is_file())
}

/// How a motion vector texture's pixel is laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Two halves (`R16G16_FLOAT`, what the title's is on the host).
    Half2,
    /// Four halves, the first two read.
    Half4,
    /// Two floats.
    Float2,
}

impl Kind {
    pub(crate) fn of(format: DXGI_FORMAT) -> Option<Self> {
        Some(match format {
            DXGI_FORMAT_R16G16_FLOAT | DXGI_FORMAT_R16G16_TYPELESS => Kind::Half2,
            DXGI_FORMAT_R16G16B16A16_FLOAT | DXGI_FORMAT_R16G16B16A16_TYPELESS => Kind::Half4,
            DXGI_FORMAT_R32G32_FLOAT | DXGI_FORMAT_R32G32_TYPELESS => Kind::Float2,
            _ => return None,
        })
    }

    fn bytes(self) -> usize {
        match self {
            Kind::Half2 => 4,
            Kind::Half4 | Kind::Float2 => 8,
        }
    }

    fn read(self, pixel: &[u8]) -> [f32; 2] {
        match self {
            Kind::Half2 | Kind::Half4 => {
                [half(u16::from_le_bytes([pixel[0], pixel[1]])), half(u16::from_le_bytes([pixel[2], pixel[3]]))]
            }
            Kind::Float2 => [
                f32::from_le_bytes([pixel[0], pixel[1], pixel[2], pixel[3]]),
                f32::from_le_bytes([pixel[4], pixel[5], pixel[6], pixel[7]]),
            ],
        }
    }
}

/// An IEEE half as a float.
pub(crate) fn half(bits: u16) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1.0f32 } else { 1.0 };
    let exponent = i32::from((bits >> 10) & 0x1f);
    let fraction = f32::from(bits & 0x3ff);
    sign * match exponent {
        0 => fraction * 2f32.powi(-24),
        31 => {
            if fraction == 0.0 {
                f32::INFINITY
            } else {
                f32::NAN
            }
        }
        e => (1.0 + fraction / 1024.0) * 2f32.powi(e - 15),
    }
}

/// What a motion vector texture holds, in render pixels (the title's values
/// times the scale it names with them).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Stats {
    pub pixels: u64,
    pub not_finite: u64,
    /// Both parts exactly 0.
    pub zero: u64,
    /// The most common vector, to an eighth of a pixel, and how many have it
    /// (to within half a pixel).
    pub common: [f32; 2],
    pub with_common: u64,
    /// Further than half a pixel from the most common: how many, and the
    /// rectangle they lie in (left, top, right, bottom, in pixels).
    pub others: u64,
    pub others_in: [u32; 4],
    pub x: [f32; 2],
    pub y: [f32; 2],
    pub longest: f32,
}

impl Stats {
    /// Of `width` x `height` pixels in `rows`, each row `pitch` bytes on.
    pub(crate) fn of(rows: &[u8], pitch: usize, width: usize, height: usize, kind: Kind, scale: [f32; 2]) -> Option<Self> {
        let size = kind.bytes();
        if width == 0 || height == 0 || pitch < width * size || rows.len() < pitch * (height - 1) + width * size {
            return None;
        }
        let at = |x: usize, y: usize| {
            let v = kind.read(&rows[y * pitch + x * size..][..size]);
            [v[0] * scale[0], v[1] * scale[1]]
        };
        // The most common vector, from every second pixel of every second row.
        let mut counts: HashMap<[i32; 2], u32> = HashMap::new();
        for y in (0..height).step_by(2) {
            for x in (0..width).step_by(2) {
                let v = at(x, y);
                if v[0].is_finite() && v[1].is_finite() {
                    *counts.entry(v.map(|c| (c * 8.0).round() as i32)).or_insert(0) += 1;
                }
            }
        }
        let common = counts
            .iter()
            .max_by_key(|&(key, count)| (*count, std::cmp::Reverse(key[0].abs() + key[1].abs())))
            .map_or([0.0; 2], |(key, _)| key.map(|c| c as f32 / 8.0));
        let mut s = Stats {
            pixels: (width * height) as u64,
            not_finite: 0,
            zero: 0,
            common,
            with_common: 0,
            others: 0,
            others_in: [u32::MAX, u32::MAX, 0, 0],
            x: [f32::MAX, f32::MIN],
            y: [f32::MAX, f32::MIN],
            longest: 0.0,
        };
        for y in 0..height {
            for x in 0..width {
                let v = at(x, y);
                if !v[0].is_finite() || !v[1].is_finite() {
                    s.not_finite += 1;
                    continue;
                }
                s.zero += u64::from(v == [0.0, 0.0]);
                s.x = [s.x[0].min(v[0]), s.x[1].max(v[0])];
                s.y = [s.y[0].min(v[1]), s.y[1].max(v[1])];
                s.longest = s.longest.max(v[0].hypot(v[1]));
                if (v[0] - common[0]).abs() <= 0.5 && (v[1] - common[1]).abs() <= 0.5 {
                    s.with_common += 1;
                } else {
                    s.others += 1;
                    let (x, y) = (x as u32, y as u32);
                    s.others_in = [s.others_in[0].min(x), s.others_in[1].min(y), s.others_in[2].max(x), s.others_in[3].max(y)];
                }
            }
        }
        Some(s)
    }

    fn text(&self, width: usize, height: usize) -> String {
        let share = |n: u64| n as f64 * 100.0 / self.pixels.max(1) as f64;
        if self.not_finite == self.pixels {
            return "none of them finite".to_owned();
        }
        let others = if self.others == 0 {
            "none differ from it by more than half a pixel".to_owned()
        } else {
            let [l, t, r, b] = self.others_in;
            let part = |v: u32, of: usize| f64::from(v) * 100.0 / of.max(1) as f64;
            format!(
                "{:.2} % differ from it by more than half a pixel, inside x {:.0}..{:.0} % and y {:.0}..{:.0} % of the picture",
                share(self.others),
                part(l, width),
                part(r + 1, width),
                part(t, height),
                part(b + 1, height)
            )
        };
        format!(
            "{:.1} % exactly (0, 0); the most common is ({:.3}, {:.3}) in {:.1} %; {others}; x {:.2}..{:.2}, y {:.2}..{:.2}, the longest {:.1}; {} not finite",
            share(self.zero),
            self.common[0],
            self.common[1],
            share(self.with_common),
            self.x[0],
            self.x[1],
            self.y[0],
            self.y[1],
            self.longest,
            self.not_finite
        )
    }
}

/// The picture of [`dump_folder`]: RGB scanlines, each behind its PNG
/// filter byte (`crate::screenshot::encode_png` takes them so).
fn picture(rows: &[u8], pitch: usize, width: usize, height: usize, kind: Kind, scale: [f32; 2]) -> Vec<u8> {
    let size = kind.bytes();
    let mut rgb = Vec::with_capacity((width * 3 + 1) * height);
    for y in 0..height {
        rgb.push(0);
        for x in 0..width {
            let v = kind.read(&rows[y * pitch + x * size..][..size]);
            let v = [v[0] * scale[0], v[1] * scale[1]];
            let part = |c: f32| if c.is_finite() { (128.0 + c * 16.0).clamp(0.0, 255.0) as u8 } else { 255 };
            rgb.extend([part(v[0]), part(v[1]), if v == [0.0, 0.0] { 0 } else { 255 }]);
        }
    }
    rgb
}

/// A copy of the motion vectors on its way: the buffer, the rows' footprint
/// and what the evaluation said of them.
struct Shot {
    buffer: ID3D12Resource,
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    size: [u32; 2],
    scale: [f32; 2],
    id: u64,
    frame: u64,
}

// SAFETY: D3D12 resources are free-threaded; the rest is plain data.
unsafe impl Send for Shot {}

/// Held by the host list that recorded the copy: dropped when the list is
/// reset after its last execution, so the copy has run by then.
struct Ran(Option<Shot>);

impl Drop for Ran {
    fn drop(&mut self) {
        if let Some(shot) = self.0.take() {
            let mut ready = READY.lock().unwrap_or_else(|e| e.into_inner());
            if ready.len() < 2 {
                ready.push(shot);
            }
        }
    }
}

static READY: Mutex<Vec<Shot>> = Mutex::new(Vec::new());
/// A copy is wanted with the next evaluation (the first, then one a line).
static WANTED: AtomicBool = AtomicBool::new(true);
static SHOTS: AtomicU64 = AtomicU64::new(0);

const COPY_SOURCE: u32 = 0x800;

/// Right after DLSS's evaluation was recorded into `list`: the copy of the
/// motion vectors it was given (`resource`, the title's texture, left in the
/// host state `back_to` DLSS read it in), if one is wanted now.
pub(crate) fn after_evaluate(list: &HostList, resource: This, back_to: u32, size: [u32; 2], scale: [f32; 2], id: u64) {
    if !on() || !WANTED.swap(false, Relaxed) {
        return;
    }
    let Some(host) = crate::host::host() else { return };
    // (Read where the title's upscaler reads it: `crate::alias_rt::Site::Dlss`.)
    let texture = crate::alias_rt::layer(crate::alias_rt::Site::Dlss, || crate::external::host_texture(list, resource, COPY_SOURCE));
    let read = match &texture {
        Some((texture, COPY_SOURCE)) => {
            // SAFETY: a live texture.
            let format = unsafe { texture.GetDesc() }.Format;
            if Kind::of(format).is_some() {
                crate::screenshot::read_back(&host.device, &list.list, texture, 0)
            } else {
                static SAID: std::sync::Once = std::sync::Once::new();
                SAID.call_once(|| tracing::info!(format = format.0, "DLSS motion vectors: a format the probe does not read (DARNER_MV_PROBE); no line about them"));
                None
            }
        }
        _ => None,
    };
    if texture.is_some() {
        crate::alias_rt::layer(crate::alias_rt::Site::Dlss, || crate::list::ensure_state(list, resource, back_to));
    }
    if let Some((buffer, footprint)) = read {
        list.hold(Box::new(Ran(Some(Shot { buffer, footprint, size, scale, id, frame: crate::frame::current() }))));
    }
}

/// The inputs of the evaluations since the last line.
struct Inputs {
    evaluations: u64,
    title_resets: u64,
    our_resets: u64,
    /// Colour, depth, motion vectors, output: the textures named, at most 8 each.
    textures: [Vec<usize>; 4],
    pre_exposure: [f32; 2],
}

impl Inputs {
    const NEW: Self = Self {
        evaluations: 0,
        title_resets: 0,
        our_resets: 0,
        textures: [Vec::new(), Vec::new(), Vec::new(), Vec::new()],
        pre_exposure: [f32::MAX, f32::MIN],
    };
}

static INPUTS: Mutex<Inputs> = Mutex::new(Inputs::NEW);

/// An evaluation DLSS recorded: the title's colour, depth, motion vector and
/// output textures, whether the title asked a reset, whether we sent one for
/// a dispatch DLSS never got, and the title's pre-exposure.
pub(crate) fn note_inputs(textures: [usize; 4], title_reset: bool, our_reset: bool, pre_exposure: f32) {
    if !on() {
        return;
    }
    let mut i = INPUTS.lock().unwrap_or_else(|e| e.into_inner());
    i.evaluations += 1;
    i.title_resets += u64::from(title_reset);
    i.our_resets += u64::from(our_reset);
    for (seen, texture) in i.textures.iter_mut().zip(textures) {
        if seen.len() < 8 && !seen.contains(&texture) {
            seen.push(texture);
        }
    }
    if pre_exposure.is_finite() {
        i.pre_exposure = [i.pre_exposure[0].min(pre_exposure), i.pre_exposure[1].max(pre_exposure)];
    }
}

/// With the frame-rate line: every tenth, the lines.
pub(crate) fn line() {
    if !on() {
        return;
    }
    static LINES: AtomicU32 = AtomicU32::new(0);
    if LINES.fetch_add(1, Relaxed) % 10 != 9 {
        return;
    }
    let inputs = std::mem::replace(&mut *INPUTS.lock().unwrap_or_else(|e| e.into_inner()), Inputs::NEW);
    if inputs.evaluations > 0 {
        let [colour, depth, motion, output] = inputs.textures.map(|t| t.len());
        tracing::info!(
            "DLSS inputs of the last ten lines (DARNER_MV_PROBE): {} evaluations, {} with the title's reset, {} with a reset of ours after a dispatch DLSS never got; different textures named: colour {colour}, depth {depth}, motion vectors {motion}, output {output}; pre-exposure {}..{}",
            inputs.evaluations,
            inputs.title_resets,
            inputs.our_resets,
            inputs.pre_exposure[0],
            inputs.pre_exposure[1]
        );
    }
    let ready = std::mem::take(&mut *READY.lock().unwrap_or_else(|e| e.into_inner()));
    for shot in ready {
        said(&shot);
    }
    WANTED.store(true, Relaxed);
}

/// The line of one copy, and its picture.
fn said(shot: &Shot) {
    let f = shot.footprint.Footprint;
    let Some(kind) = Kind::of(f.Format) else { return };
    let (width, height) = (f.Width.min(shot.size[0]) as usize, f.Height.min(shot.size[1]) as usize);
    let pitch = f.RowPitch as usize;
    if width == 0 || height == 0 {
        return;
    }
    let len = pitch * (height - 1) + width * kind.bytes();
    let mut data = std::ptr::null_mut();
    // SAFETY: the list that copied into the buffer has run and was reset
    // (`Ran`); the mapping spans the footprint's rows, of which `len` bytes
    // are read.
    let (stats, rgb) = unsafe {
        if shot.buffer.Map(0, Some(&D3D12_RANGE { Begin: 0, End: len }), Some(&mut data)).is_err() || data.is_null() {
            return;
        }
        let rows = std::slice::from_raw_parts(data.cast::<u8>(), len);
        let stats = Stats::of(rows, pitch, width, height, kind, shot.scale);
        let rgb = dump_folder().map(|_| picture(rows, pitch, width, height, kind, shot.scale));
        shot.buffer.Unmap(0, Some(&D3D12_RANGE::default()));
        (stats, rgb)
    };
    let Some(stats) = stats else { return };
    tracing::info!(
        "DLSS motion vectors as evaluated (DARNER_MV_PROBE; upscaling {}, frame {}, {width}x{height}, format {}, render pixels: the title's values times its scale {:?}): {}. With the camera still the most common is (0, 0) and the rest is what moves by itself; none while people or cars pass, or the player strikes, says the vectors hold the camera's motion only",
        shot.id,
        shot.frame,
        f.Format.0,
        shot.scale,
        stats.text(width, height)
    );
    let (Some(folder), Some(rgb)) = (dump_folder(), rgb) else { return };
    let n = SHOTS.fetch_add(1, Relaxed);
    if n >= 60 {
        return;
    }
    let path = folder.join(format!("mv-{n:02}-f{}.png", shot.frame));
    let png = crate::screenshot::encode_png(width as u32, height as u32, &rgb);
    match std::fs::write(&path, png) {
        Ok(()) => tracing::info!(path = %path.display(), "DLSS motion vectors: picture written (DARNER_MV_DUMP; red x, green y around 128, 16 steps a render pixel; blue where not zero; 60 at most)"),
        Err(error) => tracing::warn!(path = %path.display(), %error, "DLSS motion vectors: picture not written"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bits(v: f32) -> u16 {
        // Enough for the values the tests use: powers of two times 1.x.
        if v == 0.0 {
            return 0;
        }
        let sign = if v < 0.0 { 0x8000 } else { 0 };
        let a = v.abs();
        let e = a.log2().floor() as i32;
        let fraction = ((a / 2f32.powi(e) - 1.0) * 1024.0).round() as u16;
        sign | (((e + 15) as u16) << 10) | fraction
    }

    #[test]
    fn halves_read_as_floats() {
        assert_eq!(half(0), 0.0);
        assert_eq!(half(0x3c00), 1.0);
        assert_eq!(half(0xc000), -2.0);
        assert_eq!(half(0x3800), 0.5);
        assert_eq!(half(0x0001), 2f32.powi(-24));
        assert!(half(0x7c00).is_infinite() && half(0x7e00).is_nan());
        for v in [1.0f32, -1.5, 0.25, 12.0, -0.375] {
            assert_eq!(half(bits(v)), v);
        }
    }

    /// A still scene with a moving shape in it: the still part is the most
    /// common vector, the shape is the rest, and where it lies is told.
    #[test]
    fn a_moving_shape_is_told_from_a_still_scene() {
        let (width, height, pitch) = (64usize, 32usize, 512usize);
        let mut rows = vec![0u8; pitch * height];
        for y in 10..20 {
            for x in 30..40 {
                let at = y * pitch + x * 4;
                rows[at..at + 2].copy_from_slice(&bits(-3.0).to_le_bytes());
                rows[at + 2..at + 4].copy_from_slice(&bits(1.5).to_le_bytes());
            }
        }
        let s = Stats::of(&rows, pitch, width, height, Kind::Half2, [1.0, 1.0]).unwrap();
        assert_eq!((s.pixels, s.not_finite), (2048, 0));
        assert_eq!(s.common, [0.0, 0.0]);
        assert_eq!((s.zero, s.with_common, s.others), (1948, 1948, 100));
        assert_eq!(s.others_in, [30, 10, 39, 19]);
        assert_eq!((s.x, s.y), ([-3.0, 0.0], [0.0, 1.5]));
        assert!(s.text(width, height).contains("4.88 % differ"));
        // The title's scale is applied: vectors in parts of the picture.
        let scaled = Stats::of(&rows, pitch, width, height, Kind::Half2, [2.0, -2.0]).unwrap();
        assert_eq!((scaled.x, scaled.y), ([-6.0, 0.0], [-3.0, 0.0]));
        // A camera that moves alone: one vector everywhere, nothing else.
        let mut pan = vec![0u8; pitch * height];
        for y in 0..height {
            for x in 0..width {
                let at = y * pitch + x * 4;
                pan[at..at + 2].copy_from_slice(&bits(4.0).to_le_bytes());
            }
        }
        let s = Stats::of(&pan, pitch, width, height, Kind::Half2, [1.0, 1.0]).unwrap();
        assert_eq!((s.zero, s.common, s.others), (0, [4.0, 0.0], 0));
        assert!(s.text(width, height).contains("none differ"));
        // Too few bytes for the size named: nothing said.
        assert_eq!(Stats::of(&rows[..100], pitch, width, height, Kind::Half2, [1.0, 1.0]), None);
        assert_eq!(picture(&rows, pitch, width, height, Kind::Half2, [1.0, 1.0]).len(), (width * 3 + 1) * height);
    }

    #[test]
    fn formats_the_probe_reads() {
        assert_eq!(Kind::of(DXGI_FORMAT_R16G16_FLOAT), Some(Kind::Half2));
        assert_eq!(Kind::of(DXGI_FORMAT_R16G16B16A16_FLOAT), Some(Kind::Half4));
        assert_eq!(Kind::of(DXGI_FORMAT_R32G32_FLOAT), Some(Kind::Float2));
        assert_eq!(Kind::of(DXGI_FORMAT_R8G8_UNORM), None);
        assert_eq!(Kind::Float2.read(&[0, 0, 128, 63, 0, 0, 0, 192]), [1.0, -2.0]);
    }
}
