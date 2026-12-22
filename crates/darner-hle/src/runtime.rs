//! Process-wide state the implementations need.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::ThreadId;

static MAIN_IMAGE_BASE: AtomicUsize = AtomicUsize::new(0);

/// Records where the title's main image is mapped. The title expects
/// `GetModuleHandle(NULL)` and friends to return this, not our own exe.
/// The remote block (`darner_gpu::remote`) is told the image's extent too:
/// the only memory its code patches may change.
pub fn set_main_image(base: usize) {
    MAIN_IMAGE_BASE.store(base, Ordering::Release);
    #[cfg(windows)]
    if base != 0 {
        let end = base as u64 + image_size(base) as u64;
        darner_gpu::remote::set_title_image(base as u64, end);
    }
    crate::image_watch::start(base);
    #[cfg(all(windows, target_arch = "x86_64"))]
    crate::title_cheats::start(base);
    #[cfg(all(windows, target_arch = "x86_64"))]
    crate::title_natives::start();
}

/// The `SizeOfImage` of the image mapped at `base`.
fn image_size(base: usize) -> usize {
    // SAFETY: a mapped image keeps its headers: `e_lfanew` at 0x3c, and the
    // 64-bit optional header's `SizeOfImage` at NT headers + 0x50.
    unsafe {
        let nt = base + ((base + 0x3c) as *const u32).read_unaligned() as usize;
        ((nt + 0x50) as *const u32).read_unaligned() as usize
    }
}

pub fn main_image() -> Option<usize> {
    match MAIN_IMAGE_BASE.load(Ordering::Acquire) {
        0 => None,
        base => Some(base),
    }
}

struct ImagePath {
    base: usize,
    path: PathBuf,
    /// `Some(thread)` while a late-loaded title DLL is still initialising on
    /// `thread`: visible there (for `GetModuleFileName`, `GetModuleHandle`,
    /// `FreeLibrary` and re-entrant `LoadLibrary` inside `DllMain`) and hidden
    /// from other threads until published.
    pending_on: Option<ThreadId>,
}

impl ImagePath {
    fn visible_to(&self, thread: ThreadId) -> bool {
        self.pending_on.is_none_or(|owner| owner == thread)
    }
}

/// Original file of each title image we mapped, by base address.
static IMAGE_PATHS: Mutex<Vec<ImagePath>> = Mutex::new(Vec::new());

fn insert_image_path(base: usize, path: &Path, pending_on: Option<ThreadId>) {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let mut paths = IMAGE_PATHS.lock().unwrap_or_else(|e| e.into_inner());
    paths.retain(|e| e.base != base);
    paths.push(ImagePath {
        base,
        path,
        pending_on,
    });
}

/// Records the file a title image was mapped from: the title asks for its
/// own path (`GetModuleFileName`) to find its data, and must not get our
/// cache copy.
pub fn set_image_path(base: usize, path: &Path) {
    insert_image_path(base, path, None);
}

/// Records the original file of a late-loaded title image while its `DllMain`
/// is running on the calling thread: visible to this thread only until
/// [`publish_images`] succeeds or [`forget_image`] rolls it back.
pub fn stage_image_path(base: usize, path: &Path) {
    insert_image_path(base, path, Some(std::thread::current().id()));
}

/// Makes staged title images visible to every thread once their `DllMain`s
/// have all succeeded.
pub fn publish_images(bases: &[usize]) {
    if bases.is_empty() {
        return;
    }
    let mut paths = IMAGE_PATHS.lock().unwrap_or_else(|e| e.into_inner());
    for entry in paths.iter_mut() {
        if bases.contains(&entry.base) {
            entry.pending_on = None;
        }
    }
}

/// Forgets a title image that was unmapped again.
pub fn forget_image(base: usize) {
    let mut paths = IMAGE_PATHS.lock().unwrap_or_else(|e| e.into_inner());
    paths.retain(|e| e.base != base);
}

pub fn image_path(base: usize) -> Option<PathBuf> {
    let me = std::thread::current().id();
    let paths = IMAGE_PATHS.lock().unwrap_or_else(|e| e.into_inner());
    paths
        .iter()
        .find(|e| e.base == base && e.visible_to(me))
        .map(|e| e.path.clone())
}

