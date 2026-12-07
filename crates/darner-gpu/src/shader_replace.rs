//! Our own compiled shaders in place of the translator's output, chosen by
//! the title program's hash. The binding contract a replacement is written
//! against is in `shaders/replace/README.md`.
//!
//! Ported from larp (GPL-3.0-or-later, as this repository):
//! `crates/larp-gpu/src/shader_replace.rs`: the loader, the binding check,
//! the swap, the structure views a replacement traces (`.views`) and the
//! interface of a program that does not translate (`.interface`). larp's
//! driver policy for the `-Od` build of one program is not here.
//!
//! Why: larp's picture in shadows and its ray-tracing speed come from
//! programs written by hand for the host, where the translation runs the
//! console's wave code lane by lane. JustCity stays the base (the decision
//! of 2026-12-07), so the programs come here and the translation's binding
//! interface stays ours.
//!
//! The folder is `DARNER_SHADER_REPLACE=<folder>` when that is set, else
//! `shader-replace` beside the executable when it exists. The play launcher
//! takes unknown `DARNER_` variables out of the environment, so the folder
//! beside the executable is the one a normal start uses.
//! `DARNER_SHADER_REPLACE=0` reads no folder: every shader is the
//! translation's.
//!
//! The folder holds `<hash>.<stage>.dxil`: the 16 hex digits the log prints
//! for a program, and `vertex`, `pixel`, `compute` or `mesh`. Only the code
//! is replaced. The translation still runs, or comes from the shader cache
//! (which therefore never holds a replacement), and its [`HostShader`] is
//! kept with its `dxil` swapped for the file's bytes. The host builds the
//! root signature from that `HostShader`, so a replacement may bind only
//! what the translation binds. That is checked against the container's
//! `PSV0` part at the program's first use, and a replacement that binds
//! anything else is refused with one line: the translation is used.
//!
//! A replacement reads the view heap by index, and the translation's rules
//! for an index depend on the host: the null slot every index is clamped
//! to, and where the raw twins of buffer views start
//! (`darner_shader::emit::view_heap_limit`, `raw_views`). The files in the
//! folder itself are compiled for a heap of 1,000,000 views without twins
//! (NVIDIA). Any other host reads the subfolder [`variant`] names, and has
//! no replacement when that does not exist. With `DARNER_PORT_CBV=1` a
//! table's constant buffers are raw views, which no replacement here reads:
//! nothing is replaced then.
//!
//! **Ray tracing** (`DARNER_HW_RT=1`, [`crate::hwrt`]). A replacement that
//! traces host structures has `<hash>.<stage>.views` beside its container,
//! after larp's file of that name: one line per structure view, `<k> <root
//! parameter> <dword>` ([`View`]). Its container binds view `k` at
//! `t<230 + k> space1` ([`SLOT_TLAS_BASE`]; larp's register is `t<248 + k>`),
//! and the host binds there the host structure of the console structure the
//! title's table names at that dword (`draw.rs`, the root SRVs of
//! `ray_queries.tlas_srvs`). The rule ([`with_views`]): a view may be
//! declared only where the translation's own lifted queries trace a
//! structure (the same root parameter and dword; any register), so the
//! replacement traces what the translation traces, and a structure the
//! container binds must be a declared view. The program's structure
//! registers then become the replacement's. Without hardware ray tracing the
//! translation traces nothing and such a replacement is refused. A program
//! whose translation traces and whose replacement binds no structure keeps
//! the translation's registers (a subset, as any binding).
//!
//! Two words of larp's `.views` are read and answered:
//! - `heap` (the replacement also picks structures from the view heap by an
//!   index): here a title slot that holds a view of a console structure
//!   already shows the host structure built for it, or the empty one
//!   (`descriptor/host.rs`, `tlas_view_va` and the `tlas_slots` it keeps
//!   current), so the line asks only for hardware ray tracing;
//! - `positions` (the hit triangle's vertex positions from larp's pool,
//!   `u254`, and its instance arrays, `u248..`): [`crate::hwrt`] keeps no
//!   such copies, so a replacement that declares them is refused.
//!
//! `<hash>.<stage>.interface` ([`Interface`]) is for a compute program that
//! does not translate: its interface is then made from the console layout
//! and that file ([`without_translation`]), and the replacement is its only
//! code. A program that translates never reads it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use darner_shader::emit::{
    HostShader, ROOT_CBV_SPACE, RayQueries, SAMPLER_SPACE, SLOT_STRIDES, SLOT_TLAS_BASE, SLOT_TLAS_MAX, StaticSampler,
    USER_DATA_SPACE, UserData,
};
use darner_shader::{Container, DxilProgram, FourCC, HwStage, NativeProgram, ResourceType, RootType, ShaderKind};

/// The stages a replacement can be for, as the pipeline names them.
const STAGES: [(&str, ShaderKind); 4] = [
    ("vertex", ShaderKind::Vertex),
    ("pixel", ShaderKind::Pixel),
    ("compute", ShaderKind::Compute),
    ("mesh", ShaderKind::Mesh),
];

/// The null slot of the view heap the files in the folder itself are
/// compiled for (a heap of 1,000,000 views, no raw twins).
const BASE_NULL_SLOT: u32 = 999_999;

/// DXIL's resource kind of a `RaytracingAccelerationStructure`.
const KIND_STRUCTURE: u32 = 16;

/// A resource bound by register, as `PSV0` lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Binding {
    /// PSV resource type: 1 sampler, 2 CBV, 3 to 5 SRV (typed, raw,
    /// structured), 6 to 9 UAV (the same, and structured with a counter).
    kind: u32,
    space: u32,
    lower: u32,
    upper: u32,
    /// Whether the resource is a `RaytracingAccelerationStructure` (in the
    /// records of `PSV0` version 1 and later; a raw SRV by its type).
    structure: bool,
}

impl std::fmt::Display for Binding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (class, what) = match self.kind {
            4 if self.structure => ('t', "ray-tracing structure"),
            1 => ('s', "sampler"),
            2 => ('b', "constant buffer"),
            3 => ('t', "typed SRV"),
            4 => ('t', "raw SRV"),
            5 => ('t', "structured SRV"),
            6 => ('u', "typed UAV"),
            7 => ('u', "raw UAV"),
            8 => ('u', "structured UAV"),
            9 => ('u', "structured UAV with a counter"),
            _ => ('?', "resource of unknown type"),
        };
        write!(f, "{what} {class}{}", self.lower)?;
        if self.upper != self.lower {
            write!(f, "..{}", self.upper)?;
        }
        write!(f, " space{}", self.space)
    }
}

/// A structure view a replacement declares in its `.views` file: its
/// container traces `t<SLOT_TLAS_BASE + k> space1`, the host structure of the
/// console structure whose view begins at dword `dword` of the descriptor
/// table at root parameter `slot`. (larp's `View`; its register is
/// `t<248 + k>`.) `positions` is larp's word for its pool of triangle
/// positions, which this host does not keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct View {
    k: u8,
    slot: u8,
    dword: u32,
    positions: bool,
}

/// How many structure views a program can have: the registers
/// `t230..=t241`.
const VIEWS: u32 = (SLOT_TLAS_MAX - SLOT_TLAS_BASE) as u32 + 1;

