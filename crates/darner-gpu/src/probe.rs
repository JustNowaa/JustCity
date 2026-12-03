//! A bench's tool: programs left out while the title runs (Nowa).
//!
//! `DARNER_LEAVE_OUT` is read once, where a pipeline is made, so what a pass
//! costs took a run of the game for each pass. `DARNER_PROBE_FILE=<file>`
//! names a text file that is read again every 300 ms; from then on the draws
//! and dispatches of every pipeline one of its lines names are dropped, until
//! the line is gone. A line is a shader hash (16 hex digits), a program's
//! name as the title's containers give it (`CS_InterpolateStrands`), the
//! beginning of names followed by `*` (`CS_PedStandardSkinning*`), or the
//! end of names after `*` (`*_ParaboloidShadows`). `#` begins a comment. One
//! session of the game then measures the card's time with and without each
//! pass, in the same scene (the card meter's lines follow a second later).
//!
//! Nothing here runs without the variable: [`out`] is one load of a flag.

use crate::pipeline::host::HostPipeline;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{OnceLock, RwLock};

/// The lines of the file as read last, and how many times it changed.
static LINES: RwLock<Vec<String>> = RwLock::new(Vec::new());
static CHANGES: AtomicU64 = AtomicU64::new(0);
/// Draws and dispatches dropped since the last report.
static DROPPED: AtomicU64 = AtomicU64::new(0);

/// Clamp passes recorded into the title's lists since the last report: of one
/// execution's records, of a window of records, of a batch of jobs.
static PASSES: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

/// A clamp pass of `kind` (0: of its own, 1: a window, 2: a batch) was recorded.
#[inline]
pub(crate) fn pass(kind: usize) {
    PASSES[kind].fetch_add(1, Relaxed);
}

/// By pipeline (its address): the change it was looked at in, and whether it
/// is left out.
static SEEN: RwLock<Option<HashMap<usize, (u64, bool)>>> = RwLock::new(None);

fn read(path: &std::path::Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    text.lines()
        .map(|l| l.split('#').next().unwrap_or("").trim().to_owned())
        .filter(|l| !l.is_empty())
        .collect()
}

/// Whether the probe is on (`DARNER_PROBE_FILE` is set); starts its reader.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let Some(path) = std::env::var_os("DARNER_PROBE_FILE").filter(|p| !p.is_empty()) else { return false };
        let path = std::path::PathBuf::from(path);
        tracing::info!(file = %path.display(), "probe: programs named in this file are left out while it names them (DARNER_PROBE_FILE)");
        let _ = std::thread::Builder::new().name("darner-probe".into()).spawn(move || {
            let mut last = Vec::new();
            let (mut said, mut frames) = (std::time::Instant::now(), crate::queue::presented());
            loop {
                if said.elapsed().as_secs() >= 5 {
                    let now = crate::queue::presented();
                    let n = now.saturating_sub(frames).max(1) as f64;
                    let p = |i: usize| PASSES[i].swap(0, Relaxed) as f64 / n;
                    tracing::info!(
                        "probe: clamp passes recorded per frame: {:.1} of their own, {:.1} of windows, {:.1} of batches; {:.1} draws or dispatches dropped per frame for the list",
                        p(0),
                        p(1),
                        p(2),
                        DROPPED.swap(0, Relaxed) as f64 / n
                    );
                    said = std::time::Instant::now();
                    frames = now;
                }
                let now = read(&path);
                if now != last {
                    *LINES.write().unwrap_or_else(|e| e.into_inner()) = now.clone();
                    let change = CHANGES.fetch_add(1, Relaxed) + 1;
                    tracing::info!(change, left_out = %now.join(" "), "probe: the list changed");
                    last = now;
                }
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
        });
        true
    })
}

fn matches(line: &str, hash: &str, name: Option<&str>) -> bool {
    if line.len() == 16 && line.bytes().all(|b| b.is_ascii_hexdigit()) {
        return line.eq_ignore_ascii_case(hash);
    }
    let Some(name) = name else { return false };
    if let Some(head) = line.strip_suffix('*') {
        name.starts_with(head)
    } else if let Some(tail) = line.strip_prefix('*') {
        name.ends_with(tail)
    } else {
        line == name
    }
}

/// Whether the draws and dispatches of `p` are dropped now.
pub(crate) fn out(p: &HostPipeline) -> bool {
    if !on() {
        return false;
    }
    let change = CHANGES.load(Relaxed);
    let key = std::ptr::from_ref(p) as usize;
    if let Some(&(at, out)) = SEEN.read().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&key))
        && at == change
    {
        if out {
            DROPPED.fetch_add(1, Relaxed);
        }
        return out;
    }
    let lines = LINES.read().unwrap_or_else(|e| e.into_inner()).clone();
    let out = !lines.is_empty()
        && p.stages.iter().any(|s| {
            let name = crate::cardmeter::program_name(&s.shader.container);
            lines.iter().any(|l| matches(l, &s.shader.hash, name.as_deref()))
        });
    SEEN.write().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(key, (change, out));
    if out {
        DROPPED.fetch_add(1, Relaxed);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn lines_name_programs_by_hash_name_head_or_tail() {
        assert!(matches("02384a60fda6f2d0", "02384a60fda6f2d0", None));
        assert!(matches("02384A60FDA6F2D0", "02384a60fda6f2d0", Some("CS_X")));
        assert!(!matches("02384a60fda6f2d1", "02384a60fda6f2d0", Some("CS_X")));
        assert!(matches("CS_InterpolateStrands", "0", Some("CS_InterpolateStrands")));
        assert!(!matches("CS_Interpolate", "0", Some("CS_InterpolateStrands")));
        assert!(matches("CS_Interpolate*", "0", Some("CS_InterpolateStrands")));
        assert!(matches("*Strands", "0", Some("CS_InterpolateStrands")));
        assert!(!matches("CS_X", "0", None));
    }
}