/// The title image (main image or a title DLL we mapped) that `address`
/// lies in, by each image's `SizeOfImage`. The host loader does not know
/// these images, so it cannot answer this itself.
pub fn image_containing(address: usize) -> Option<usize> {
    let me = std::thread::current().id();
    let size = image_size;
    let bases: Vec<usize> = {
        let paths = IMAGE_PATHS.lock().unwrap_or_else(|e| e.into_inner());
        paths
            .iter()
            .filter(|e| e.visible_to(me))
            .map(|e| e.base)
            .chain(main_image())
            .collect()
    };
    bases
        .into_iter()
        .find(|&base| address >= base && address - base < size(base))
}

/// The folder of the title's executable, where its DLLs are; none before
/// the main image is mapped.
pub fn title_dir() -> Option<PathBuf> {
    Some(image_path(main_image()?)?.parent()?.to_owned())
}

/// The title image whose original file is called `file` (any case).
pub fn image_named(file: &str) -> Option<usize> {
    let me = std::thread::current().id();
    let paths = IMAGE_PATHS.lock().unwrap_or_else(|e| e.into_inner());
    paths
        .iter()
        .find(|e| {
            e.visible_to(me)
                && e.path
                    .file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case(file))
        })
        .map(|e| e.base)
}

static TITLE_ARGS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

/// The arguments the title's `main` gets (those after `--`). Set once, before
/// the title starts; later calls are ignored.
pub fn set_title_args(args: Vec<String>) {
    let _ = TITLE_ARGS.set(args);
}

pub fn title_args() -> &'static [String] {
    TITLE_ARGS.get().map_or(&[], Vec::as_slice)
}

/// Maps a title DLL the title loads itself (`LoadLibrary`) and returns its
/// base; `Ok(None)` if `file` is not one of the title's DLLs.
pub type TitleDllLoader = Box<dyn Fn(&str) -> Result<Option<usize>, String> + Send + Sync>;

static TITLE_DLL_LOADER: std::sync::OnceLock<TitleDllLoader> = std::sync::OnceLock::new();

/// Set once, by whoever mapped the title (it knows the folders and the
/// resolver); later calls are ignored.
pub fn set_title_dll_loader(loader: TitleDllLoader) {
    let _ = TITLE_DLL_LOADER.set(loader);
}

pub fn load_title_dll(file: &str) -> Result<Option<usize>, String> {
    TITLE_DLL_LOADER.get().map_or(Ok(None), |load| load(file))
}

/// What the title's manifest (`MicrosoftGame.config` beside its executable)
/// says about it, and where its persistent local storage lives.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Title {
    pub id: u32,
    /// The store's product id (empty if the manifest has none).
    pub store_id: String,
    /// Persistent local storage: our folder for it and the title's quota.
    /// Game saves live beside it ([`Title::saves`]).
    pub storage: PathBuf,
    pub storage_bytes: u64,
}

impl Title {
    /// Id, store id and storage quota from the manifest (zero or empty
    /// where it has none); the storage folder is left for the caller.
    pub fn from_manifest(text: &str) -> Title {
        let elements = elements(text);
        let get = |path: &str| {
            elements
                .iter()
                .find(|(p, _)| p == path)
                .map(|(_, text)| text.as_str())
        };
        let id = get("Game/TitleId").and_then(|v| u32::from_str_radix(v, 16).ok());
        let storage_mb = get("Game/PersistentLocalStorage/SizeMB").and_then(|v| v.parse::<u64>().ok());
        Title {
            id: id.unwrap_or(0),
            store_id: get("Game/StoreId").unwrap_or_default().to_owned(),
            storage: PathBuf::new(),
            storage_bytes: storage_mb.unwrap_or(0).saturating_mul(1 << 20),
        }
    }

    /// Where game saves live: next to persistent local storage, under the
    /// data directory, never the cache.
    pub fn saves(&self) -> PathBuf {
        self.storage.with_file_name("saves")
    }

    /// Where screenshots the title takes go (`XAppCaptureTakeScreenshot`):
    /// beside the saves.
    pub fn screenshots(&self) -> PathBuf {
        self.storage.with_file_name("screenshots")
    }
}

/// The trimmed text of one element: comments inside it are skipped, not
/// treated as the end of its value. A manifest generator can write
/// `<TitleId><!-- generated -->639AA8DD</TitleId>`, which must still give
/// the title's id rather than an empty field.
fn field_text(rest: &str) -> String {
    let mut out = String::new();
    let mut rest = rest;
    loop {
        let Some(open) = rest.find('<') else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..open]);
        if rest[open..].starts_with("<!--") {
            let Some(end) = rest[open..].find("-->") else {
                break;
            };
            rest = &rest[open + end + 3..];
        } else {
            // A child element, a closing tag or anything else ends the text.
            break;
        }
    }
    out.trim().to_owned()
}