/// What `<hash>.<stage>.interface` declares, one per line (`#` begins a
/// comment), after larp's file of that name:
/// - `strides`: the root SRV `t255 space1` ([`SLOT_STRIDES`]), the stride
///   table of the view heap's buffer views, which also has those views made
///   ready for the dispatch;
/// - `sampler <n> <w0> <w1> <w2> <w3> [compare]`: the immediate sampler
///   `s<n> space0`, the console's four sampler words in hex (a comparison
///   sampler with `compare`), `n` from 0 without gaps;
/// - `user <index> group-base`: larp's first group of a dispatch run in
///   parts. Read, and refused when the interface is made: a dispatch is not
///   run in parts here and no user-data dword holds a first group.
///
/// The rest of the interface is the console layout's ([`without_translation`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Interface {
    group_base: Option<u32>,
    strides: bool,
    samplers: Vec<([u32; 4], bool)>,
}

/// What the host's root signature declares for a stage, taken from the
/// translation (`pipeline::host::HostPipeline::new`).
#[derive(Debug, Clone, Copy)]
struct Declared<'a> {
    user_data_dwords: u32,
    root_cbvs: &'a [u8],
    root_srvs: &'a [u8],
    root_uavs: &'a [u8],
    static_samplers: usize,
}

impl<'a> Declared<'a> {
    fn of(host: &'a HostShader) -> Self {
        Declared {
            user_data_dwords: host.user_data_dwords(),
            root_cbvs: &host.root_cbvs,
            root_srvs: &host.root_srvs,
            root_uavs: &host.root_uavs,
            static_samplers: host.static_samplers.len(),
        }
    }

    /// Whether register `register` of binding `b`'s kind is declared: user
    /// data as root constants at `b0 space0`, root views at
    /// `b/t/u<root parameter> space1` (SRVs and UAVs are raw views),
    /// immediate samplers at `s<n> space0`. A structure binds only at a slot
    /// of the host's structures, and nothing else does.
    fn has(&self, b: &Binding, register: u32) -> bool {
        let root = |slots: &[u8]| b.space == ROOT_CBV_SPACE && u8::try_from(register).is_ok_and(|r| slots.contains(&r));
        let structure_slot = u8::try_from(register).is_ok_and(|r| (SLOT_TLAS_BASE..=SLOT_TLAS_MAX).contains(&r));
        match b.kind {
            2 => (b.space == USER_DATA_SPACE && register == 0 && self.user_data_dwords > 0) || root(self.root_cbvs),
            4 => root(self.root_srvs) && structure_slot == b.structure,
            7 => root(self.root_uavs),
            1 => b.space == SAMPLER_SPACE && (register as usize) < self.static_samplers,
            _ => false,
        }
    }

    /// The first binding of `bindings` that is not declared. A range without
    /// an end, or of 256 registers and more, is never declared.
    fn first_missing<'b>(&self, bindings: &'b [Binding]) -> Option<&'b Binding> {
        bindings.iter().find(|b| {
            let unbounded = b.upper < b.lower || b.upper - b.lower >= 256;
            unbounded || (b.lower..=b.upper).any(|r| !self.has(b, r))
        })
    }
}

/// A usable file of the folder.
struct File {
    path: PathBuf,
    bytes: Vec<u8>,
    bindings: Vec<Binding>,
    /// The structure views its `.views` file declares (none without one).
    views: Vec<View>,
    /// Its `.views` file has a `heap` line: it picks structures from the view heap.
    heap: bool,
    /// Its `.interface` file, for a program that does not translate.
    interface: Option<Interface>,
}

/// The usable files of the folder by (hash, stage); empty when there is no
/// folder or replacements are off.
static FOLDER: OnceLock<HashMap<(String, &'static str), File>> = OnceLock::new();

/// Programs replaced, and files refused (when the folder was read, or at a
/// program's first use).
static REPLACED: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);
/// Programs given an interface without a translation ([`without_translation`]).
static WITHOUT: AtomicU64 = AtomicU64::new(0);

/// The (hash, stage name, stage) a file of the folder is for, by its name:
/// `<16 lower-case hex digits>.<stage>.dxil`.
fn key(name: &str) -> Option<(String, &'static str, ShaderKind)> {
    key_of(name, ".dxil")
}

/// The same for a file beside it: `<hash>.<stage><suffix>`.
fn key_of(name: &str, suffix: &str) -> Option<(String, &'static str, ShaderKind)> {
    name.strip_suffix(suffix)
        .and_then(|stem| stem.split_once('.'))
        .filter(|(hash, _)| hash.len() == 16 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
        .and_then(|(hash, stage)| STAGES.iter().find(|s| s.0 == stage).map(|s| (hash.to_owned(), s.0, s.1)))
}

/// What `DARNER_SHADER_REPLACE` asks for: `Some(None)` is off (`0`, `off`,
/// `none`), `Some(Some(folder))` names a folder, `None` is the folder beside
/// the executable.
fn asked(value: Option<&str>) -> Option<Option<PathBuf>> {
    let value = value.map(str::trim).filter(|v| !v.is_empty())?;
    if matches!(value, "0" | "off" | "none") {
        return Some(None);
    }
    Some(Some(PathBuf::from(value)))
}

/// The subfolder that holds the files compiled for a host whose view heap
/// has the null slot `null_slot` and raw twins from `raw_views` on (0: no
/// twins). `None`: the folder itself. A limit of 0 is a translation made
/// with no host (`darner translate`), which clamps nothing.
fn variant(null_slot: u32, raw_views: u32) -> Option<String> {
    if (null_slot == BASE_NULL_SLOT || null_slot == 0) && raw_views == 0 {
        return None;
    }
    Some(format!("views-{null_slot}-raw-{raw_views}"))
}

/// The folder to read, if any, with what the log says where there is none.
fn folder() -> Option<PathBuf> {
    let value = std::env::var("DARNER_SHADER_REPLACE").ok();
    let base = match asked(value.as_deref()) {
        Some(None) => {
            tracing::info!("shader replacements: off (DARNER_SHADER_REPLACE=0), every shader is the translation's");
            return None;
        }
        Some(Some(dir)) => dir,
        None => {
            let beside = std::env::current_exe().ok()?.parent()?.join("shader-replace");
            if !beside.is_dir() {
                return None;
            }
            beside
        }
    };
    if darner_shader::emit::constants_raw() {
        tracing::warn!(
            folder = %base.display(),
            "shader replacements: off, DARNER_PORT_CBV=1 reads constant buffers as raw views and the replacements \
             read them as constant buffers"
        );
        return None;
    }
    let (null_slot, raw_views) = (darner_shader::emit::view_heap_limit(), darner_shader::emit::raw_views());
    let Some(sub) = variant(null_slot, raw_views) else {
        return Some(base);
    };
    let dir = base.join(sub);
    if !dir.is_dir() {
        tracing::warn!(
            folder = %dir.display(),
            null_slot,
            raw_views,
            "shader replacements: off, no folder of files compiled for this host's view heap"
        );
        return None;
    }
    Some(dir)
}

/// Reads the folder: every `.dxil` file is checked, and one that is not a
/// usable container is refused with one line.
fn read(dir: &Path) -> HashMap<(String, &'static str), File> {
    let mut files = HashMap::new();
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            tracing::warn!(folder = %dir.display(), error = %e, "shader replacements: the folder cannot be read");
            return files;
        }
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "dxil"))
        .collect();
    paths.sort();
    let mut refused = 0u64;
    for path in paths {
        match load(&path) {
            Ok((key, file)) => {
                files.insert(key, file);
            }
            Err(why) => {
                refused += 1;
                tracing::warn!(file = %path.display(), "shader replacement refused: {why}; the translation is used");
            }
        }
    }
    refused += read_side_files(dir, &mut files);
    REFUSED.fetch_add(refused, Relaxed);
    tracing::info!(
        folder = %dir.display(),
        usable = files.len(),
        with_structure_views = files.values().filter(|f| !f.views.is_empty()).count(),
        with_interface = files.values().filter(|f| f.interface.is_some()).count(),
        refused,
        "shader replacements: folder read"
    );
    files
}

/// Reads the `.views` and `.interface` files of `dir` into the containers
/// they stand beside. How many were refused: one with no usable container
/// beside it, or that does not parse. The container beside a refused `.views`
/// is not used (it was written to trace those views). (After larp's `read`.)
fn read_side_files(dir: &Path, files: &mut HashMap<(String, &'static str), File>) -> u64 {
    let mut refused = 0u64;
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|entries| entries.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect())
        .unwrap_or_default();
    paths.sort();
    for path in paths {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let suffix = match path.extension().and_then(|e| e.to_str()) {
            Some("views") => ".views",
            Some("interface") => ".interface",
            _ => continue,
        };
        let done = key_of(name, suffix)
            .ok_or_else(|| format!("not named <16 lower-case hex digits>.<vertex|pixel|compute|mesh>{suffix}"))
            .and_then(|(hash, stage, _)| {
                let key = (hash, stage);
                if !files.contains_key(&key) {
                    return Err(format!("no usable {}.{}.dxil beside it", key.0, key.1));
                }
                let text = std::fs::read_to_string(&path).map_err(|e| format!("unreadable: {e}"))?;
                if suffix == ".views" {
                    match parse_views(&text) {
                        Ok((views, heap)) => {
                            let file = files.get_mut(&key).expect("checked above");
                            file.views = views;
                            file.heap = heap;
                            Ok(())
                        }
                        Err(why) => {
                            let name = files.remove(&key).map(|f| f.path.display().to_string()).unwrap_or_default();
                            Err(format!("{why}; the replacement {name} beside it is not used"))
                        }
                    }
                } else {
                    files.get_mut(&key).expect("checked above").interface = Some(parse_interface(&text)?);
                    Ok(())
                }
            });
        if let Err(why) = done {
            refused += 1;
            tracing::warn!(file = %path.display(), "shader replacement refused: {why}; the translation is used");
        }
    }
    refused
}

/// The structure views a `.views` file declares: one per line, `<k> <root
/// parameter> <dword>` (decimal; `#` begins a comment), `k` below [`VIEWS`]
/// and each at most once, the dword a multiple of 8 (a view descriptor is 32
/// bytes), optionally followed by the word `positions`; and a line `heap`
/// for a replacement that also picks structures from the view heap. Whether
/// it has that line. (larp's `views`, with this host's count of registers.)
fn parse_views(text: &str) -> Result<(Vec<View>, bool), String> {
    let mut views: Vec<View> = Vec::new();
    let mut heap = false;
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        if line == "heap" {
            heap = true;
            continue;
        }
        let bad = |what: &str| format!("line {}: {what} (a line is `<k> <root parameter> <dword>` [positions])", n + 1);
        let mut words: Vec<&str> = line.split_whitespace().collect();
        let positions = words.len() == 4 && words[3] == "positions";
        if positions {
            words.pop();
        }
        let words: Vec<u32> =
            words.into_iter().map(str::parse).collect::<Result<_, _>>().map_err(|_| bad("not three decimal numbers"))?;
        let &[k, slot, dword] = words.as_slice() else {
            return Err(bad("not three numbers"));
        };
        if k >= VIEWS {
            return Err(bad(&format!("structure view {k}: there are {VIEWS} (t{SLOT_TLAS_BASE}..)")));
        }
        let slot = u8::try_from(slot).map_err(|_| bad(&format!("root parameter {slot}")))?;
        if dword % 8 != 0 {
            return Err(bad(&format!("dword {dword} is not the start of a descriptor (a multiple of 8)")));
        }
        if views.iter().any(|v| u32::from(v.k) == k) {
            return Err(bad(&format!("structure view {k} declared twice")));
        }
        views.push(View { k: k as u8, slot, dword, positions });
    }
    if views.is_empty() && !heap {
        return Err("it declares no structure view".to_owned());
    }
    Ok((views, heap))
}

/// What an `.interface` file declares ([`Interface`]). (larp's
/// `read_interface`.)
fn parse_interface(text: &str) -> Result<Interface, String> {
    let mut f = Interface::default();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        let bad = |what: &str| format!("line {}: {what}", n + 1);
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.as_slice() {
            ["user", index, "group-base"] => {
                let index = index.parse().map_err(|_| bad("not a decimal user-data dword"))?;
                if f.group_base.replace(index).is_some() {
                    return Err(bad("the group base declared twice"));
                }
            }
            ["strides"] => f.strides = true,
            ["sampler", at, w @ ..] if (4..=5).contains(&w.len()) => {
                let at: usize = at.parse().map_err(|_| bad("not a decimal sampler number"))?;
                if at != f.samplers.len() {
                    return Err(bad(&format!("sampler {at} where s{} comes next", f.samplers.len())));
                }
                let compare = match w.get(4) {
                    None => false,
                    Some(&"compare") => true,
                    Some(_) => return Err(bad("the word after the sampler's four is not `compare`")),
                };
                let mut words = [0u32; 4];
                for (k, word) in w[..4].iter().enumerate() {
                    words[k] = u32::from_str_radix(word.trim_start_matches("0x"), 16)
                        .map_err(|_| bad("a sampler word that is not hex"))?;
                }
                f.samplers.push((words, compare));
            }
            _ => {
                return Err(bad("not `user <index> group-base`, `strides` or `sampler <n> <four hex words> [compare]`"));
            }
        }
    }
    Ok(f)
}