/// Each element of an XML text as its path from the root (`Game/TitleId`)
/// and its trimmed text up to the first child, the predefined entities
/// decoded; comments, CDATA sections, declarations and attributes are
/// skipped.
fn elements(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut path: Vec<&str> = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        rest = &rest[open..];
        let end = if rest.starts_with("<!--") {
            rest.find("-->").map(|e| e + 3)
        } else if rest.starts_with("<![CDATA[") {
            rest.find("]]>").map(|e| e + 3)
        } else {
            tag_end(rest)
        };
        let Some(end) = end else { break };
        let tag = &rest[1..end - 1];
        rest = &rest[end..];
        if tag.starts_with(['!', '?']) {
            continue;
        }
        if let Some(name) = tag.strip_prefix('/') {
            if let Some(at) = path.iter().rposition(|n| *n == name.trim()) {
                path.truncate(at);
            }
            continue;
        }
        let closed = tag.ends_with('/');
        let name = tag
            .trim_end_matches('/')
            .split_whitespace()
            .next()
            .unwrap_or("");
        path.push(name);
        let body = field_text(rest);
        let body = [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&apos;", "'"), ("&amp;", "&")]
            .iter()
            .fold(body, |b, (entity, c)| b.replace(entity, c));
        out.push((path.join("/"), body));
        if closed {
            path.pop();
        }
    }
    out
}

/// Where the tag that starts `text` ends, past its `>`; a `>` in a quoted
/// attribute value is part of the value (XML allows it there unescaped).
fn tag_end(text: &str) -> Option<usize> {
    let mut quote = None;
    for (at, c) in text.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(open), _) if c == open => quote = None,
            (None, '>') => return Some(at + 1),
            _ => {}
        }
    }
    None
}

static TITLE: Mutex<Option<Title>> = Mutex::new(None);

pub fn set_title(title: Title) {
    *TITLE.lock().unwrap_or_else(|e| e.into_inner()) = Some(title);
}

/// The running title; the default (id 0, no storage) until set.
pub fn title() -> Title {
    TITLE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_default()
}

/// Gives the process the console's millisecond timers. Titles pace
/// themselves with short waits (the title's audio mixer sleeps
/// about 4 ms per 5.3 ms block) and cannot tune the timer on the console;
/// a desktop process waits in 15.6 ms ticks unless it asks for finer ones,
/// and Windows 11 drops that request while the window is hidden unless the
/// process opts out. Process-wide, for the whole run.
#[cfg(windows)]
pub fn use_console_timers() {
    use windows_sys::Win32::Media::timeBeginPeriod;
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE,
        ProcessPowerThrottling, SetProcessInformation,
    };
    // Also: the system does not run this process at reduced speed (its
    // "efficiency mode": lower clock, the slow cores of a hybrid processor)
    // when its window is not the one in front, as while its owner works in
    // another window or streams. The console has eight cores alike and no
    // such mode. `DARNER_EFFICIENCY_MODE=1` leaves the system its choice.
    let execution = if efficiency_mode_kept() {
        0
    } else {
        PROCESS_POWER_THROTTLING_EXECUTION_SPEED
    };
    let keep = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION | execution,
        StateMask: 0,
    };
    // SAFETY: plain process settings; `keep` outlives the call.
    unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            (&raw const keep).cast(),
            size_of_val(&keep) as u32,
        );
        timeBeginPeriod(1);
    }
    ahead_of_other_programs();
    darner_gpu::place_process();
}

/// Whether the process and its threads leave the system's efficiency mode
/// alone (`DARNER_EFFICIENCY_MODE=1`).
#[cfg(windows)]
fn efficiency_mode_kept() -> bool {
    static KEPT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *KEPT.get_or_init(|| std::env::var_os("DARNER_EFFICIENCY_MODE").is_some_and(|v| v == "1"))
}