/// The declared structure views, for the log: `t<register>=<root
/// parameter>/<dword>`.
fn views_text(views: &[View]) -> String {
    if views.is_empty() {
        return "none declared".to_owned();
    }
    views
        .iter()
        .map(|v| format!("t{}={}/{}", u32::from(SLOT_TLAS_BASE) + u32::from(v.k), v.slot, v.dword))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether `slot` is one of the structures' root SRVs.
fn structure_slot(slot: u8) -> bool {
    (SLOT_TLAS_BASE..=SLOT_TLAS_MAX).contains(&slot)
}

/// The program's ray queries and root SRVs with the replacement's structure
/// views in place of the translation's: `(tlas_srvs, root_srvs)`, or why the
/// replacement cannot be used.
///
/// `traced` is what the translation's lifted queries trace
/// (`RayQueries::tlas_srvs`: register, root parameter, dword); `None` for a
/// program that has no translation, whose views are taken as declared. With
/// a translation, each view must be at a root parameter and dword the
/// translation traces: the replacement then traces the structures the
/// translation would have, at its own registers `t<230 + k>`. The registers
/// of structures the replacement does not declare are dropped: its container
/// does not bind them. Without views and without a `heap` line nothing
/// changes.
///
/// `hw_rt`: hardware ray tracing is on (`crate::hwrt::requested`); without
/// it no host structure exists and the dispatch would be dropped at its bind.
fn with_views(
    traced: Option<&[(u8, u8, u32)]>,
    root_srvs: &[u8],
    views: &[View],
    heap: bool,
    hw_rt: bool,
) -> Result<(Vec<(u8, u8, u32)>, Vec<u8>), String> {
    if views.is_empty() && !heap {
        return Ok((traced.unwrap_or_default().to_vec(), root_srvs.to_vec()));
    }
    if !hw_rt {
        return Err("it traces host ray-tracing structures and hardware ray tracing is off (DARNER_HW_RT is not 1)".to_owned());
    }
    if let Some(v) = views.iter().find(|v| v.positions) {
        return Err(format!(
            "its structure view {} is declared with `positions` (larp's pool of triangle positions and instance arrays, \
             u254 and u{}), which this host does not keep",
            v.k,
            248 + u32::from(v.k)
        ));
    }
    if let Some(traced) = traced {
        for v in views {
            if !traced.iter().any(|&(_, slot, dword)| (slot, dword) == (v.slot, v.dword)) {
                let has = traced.iter().map(|&(t, slot, dword)| format!("t{t}={slot}/{dword}")).collect::<Vec<_>>();
                return Err(format!(
                    "it declares structure view {} at root parameter {} dword {}, where the translation traces no \
                     structure (it traces: {})",
                    v.k,
                    v.slot,
                    v.dword,
                    if has.is_empty() { "none, its walks were not lifted".to_owned() } else { has.join(" ") }
                ));
            }
        }
    }
    let mut views: Vec<&View> = views.iter().collect();
    views.sort_by_key(|v| v.k);
    let tlas: Vec<(u8, u8, u32)> = views.iter().map(|v| (SLOT_TLAS_BASE + v.k, v.slot, v.dword)).collect();
    let mut srvs: Vec<u8> = root_srvs.iter().copied().filter(|&s| !structure_slot(s)).collect();
    srvs.extend(tlas.iter().map(|t| t.0));
    Ok((tlas, srvs))
}

/// The first structure the container binds that its `.views` does not
/// declare: the register.
fn undeclared_structure(bindings: &[Binding], views: &[View]) -> Option<u32> {
    bindings.iter().filter(|b| b.structure && b.space == ROOT_CBV_SPACE && b.upper >= b.lower).find_map(|b| {
        (b.lower..=b.upper.min(b.lower.saturating_add(256)))
            .find(|&r| !views.iter().any(|v| u32::from(SLOT_TLAS_BASE) + u32::from(v.k) == r))
    })
}

/// A file of the folder: its key (hash, stage) and contents, or why it is
/// refused.
fn load(path: &Path) -> Result<((String, &'static str), File), String> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let Some((hash, stage, kind)) = key(name) else {
        return Err("not named <16 lower-case hex digits>.<vertex|pixel|compute|mesh>.dxil".to_owned());
    };
    let bytes = std::fs::read(path).map_err(|e| format!("unreadable: {e}"))?;
    let bindings = check(&bytes, kind)?;
    Ok(((hash, stage), File { path: path.to_owned(), bytes, bindings, views: Vec::new(), heap: false, interface: None }))
}

/// The register bindings of the container `bytes`, which must be a signed
/// DXIL container of stage `kind` without a root signature of its own.
fn check(bytes: &[u8], kind: ShaderKind) -> Result<Vec<Binding>, String> {
    let c = Container::parse(bytes).map_err(|e| format!("its container does not parse ({e})"))?;
    let part = c.part(FourCC::DXIL).ok_or("a container without a DXIL part")?;
    let program = DxilProgram::parse(part.data).map_err(|e| format!("its DXIL part does not parse: {e}"))?;
    if program.kind != kind {
        return Err(format!("a {:?} program, named for a {kind:?} one", program.kind));
    }
    if c.part(FourCC::RTS0).is_some() {
        return Err("it has a root signature of its own (RTS0); the host's is made from the translation".to_owned());
    }
    if c.digest == [0; 16] {
        return Err("its digest is zero (compiled without validation), which D3D12 does not take".to_owned());
    }
    let psv = c.part(FourCC::PSV0).ok_or("no PSV0 part: its bindings cannot be checked")?;
    bindings(psv.data)
}

/// The resources a `PSV0` part binds by register: the runtime info's size
/// and the info, the resource count, the record size, then the records. A
/// record starts with type, space, lower and upper register; from version 1
/// (24-byte records) the resource kind and flags follow.
fn bindings(psv: &[u8]) -> Result<Vec<Binding>, String> {
    let word = |at: usize| {
        at.checked_add(4)
            .and_then(|end| psv.get(at..end))
            .map(|b| u32::from_le_bytes(b.try_into().expect("4 bytes")))
            .ok_or_else(|| "a PSV0 part cut short".to_owned())
    };
    let info = word(0)? as usize;
    let count = word(info.saturating_add(4))? as usize;
    if count == 0 {
        return Ok(Vec::new());
    }
    let stride = word(info + 8)? as usize;
    if stride < 16 {
        return Err(format!("PSV0 resource records of {stride} bytes"));
    }
    if count > psv.len() / stride {
        return Err("a PSV0 part cut short".to_owned());
    }
    (0..count)
        .map(|i| {
            let at = 12 + info + i * stride;
            Ok(Binding {
                kind: word(at)?,
                space: word(at + 4)?,
                lower: word(at + 8)?,
                upper: word(at + 12)?,
                structure: stride >= 24 && word(at + 16)? == KIND_STRUCTURE,
            })
        })
        .collect()
}

/// What the host declares for a stage translated as `host`, for the log.
fn interface(host: &HostShader) -> String {
    let slots = |s: &[u8]| s.iter().map(u8::to_string).collect::<Vec<_>>().join(",");
    let user = host
        .user_data
        .iter()
        .map(|u| format!("{}:{}/{:?}/{}", u.index, u.slot, u.root, u.dword))
        .collect::<Vec<_>>()
        .join(" ");
    let (structures, raw): (Vec<u8>, Vec<u8>) = host.root_srvs.iter().partition(|&&s| structure_slot(s));
    let traced = host
        .ray_queries
        .tlas_srvs
        .iter()
        .map(|&(t, slot, dword)| format!("t{t}={slot}/{dword}"))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "user data b0 space0 {} dwords [dword:root parameter/type/dword {user}]; root CBVs b space1 [{}]; root SRVs t \
         space1 [{}]; structures t space1 [{}] (register=root parameter/dword: {}); root UAVs u space1 [{}]; immediate \
         samplers {} (s<n> space0)",
        host.user_data_dwords(),
        slots(&host.root_cbvs),
        slots(&raw),
        slots(&structures),
        if traced.is_empty() { "none" } else { &traced },
        slots(&host.root_uavs),
        host.static_samplers.len(),
    )
}

/// Puts the replacement for program `hash` of `stage`, if the folder has a
/// usable one, in place of `host`'s code. Whether it did.
///
/// The folder is read at the first call, which comes after the host's view
/// heap limit is known (`pipeline::translate` probes it).
pub(crate) fn apply(hash: &str, stage: &str, host: &mut HostShader) -> bool {
    let files = FOLDER.get_or_init(|| folder().map(|dir| read(&dir)).unwrap_or_default());
    if files.is_empty() {
        return false;
    }
    let Some(stage) = STAGES.iter().find(|s| s.0 == stage).map(|s| s.0) else {
        return false;
    };
    let Some(file) = files.get(&(hash.to_owned(), stage)) else {
        return false;
    };
    // The structures it traces: a declared view for each one it binds, and
    // each view where the translation traces one ([`with_views`]). A host
    // made without a translation (no code yet) takes the views as declared.
    let traced = (!host.dxil.is_empty()).then_some(host.ray_queries.tlas_srvs.as_slice());
    let structures = match undeclared_structure(&file.bindings, &file.views) {
        Some(register) => Err(format!(
            "it binds a ray-tracing structure at t{register} space1 that its .views file does not declare (view k is \
             t<{SLOT_TLAS_BASE} + k>)"
        )),
        None => with_views(traced, &host.root_srvs, &file.views, file.heap, crate::hwrt::requested()),
    };
    let (tlas_srvs, root_srvs) = match structures {
        Ok(with) => with,
        Err(why) => {
            REFUSED.fetch_add(1, Relaxed);
            tracing::warn!(
                hash,
                stage,
                file = %file.path.display(),
                "shader replacement refused: {why} (the host declares: {}); the translation is used",
                interface(host)
            );
            return false;
        }
    };
    let mut with = host.clone();
    with.root_srvs = root_srvs;
    with.ray_queries.tlas_srvs = tlas_srvs;
    if let Some(b) = Declared::of(&with).first_missing(&file.bindings) {
        REFUSED.fetch_add(1, Relaxed);
        tracing::warn!(
            hash,
            stage,
            file = %file.path.display(),
            "shader replacement refused: it binds {b}, which the host does not declare for this program (it \
             declares: {}); the translation is used",
            interface(&with)
        );
        return false;
    }
    *host = with;
    host.dxil = file.bytes.clone();
    REPLACED.fetch_add(1, Relaxed);
    tracing::info!(
        hash,
        stage,
        file = %file.path.display(),
        size = file.bytes.len(),
        blake3 = %&blake3::hash(&file.bytes).to_hex()[..16],
        structure_views = %views_text(&file.views),
        heap_structures = file.heap,
        interface = %interface(host),
        "shader replaced"
    );
    true
}

/// For compute program `hash`, which does not translate, the interface its
/// replacement's `.interface` file asks for, if the folder has both: what
/// [`apply`] then puts the replacement in (its `dxil` is empty until then).
/// Made from the console layout of `programs`, as a translation binds the
/// same parameters (after larp's `without_translation`):
/// - user data for each `Constants` and `Table` parameter: dword `d` of the
///   parameter at index `user_data + d` (a table's dword is the byte offset
///   of its first descriptor in the view heap, as for any program here);
/// - root descriptors (`Descriptor` parameters) as root views `b`, `t` or
///   `u<root parameter> space1` by the kind the used-resource list gives;
/// - what the file adds ([`Interface`]): the strides and immediate samplers.
///
/// Refused, with a line: a program with a spilled user-data table (its
/// parameters' dwords are not where the layout says), a layout parameter of
/// another kind, a `group-base` line.
pub(crate) fn without_translation(hash: &str, stage: &str, programs: &[NativeProgram]) -> Option<HostShader> {
    let files = FOLDER.get_or_init(|| folder().map(|dir| read(&dir)).unwrap_or_default());
    if files.is_empty() || stage != "compute" {
        return None;
    }
    let file = files.get(&(hash.to_owned(), "compute"))?;
    let f = file.interface.as_ref()?;
    let native = programs.iter().find(|p| p.stage == HwStage::Cs)?;
    match from_layout(native, f) {
        Ok(host) => {
            WITHOUT.fetch_add(1, Relaxed);
            tracing::info!(
                hash,
                stage,
                file = %file.path.display(),
                interface = %interface(&host),
                "shader does not translate: its replacement's interface is made from the console layout and its \
                 .interface file"
            );
            Some(host)
        }
        Err(why) => {
            REFUSED.fetch_add(1, Relaxed);
            tracing::warn!(hash, stage, file = %file.path.display(), "shader replacement refused: {why}");
            None
        }
    }
}

/// The interface of [`without_translation`], or why there is none.
fn from_layout(native: &NativeProgram, f: &Interface) -> Result<HostShader, String> {
    if darner_shader::spill::is_spilled(native) {
        return Err("the program does not translate and has a spilled user-data table".to_owned());
    }
    if let Some(index) = f.group_base {
        return Err(format!(
            "its .interface asks for a first group at user-data dword {index} (larp's dispatch in parts); a dispatch \
             is whole here: take the line out and use SV_GroupID alone"
        ));
    }
    let mut host = HostShader {
        stage: native.stage,
        dxil: Vec::new(),
        user_data: Vec::new(),
        samplers: Vec::new(),
        static_samplers: Vec::new(),
        root_cbvs: Vec::new(),
        root_srvs: Vec::new(),
        root_uavs: Vec::new(),
        root_indexed_views: Vec::new(),
        ray_queries: RayQueries::default(),
    };
    for p in &native.layout {
        match p.root {
            RootType::Constants | RootType::Table => {
                for dword in 0..p.sgprs.max(1) {
                    let index = u32::from(p.user_data) + dword;
                    if !host.user_data.iter().any(|u| u.index == index) {
                        host.user_data.push(UserData { index, slot: p.slot, root: p.root, dword });
                    }
                }
            }
            RootType::Descriptor => {
                let kinds: Vec<ResourceType> =
                    native.used.iter().filter(|u| u.slot == p.slot && u.root == p.root).map(|u| u.kind).collect();
                let list = match kinds.first() {
                    Some(ResourceType::Cbv) => &mut host.root_cbvs,
                    Some(ResourceType::Srv) => &mut host.root_srvs,
                    Some(ResourceType::Uav) => &mut host.root_uavs,
                    _ => return Err(format!("root descriptor parameter {} is read as {kinds:?}", p.slot)),
                };
                if !list.contains(&p.slot) {
                    list.push(p.slot);
                }
            }
            RootType::ImmediateSampler | RootType::ResourceHeap | RootType::SamplerHeap => {}
            RootType::Other(n) => return Err(format!("a layout parameter of kind {n}")),
        }
    }
    if f.strides {
        host.root_srvs.push(SLOT_STRIDES);
    }
    for &(words, compare) in &f.samplers {
        let mut s = StaticSampler::from_words(words);
        if compare {
            s.filter |= 0x80;
        }
        host.samplers.push(words);
        host.static_samplers.push(s);
    }
    host.user_data.sort_by_key(|u| u.index);
    Ok(host)
}