/// Opts the calling thread out of Windows 11 EcoQoS execution-speed
/// throttling (`SetThreadInformation(ThreadPowerThrottling)` with
/// `EXECUTION_SPEED` cleared), as [`use_console_timers`] does for the whole
/// process. `DARNER_EFFICIENCY_MODE=1` leaves the system its choice, as there.
#[cfg(windows)]
pub fn disable_thread_power_throttling() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadInformation, THREAD_POWER_THROTTLING_CURRENT_VERSION,
        THREAD_POWER_THROTTLING_EXECUTION_SPEED, THREAD_POWER_THROTTLING_STATE, ThreadPowerThrottling,
    };
    if efficiency_mode_kept() {
        return;
    }
    let keep = THREAD_POWER_THROTTLING_STATE {
        Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: 0,
    };
    // SAFETY: our own thread's pseudo-handle; `keep` outlives the call.
    let ok = unsafe {
        SetThreadInformation(
            GetCurrentThread(),
            ThreadPowerThrottling,
            (&raw const keep).cast(),
            size_of_val(&keep) as u32,
        )
    } != 0;
    if !ok {
        tracing::debug!(error = %std::io::Error::last_os_error(), "the thread's power throttling could not be turned off");
    }
}

#[cfg(not(windows))]
pub fn disable_thread_power_throttling() {}

/// Where audio workers are kept (`DARNER_AUDIO_CORES`): `fast` (the default)
/// follows the host's fast cores on a hybrid processor, `primary` picks one
/// logical processor per physical core (no SMT sibling contention), `all`
/// leaves them on every processor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AudioCores {
    Fast,
    Primary,
    All,
}

impl AudioCores {
    fn parse(value: Option<&str>) -> Self {
        match value.map(str::trim) {
            Some("primary") => Self::Primary,
            Some("all") => Self::All,
            _ => Self::Fast,
        }
    }

    #[cfg(windows)]
    fn get() -> Self {
        static POLICY: std::sync::OnceLock<AudioCores> = std::sync::OnceLock::new();
        *POLICY.get_or_init(|| {
            let raw = std::env::var("DARNER_AUDIO_CORES").ok();
            let policy = Self::parse(raw.as_deref());
            if let Some(value) = raw
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty() && !matches!(*v, "fast" | "primary" | "all"))
            {
                tracing::warn!(value, "audio: unknown DARNER_AUDIO_CORES, using fast (fast, primary or all)");
            }
            policy
        })
    }
}

/// The CPU set ids an audio worker is kept on: the host's fast cores on a
/// hybrid processor, or one logical processor per physical core for
/// `primary`; empty when every core is alike (`fast`) or the policy is `all`.
fn audio_core_ids(sets: &[(u32, u8, u8, u8)], policy: AudioCores) -> Vec<u32> {
    if policy == AudioCores::All || sets.is_empty() {
        return Vec::new();
    }
    let best = sets.iter().map(|set| set.1).max().unwrap_or(0);
    let fast: Vec<&(u32, u8, u8, u8)> = sets.iter().filter(|set| set.1 == best).collect();
    let hybrid = fast.len() < sets.len();
    let chosen: Vec<&(u32, u8, u8, u8)> = match policy {
        AudioCores::Fast => {
            if !hybrid {
                return Vec::new();
            }
            fast
        }
        AudioCores::Primary => {
            let pool: Vec<&(u32, u8, u8, u8)> = if hybrid { fast } else { sets.iter().collect() };
            let mut by_core = std::collections::BTreeMap::<u8, &(u32, u8, u8, u8)>::new();
            for set in pool {
                by_core
                    .entry(set.3)
                    .and_modify(|kept| {
                        if set.2 < kept.2 {
                            *kept = set;
                        }
                    })
                    .or_insert(set);
            }
            by_core.into_values().collect()
        }
        AudioCores::All => unreachable!(),
    };
    chosen.into_iter().map(|set| set.0).collect()
}