/// Programs replaced, files refused and programs given an interface without
/// a translation, since the start.
#[allow(dead_code)]
pub(crate) fn counts() -> [u64; 3] {
    [REPLACED.load(Relaxed), REFUSED.load(Relaxed), WITHOUT.load(Relaxed)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_name_gives_its_hash_and_stage() {
        let (hash, stage, kind) = key("191ecaed66eea3b1.compute.dxil").expect("a replacement's name");
        assert_eq!((hash.as_str(), stage, kind), ("191ecaed66eea3b1", "compute", ShaderKind::Compute));
        assert_eq!(key("7c649c422f6208e4.pixel.dxil").map(|k| k.1), Some("pixel"));
        assert_eq!(key("7c649c422f6208e4.vertex.dxil").map(|k| k.2), Some(ShaderKind::Vertex));
        assert_eq!(key("7c649c422f6208e4.mesh.dxil").map(|k| k.2), Some(ShaderKind::Mesh));
        // Upper case, a short hash, another stage, another extension, a "-mask" hash.
        assert!(key("191ECAED66EEA3B1.compute.dxil").is_none());
        assert!(key("191ecaed66eea3b.compute.dxil").is_none());
        assert!(key("191ecaed66eea3b1.hull.dxil").is_none());
        assert!(key("191ecaed66eea3b1.compute.hlsl").is_none());
        assert!(key("191ecaed66eea3b1-mask.pixel.dxil").is_none());
        assert!(key("191ecaed66eea3b1.dxil").is_none());
    }

    #[test]
    fn the_switch_names_a_folder_or_turns_replacements_off() {
        assert_eq!(asked(None), None);
        assert_eq!(asked(Some("")), None);
        assert_eq!(asked(Some("0")), Some(None));
        assert_eq!(asked(Some(" off ")), Some(None));
        assert_eq!(asked(Some(r"C:\x\shader-replace")), Some(Some(PathBuf::from(r"C:\x\shader-replace"))));
    }

    #[test]
    fn a_host_with_another_view_heap_reads_its_own_subfolder() {
        assert_eq!(variant(999_999, 0), None);
        assert_eq!(variant(0, 0), None);
        assert_eq!(variant((1 << 21) - 1, 1 << 21).as_deref(), Some("views-2097151-raw-2097152"));
        assert_eq!(variant((1 << 21) - 1, 0).as_deref(), Some("views-2097151-raw-0"));
    }

    /// A `PSV0` part with `info` bytes of runtime info and `records` of `stride` bytes each.
    fn psv(info: usize, stride: usize, records: &[[u32; 5]]) -> Vec<u8> {
        let mut out = (info as u32).to_le_bytes().to_vec();
        out.resize(4 + info, 0);
        out.extend_from_slice(&(records.len() as u32).to_le_bytes());
        if !records.is_empty() {
            out.extend_from_slice(&(stride as u32).to_le_bytes());
        }
        for r in records {
            let at = out.len();
            for w in r {
                out.extend_from_slice(&w.to_le_bytes());
            }
            out.resize(at + stride, 0);
        }
        out
    }

    /// A container of `parts`, as `Container::parse` reads one.
    fn container(parts: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut body = Vec::new();
        let mut offsets = Vec::new();
        let first = 0x20 + 4 * parts.len();
        for (fourcc, data) in parts {
            offsets.push((first + body.len()) as u32);
            body.extend_from_slice(*fourcc);
            body.extend_from_slice(&(data.len() as u32).to_le_bytes());
            body.extend_from_slice(data);
        }
        let mut out = b"DXBC".to_vec();
        out.extend_from_slice(&[0x5a; 16]);
        out.extend_from_slice(&[1, 0, 0, 0]);
        out.extend_from_slice(&((first + body.len()) as u32).to_le_bytes());
        out.extend_from_slice(&(parts.len() as u32).to_le_bytes());
        for o in offsets {
            out.extend_from_slice(&o.to_le_bytes());
        }
        out.extend_from_slice(&body);
        out
    }

    #[test]
    fn psv0_of_a_container_lists_its_register_bindings() {
        let records = [[2, 0, 0, 0, 13], [1, 0, 0, 4, 0], [4, 1, 230, 230, 16], [7, 1, 3, 3, 11]];
        let psv = psv(52, 24, &records);
        let bytes = container(&[(b"SFI0", &[0; 8]), (b"PSV0", &psv)]);
        let c = Container::parse(&bytes).expect("the container parses");
        let found = bindings(c.part(FourCC::PSV0).expect("its PSV0").data).expect("its records");
        assert_eq!(
            found,
            [
                Binding { kind: 2, space: 0, lower: 0, upper: 0, structure: false },
                Binding { kind: 1, space: 0, lower: 0, upper: 4, structure: false },
                Binding { kind: 4, space: 1, lower: 230, upper: 230, structure: true },
                Binding { kind: 7, space: 1, lower: 3, upper: 3, structure: false },
            ]
        );
        assert_eq!(found[1].to_string(), "sampler s0..4 space0");
        assert_eq!(found[2].to_string(), "ray-tracing structure t230 space1");
    }

    #[test]
    fn psv0_forms_without_resources_or_kinds_and_cut_short() {
        assert_eq!(bindings(&psv(24, 16, &[])), Ok(Vec::new()));
        // Version 0 records are 16 bytes: no resource kind, so no structure.
        let v0 = bindings(&psv(24, 16, &[[4, 1, 230, 230, 16]])).expect("its record");
        assert!(!v0[0].structure);
        let whole = psv(24, 24, &[[2, 0, 0, 0, 13], [1, 0, 0, 0, 0]]);
        assert!(bindings(&whole[..whole.len() - 30]).is_err());
        assert!(bindings(&whole[..10]).is_err());
        assert!(bindings(&psv(24, 8, &[[2, 0, 0, 0, 0]])).is_err());
        // A count the part cannot hold.
        let mut lying = psv(24, 24, &[[2, 0, 0, 0, 13]]);
        lying[28..32].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(bindings(&lying).is_err());
    }

    #[test]
    fn a_container_that_is_not_a_signed_dxil_program_is_refused() {
        assert!(check(b"not a container", ShaderKind::Compute).is_err());
        let no_dxil = container(&[(b"PSV0", &psv(24, 24, &[]))]);
        assert_eq!(check(&no_dxil, ShaderKind::Compute), Err("a container without a DXIL part".to_owned()));
    }

    #[test]
    fn a_replacement_binds_only_what_the_translation_declares() {
        let b = |kind, space, lower, upper| Binding { kind, space, lower, upper, structure: false };
        // The translation of 191ecaed66eea3b1: user data and five immediate samplers.
        let shadows = Declared { user_data_dwords: 8, root_cbvs: &[], root_srvs: &[], root_uavs: &[], static_samplers: 5 };
        assert_eq!(shadows.first_missing(&[b(2, 0, 0, 0), b(1, 0, 0, 4)]), None);
        assert_eq!(shadows.first_missing(&[b(1, 0, 0, 0), b(1, 0, 4, 4)]), None);
        // A sixth sampler, larp's table lists at t252 space1, a constant buffer at b1.
        assert_eq!(shadows.first_missing(&[b(1, 0, 5, 5)]), Some(&b(1, 0, 5, 5)));
        assert_eq!(shadows.first_missing(&[b(2, 0, 0, 0), b(4, 1, 252, 252)]), Some(&b(4, 1, 252, 252)));
        assert_eq!(shadows.first_missing(&[b(2, 0, 1, 1)]), Some(&b(2, 0, 1, 1)));
        // A sampler in another space, a typed SRV by register, a range without an end.
        assert!(shadows.first_missing(&[b(1, 1, 0, 0)]).is_some());
        assert!(shadows.first_missing(&[b(3, 0, 0, 0)]).is_some());
        assert!(shadows.first_missing(&[b(1, 0, 0, u32::MAX)]).is_some());

        let none = Declared { user_data_dwords: 0, root_cbvs: &[], root_srvs: &[], root_uavs: &[], static_samplers: 0 };
        assert!(none.first_missing(&[b(2, 0, 0, 0)]).is_some());
        assert_eq!(none.first_missing(&[]), None);

        let roots = Declared { user_data_dwords: 4, root_cbvs: &[2], root_srvs: &[1, 230], root_uavs: &[4], static_samplers: 0 };
        assert_eq!(roots.first_missing(&[b(2, 1, 2, 2), b(4, 1, 1, 1), b(7, 1, 4, 4)]), None);
        assert!(roots.first_missing(&[b(4, 1, 2, 2)]).is_some());
        assert!(roots.first_missing(&[b(7, 1, 1, 1)]).is_some());
        assert!(roots.first_missing(&[b(4, 0, 1, 1)]).is_some());
        // A structure binds at a structure's slot, and a raw buffer does not.
        let structure = Binding { kind: 4, space: 1, lower: 230, upper: 230, structure: true };
        assert_eq!(roots.first_missing(&[structure]), None);
        assert!(roots.first_missing(&[b(4, 1, 230, 230)]).is_some());
        assert!(roots.first_missing(&[Binding { lower: 1, upper: 1, ..structure }]).is_some());
    }

    fn view(k: u8, slot: u8, dword: u32) -> View {
        View { k, slot, dword, positions: false }
    }

    #[test]
    fn a_views_file_lists_structure_views_as_larps_does() {
        // larp's afeea48bbb9913ad.compute.views and 6d7fe7745ab9c6d8.compute.views, with comments.
        let (views, heap) =
            parse_views("# k  root parameter  dword\n0 1 40\n1 1 24   # the far one\n\n2 1 8\n").expect("three views");
        assert_eq!(views, [view(0, 1, 40), view(1, 1, 24), view(2, 1, 8)]);
        assert!(!heap);
        let (views, heap) = parse_views("0 1 8 positions\n1 1 32 positions\n2 1 56\nheap\n").expect("views with positions");
        assert_eq!(views[0], View { k: 0, slot: 1, dword: 8, positions: true });
        assert!(views[1].positions && !views[2].positions && heap);
        // A file of a `heap` line alone: structures picked from the heap only.
        assert_eq!(parse_views("heap\n"), Ok((Vec::new(), true)));
        // No view; a view past the registers; a dword inside a descriptor; a view twice; words.
        assert!(parse_views("# nothing\n").is_err());
        assert!(parse_views("12 1 8\n").is_err());
        assert!(parse_views("11 1 8\n").is_ok());
        assert!(parse_views("0 1 12\n").is_err());
        assert!(parse_views("0 1 8\n0 1 16\n").is_err());
        assert!(parse_views("0 300 8\n").is_err());
        assert!(parse_views("0 1\n").is_err());
        assert!(parse_views("0 1 8 normals\n").is_err());
        assert!(parse_views("zero 1 8\n").is_err());
        assert_eq!(views_text(&[view(0, 1, 40), view(2, 1, 8)]), "t230=1/40 t232=1/8");
        assert_eq!(views_text(&[]), "none declared");
    }

    #[test]
    fn an_interface_file_lists_strides_samplers_and_larps_group_base() {
        // larp's 07c93bfb77fecebb.compute.interface.
        let text = "# the program does not translate\nuser 7 group-base   # Other(260)\nstrides\n\
                    sampler 0 00000000 00c00000 18500000 00000000  # s0\n\
                    sampler 1 0x00000092 00c00000 14000000 00000000 compare\n";
        let f = parse_interface(text).expect("an interface");
        assert_eq!(f.group_base, Some(7));
        assert!(f.strides);
        assert_eq!(f.samplers, [([0, 0x00c0_0000, 0x1850_0000, 0], false), ([0x92, 0x00c0_0000, 0x1400_0000, 0], true)]);
        assert_eq!(parse_interface("\n# empty\n"), Ok(Interface::default()));
        // A sampler out of order, three words, a word after the four that is not `compare`, another line.
        assert!(parse_interface("sampler 1 0 0 0 0\n").is_err());
        assert!(parse_interface("sampler 0 0 0 0\n").is_err());
        assert!(parse_interface("sampler 0 0 0 0 0 less\n").is_err());
        assert!(parse_interface("sampler 0 0 0 0 zz\n").is_err());
        assert!(parse_interface("user 7 group-base\nuser 8 group-base\n").is_err());
        assert!(parse_interface("tables\n").is_err());
    }

    #[test]
    fn declared_views_take_the_registers_of_what_the_translation_traces() {
        // JustCity's translation of afeea48bbb9913ad (the cache of 2026-12-07): three structures
        // and no other root SRV.
        let traced = [(230, 1, 40), (231, 1, 24), (232, 1, 8)];
        let views = [view(0, 1, 40), view(1, 1, 24), view(2, 1, 8)];
        assert_eq!(with_views(Some(&traced), &[230, 231, 232], &views, false, true), Ok((traced.to_vec(), vec![230, 231, 232])));
        // The replacement numbers them its own way, and declares two of the three: the
        // registers are the replacement's, the third is dropped, other root SRVs stay.
        let own = [view(1, 1, 40), view(0, 1, 8)];
        assert_eq!(
            with_views(Some(&traced), &[255, 230, 231, 232, 3], &own, false, true),
            Ok((vec![(230, 1, 8), (231, 1, 40)], vec![255, 3, 230, 231]))
        );
        // No views and no heap line: nothing changes, with ray tracing on or off.
        assert_eq!(
            with_views(Some(&traced), &[255, 230, 231, 232], &[], false, false),
            Ok((traced.to_vec(), vec![255, 230, 231, 232]))
        );
        assert_eq!(with_views(Some(&[]), &[4], &[], false, false), Ok((Vec::new(), vec![4])));
    }

    #[test]
    fn a_view_the_translation_does_not_trace_is_refused_with_the_reason() {
        let traced = [(230, 1, 24), (231, 1, 8)];
        // Another dword, another root parameter.
        let why = with_views(Some(&traced), &[230, 231], &[view(0, 1, 24), view(1, 1, 16)], false, true).unwrap_err();
        assert!(why.contains("structure view 1 at root parameter 1 dword 16") && why.contains("t230=1/24 t231=1/8"), "{why}");
        assert!(with_views(Some(&traced), &[230, 231], &[view(0, 2, 24)], false, true).is_err());
        // The translation's walks were not lifted (or hardware ray tracing was off when it was made).
        let why = with_views(Some(&[]), &[], &[view(0, 1, 24)], false, true).unwrap_err();
        assert!(why.contains("its walks were not lifted"), "{why}");
        // Hardware ray tracing off: views and a heap line are both refused.
        let why = with_views(Some(&traced), &[230, 231], &[view(0, 1, 24)], false, false).unwrap_err();
        assert!(why.contains("hardware ray tracing is off"), "{why}");
        assert!(with_views(Some(&[]), &[], &[], true, false).is_err());
        // larp's pool of positions is not kept here.
        let positions = [View { k: 0, slot: 1, dword: 24, positions: true }];
        let why = with_views(Some(&traced), &[230, 231], &positions, false, true).unwrap_err();
        assert!(why.contains("positions") && why.contains("u248"), "{why}");
    }

    #[test]
    fn a_heap_line_and_a_program_without_a_translation_take_the_views_as_declared() {
        // A heap line asks for hardware ray tracing alone; the translation's structures stay
        // only as far as the replacement declares them.
        assert_eq!(
            with_views(Some(&[(230, 1, 24)]), &[255, 230], &[view(0, 1, 24)], true, true),
            Ok((vec![(230, 1, 24)], vec![255, 230]))
        );
        assert_eq!(with_views(Some(&[(230, 1, 24)]), &[255, 230], &[], true, true), Ok((Vec::new(), vec![255])));
        // No translation: nothing to compare with.
        assert_eq!(with_views(None, &[255], &[view(0, 1, 24)], true, true), Ok((vec![(230, 1, 24)], vec![255, 230])));
        assert!(with_views(None, &[255], &[view(0, 1, 24)], true, false).is_err());
    }

    #[test]
    fn a_structure_the_container_binds_must_be_a_declared_view() {
        let structure = |lower, upper| Binding { kind: 4, space: 1, lower, upper, structure: true };
        let raw = Binding { kind: 4, space: 1, lower: 255, upper: 255, structure: false };
        let views = [view(0, 1, 24), view(1, 1, 8)];
        assert_eq!(undeclared_structure(&[raw, structure(230, 230), structure(231, 231)], &views), None);
        assert_eq!(undeclared_structure(&[structure(230, 231)], &views), None);
        assert_eq!(undeclared_structure(&[structure(230, 232)], &views), Some(232));
        // larp's register, and any structure without a .views file.
        assert_eq!(undeclared_structure(&[structure(248, 248)], &views), Some(248));
        assert_eq!(undeclared_structure(&[structure(230, 230)], &[]), Some(230));
        assert_eq!(undeclared_structure(&[raw], &[]), None);
        // The whole rule on the interface: declared views bind, at their registers only.
        let (tlas, srvs) = with_views(Some(&[(230, 1, 8), (231, 1, 24)]), &[230, 231], &views, false, true).expect("mapped");
        assert_eq!(tlas, [(230, 1, 24), (231, 1, 8)]);
        let declared = Declared { user_data_dwords: 12, root_cbvs: &[], root_srvs: &srvs, root_uavs: &[], static_samplers: 2 };
        assert_eq!(declared.first_missing(&[structure(230, 230), structure(231, 231)]), None);
        assert!(declared.first_missing(&[structure(232, 232)]).is_some());
    }

    /// A compute program's console layout: the tables at root parameters 0 and 1 in user-data
    /// dwords 4 and 5, two root constants at 6, and what `extra` adds.
    fn native(extra: &[darner_shader::RootParam], used: &[darner_shader::UsedResource]) -> NativeProgram {
        let param = |root, slot, user_data, sgprs| darner_shader::RootParam {
            root,
            table_offset_dwords: 0,
            sgprs,
            base_register: 0,
            user_data,
            slot,
        };
        let mut layout = vec![
            param(RootType::Table, 0, 4, 1),
            // (a second range of the same table shares its dword)
            param(RootType::Table, 0, 4, 1),
            param(RootType::Table, 1, 5, 1),
            param(RootType::Constants, 2, 6, 2),
            param(RootType::ImmediateSampler, 4, 0, 0),
        ];
        layout.extend_from_slice(extra);
        NativeProgram {
            stage: HwStage::Cs,
            wave64: false,
            vgprs: 8,
            layout,
            used: used.to_vec(),
            io: Default::default(),
            code: Vec::new(),
        }
    }

    #[test]
    fn an_interface_without_a_translation_is_the_console_layouts_and_the_files() {
        let f = parse_interface("strides\nsampler 0 00000000 00c00000 18500000 00000000\n").expect("an interface");
        let host = from_layout(&native(&[], &[]), &f).expect("an interface from the layout");
        let user: Vec<(u32, u8, RootType, u32)> = host.user_data.iter().map(|u| (u.index, u.slot, u.root, u.dword)).collect();
        assert_eq!(
            user,
            [(4, 0, RootType::Table, 0), (5, 1, RootType::Table, 0), (6, 2, RootType::Constants, 0), (7, 2, RootType::Constants, 1)]
        );
        assert_eq!(host.user_data_dwords(), 8);
        assert_eq!(host.root_srvs, [SLOT_STRIDES]);
        assert_eq!((host.samplers.len(), host.static_samplers.len()), (1, 1));
        assert!(host.dxil.is_empty() && host.ray_queries == RayQueries::default());
        // Its views are then taken as declared, and the container's bindings checked against it.
        let (tlas, srvs) = with_views(None, &host.root_srvs, &[view(0, 1, 24)], true, true).expect("declared");
        assert_eq!((tlas, srvs), (vec![(230, 1, 24)], vec![SLOT_STRIDES, 230]));

        // A root descriptor is a root view of the kind the program reads it as.
        let descriptor = darner_shader::RootParam {
            root: RootType::Descriptor,
            table_offset_dwords: 0,
            sgprs: 2,
            base_register: 0,
            user_data: 8,
            slot: 3,
        };
        let used = darner_shader::UsedResource {
            kind: ResourceType::Uav,
            root: RootType::Descriptor,
            table_offset_dwords: 0,
            lower_bound: 0,
            stride: 0,
            dwords: 2,
            user_data: 8,
            slot: 3,
        };
        let host = from_layout(&native(&[descriptor], &[used]), &Interface::default()).expect("with a root view");
        assert_eq!((host.root_cbvs.len(), host.root_srvs.len(), host.root_uavs.as_slice()), (0, 0, &[3u8][..]));
        // One the program does not read has no kind: refused. So is larp's group base.
        assert!(from_layout(&native(&[descriptor], &[]), &Interface::default()).is_err());
        let parts = parse_interface("user 7 group-base\n").expect("the line of larp");
        assert!(from_layout(&native(&[], &[]), &parts).unwrap_err().contains("SV_GroupID"));
    }
}