/// Keeps the calling audio worker on the fast cores (`DARNER_AUDIO_CORES`).
/// Mirrors `darner_gpu::cores::keep_on_fast_cores`, which is not reachable
/// from this crate (private module).
#[cfg(windows)]
pub fn keep_audio_on_fast_cores(what: &str) {
    use windows_sys::Win32::System::SystemInformation::{GetSystemCpuSetInformation, SYSTEM_CPU_SET_INFORMATION};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetCurrentThread, SetThreadSelectedCpuSets};
    let policy = AudioCores::get();
    if policy == AudioCores::All {
        return;
    }
    let mut bytes = 0u32;
    // SAFETY: a size query, then the call into a buffer of that size.
    unsafe { GetSystemCpuSetInformation(std::ptr::null_mut(), 0, &mut bytes, GetCurrentProcess(), 0) };
    let mut buffer = vec![0u64; (bytes as usize).div_ceil(8).max(1)];
    // SAFETY: as above; the buffer holds `bytes` bytes, aligned for the records.
    let ok = unsafe { GetSystemCpuSetInformation(buffer.as_mut_ptr().cast(), bytes, &mut bytes, GetCurrentProcess(), 0) };
    let mut sets = Vec::new();
    let mut at = 0usize;
    while ok != 0 && at + size_of::<SYSTEM_CPU_SET_INFORMATION>() <= bytes as usize {
        // SAFETY: a record inside the buffer; each says its own size.
        let info = unsafe { &*(buffer.as_ptr().cast::<u8>().add(at).cast::<SYSTEM_CPU_SET_INFORMATION>()) };
        if info.Size == 0 {
            break;
        }
        // SAFETY: the record's type is CpuSet (the only one there is).
        let set = unsafe { &info.Anonymous.CpuSet };
        if set.Group == 0 {
            sets.push((set.Id, set.EfficiencyClass, set.LogicalProcessorIndex, set.CoreIndex));
        }
        at += info.Size as usize;
    }
    let ids = audio_core_ids(&sets, policy);
    if ids.is_empty() {
        return;
    }
    // SAFETY: our own thread and a list of the system's own set ids.
    if unsafe { SetThreadSelectedCpuSets(GetCurrentThread(), ids.as_ptr(), ids.len() as u32) } == 0 {
        tracing::warn!(what, error = %std::io::Error::last_os_error(), "audio: the thread could not be kept on the fast cores");
    } else {
        tracing::info!(what, cores = ids.len(), of = sets.len(), ?policy, "audio: worker kept on the fast cores (DARNER_AUDIO_CORES)");
    }
}

#[cfg(not(windows))]
pub fn keep_audio_on_fast_cores(_what: &str) {}

/// The title's streaming thread runs below normal priority (on the console
/// nobody else wants its core) and does all of the title's loading: a
/// program that keeps the processors busy at normal priority (a build, a
/// virus scan) starved it, loading took 40 to 60 s instead of 28 to 33, and
/// the opening ran without the models that were to be there (runs cpu-1,
/// play-1125-0203). The process runs above normal, as long as it runs.
/// `DARNER_PROCESS_PRIORITY=normal`: as it was started.
#[cfg(windows)]
fn ahead_of_other_programs() {
    use windows_sys::Win32::System::Threading::{ABOVE_NORMAL_PRIORITY_CLASS, GetCurrentProcess, SetPriorityClass};
    if std::env::var_os("DARNER_PROCESS_PRIORITY").is_some_and(|v| v == "normal" || v == "0") {
        return;
    }
    // SAFETY: a plain process setting.
    let set = unsafe { SetPriorityClass(GetCurrentProcess(), ABOVE_NORMAL_PRIORITY_CLASS) } != 0;
    tracing::info!(set, "the process runs above normal priority (DARNER_PROCESS_PRIORITY=normal: not)");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quoted_angle_bracket_does_not_end_its_tag() {
        let text = "<Game><ShellVisuals DefaultDisplayName=\"A > B\" Description='x>y'/>\
                    <TitleId>639AA8DD</TitleId>\
                    <PersistentLocalStorage><SizeMB>64</SizeMB></PersistentLocalStorage></Game>";
        let t = Title::from_manifest(text);
        assert_eq!((t.id, t.storage_bytes), (0x639A_A8DD, 64 << 20));
    }

    #[test]
    fn reads_title_id_store_id_and_storage_quota() {
        let text = "\u{feff}<?xml version=\"1.0\"?>\n<Game configVersion=\"1\">\
                    <!-- <TitleId>00000000</TitleId> -->\
                    <Identity Name=\"x\"/>\n  <TitleId>639AA8DD</TitleId>\n\
                    <![CDATA[ <TitleId>1</TitleId> ]]>                    <StoreId>9&amp;C</StoreId><Other><SizeMB>7</SizeMB></Other>\
                    <PersistentLocalStorage>\n  <SizeMB>1024</SizeMB> <!-- c -->\n\
                    </PersistentLocalStorage></Game>";
        let t = Title::from_manifest(text);
        assert_eq!((t.id, t.storage_bytes), (0x639A_A8DD, 1024 << 20));
        assert_eq!(t.store_id, "9&C");
        assert_eq!(Title::from_manifest("").storage_bytes, 0);
    }

    #[test]
    fn storage_quota_conversion_saturates_instead_of_wrapping() {
        let text = format!(
            "<Game><PersistentLocalStorage><SizeMB>{}</SizeMB></PersistentLocalStorage></Game>",
            u64::MAX
        );
        assert_eq!(Title::from_manifest(&text).storage_bytes, u64::MAX);
    }

    #[test]
    fn inline_comments_do_not_truncate_a_field() {
        let text = "<Game>\
            <TitleId><!-- generated -->639AA8DD</TitleId>\
            <StoreId>9&amp;<!-- keep -->C</StoreId>\
            <PersistentLocalStorage><SizeMB><!-- n -->1024</SizeMB></PersistentLocalStorage>\
            </Game>";
        let t = Title::from_manifest(text);
        assert_eq!(t.id, 0x639A_A8DD);
        assert_eq!(t.store_id, "9&C");
        assert_eq!(t.storage_bytes, 1024 << 20);
    }

    #[test]
    fn staged_images_are_thread_private_until_published_or_forgotten() {
        let base_a = 0x7000_0001_0000usize;
        let base_b = 0x7000_0002_0000usize;
        let name_a = "staged_visibility_a.dll";
        let name_b = "staged_visibility_b.dll";

        stage_image_path(base_a, Path::new(name_a));
        stage_image_path(base_b, Path::new(name_b));

        // The staging thread sees both entries.
        assert_eq!(image_named(name_a), Some(base_a));
        assert_eq!(image_named(name_b), Some(base_b));
        assert!(image_path(base_a).is_some());
        assert!(image_path(base_b).is_some());

        // Another thread sees neither while they are staged.
        let other_before = std::thread::spawn(move || {
            (
                image_named(name_a),
                image_named(name_b),
                image_path(base_a).is_some(),
                image_path(base_b).is_some(),
            )
        })
        .join()
        .unwrap();
        assert_eq!(other_before, (None, None, false, false));

        // Publishing only `base_b` leaves `base_a` private to the staging thread.
        publish_images(&[base_b]);
        let other_mid = std::thread::spawn(move || {
            (
                image_named(name_a),
                image_named(name_b),
                image_path(base_a).is_some(),
                image_path(base_b).is_some(),
            )
        })
        .join()
        .unwrap();
        assert_eq!(other_mid, (None, Some(base_b), false, true));

        // Forgetting `base_a` drops it without ever exposing it to other threads.
        forget_image(base_a);
        assert_eq!(image_named(name_a), None);
        assert_eq!(image_path(base_a), None);

        forget_image(base_b);
        assert_eq!(image_named(name_b), None);
        assert_eq!(image_path(base_b), None);
    }

    #[test]
    fn audio_core_policy_parses_fast_primary_and_all() {
        assert_eq!(AudioCores::parse(None), AudioCores::Fast);
        assert_eq!(AudioCores::parse(Some("")), AudioCores::Fast);
        assert_eq!(AudioCores::parse(Some(" fast ")), AudioCores::Fast);
        assert_eq!(AudioCores::parse(Some("primary")), AudioCores::Primary);
        assert_eq!(AudioCores::parse(Some("all")), AudioCores::All);
        assert_eq!(AudioCores::parse(Some("bogus")), AudioCores::Fast);
    }

    #[test]
    fn audio_core_ids_follow_the_fast_class_or_one_logical_per_core() {
        // 4 fast cores with SMT (8 logical) and 4 slow E-cores (8 logical).
        let mut sets = Vec::new();
        for core in 0..4u8 {
            sets.push((256 + u32::from(core) * 2, 1u8, core * 2, core));
            sets.push((256 + u32::from(core) * 2 + 1, 1u8, core * 2 + 1, core));
        }
        for core in 4..8u8 {
            sets.push((256 + u32::from(core) * 2, 0u8, core * 2, core));
            sets.push((256 + u32::from(core) * 2 + 1, 0u8, core * 2 + 1, core));
        }
        let fast = audio_core_ids(&sets, AudioCores::Fast);
        assert_eq!(fast.len(), 8);
        assert!(fast.iter().all(|id| (256..264).contains(id)));
        assert_eq!(audio_core_ids(&sets, AudioCores::Primary), vec![256, 258, 260, 262]);
        assert!(audio_core_ids(&sets, AudioCores::All).is_empty());
        // Homogeneous host: fast binds nothing, primary still avoids SMT siblings.
        let alike: Vec<_> = sets.iter().filter(|set| set.1 == 1).copied().collect();
        assert!(audio_core_ids(&alike, AudioCores::Fast).is_empty());
        assert_eq!(audio_core_ids(&alike, AudioCores::Primary), vec![256, 258, 260, 262]);
    }
}
