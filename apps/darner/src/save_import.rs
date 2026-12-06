//! JustCity: the launcher's save import ("Kayıt aktar").
//!
//! The player picks where a save of the game is: the folder of another install of this
//! program or of another layer that keeps the saves the same way (a home, its `data`, the
//! title's folder in it, the `saves` in that, a player's folder or the folder with the save
//! containers), or a zip the F1 menu's EXPORT SAVE wrote. The save containers found are put
//! in place with the F1 menu's own import (`darner_hle::save_share`): the save there now is
//! zipped first, into `save-backups` beside it, and the player's game settings (the
//! `SettingsProfileSettings` container) are kept.
//!
//! Only the save containers are taken (`saves`): a layer's persistent local storage is left
//! where it is, as nothing here knows another layer's to be laid out as ours. Nothing is
//! converted: a folder that is not laid out as [`find`] knows is refused, and so is another
//! title's save. Nothing is written outside the title's folder of this home's data.

use std::io;
use std::path::{Path, PathBuf};

/// The title's folder in the data folder: its id, as `run` names it (`{:08X}`).
pub(crate) const TITLE: &str = "7952987A";
/// The save containers' part of the title's folder.
pub(crate) const SAVES: &str = "saves";
/// Where the save an import replaces is zipped to, in the title's folder.
pub(crate) const BACKUPS: &str = "save-backups";
/// The game's own settings: a container the import leaves out (`save_share`).
const SETTINGS: &str = "SettingsProfileSettings";

/// The one player's folder in `saves` (`xgamesave`).
fn user() -> String {
    format!("{:016X}", darner_hle::modules::xuser::XUID)
}

/// The title's folder in a player's: its service configuration id.
fn scid() -> String {
    format!("00000000-0000-0000-0000-0000{}", TITLE.to_ascii_lowercase())
}

/// Why nothing was imported.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Problem {
    /// No save of the game where the player pointed.
    NoSave,
    /// A save, of another title (its folder's name).
    OtherTitle(String),
    /// The saves of several players, none of them ours.
    ManyPlayers,
    /// One save container alone: the folder above it is what is imported.
    OneContainer,
    /// A file that is not a zip.
    NotAZip,
    /// This home's own save.
    Own,
    /// Reading, copying or putting in place failed.
    Failed(String),
}

impl From<io::Error> for Problem {
    fn from(e: io::Error) -> Problem {
        Problem::Failed(e.to_string())
    }
}

/// What was found where the player pointed.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Source {
    /// A zip, for `save_share` to read.
    Zip(PathBuf),
    /// The folder that holds the save containers.
    Containers(PathBuf),
}

/// What an import did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Done {
    /// Containers, files and bytes copied; nothing counted for a zip.
    pub(crate) copied: Option<(usize, usize, u64)>,
    /// The zip of the save that was replaced; `None` when there was none.
    pub(crate) backup: Option<PathBuf>,
}

/// The folders in `dir`, by name.
fn dirs(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut found: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| Some((e.file_name().into_string().ok()?, e.path())))
        .collect();
    found.sort();
    found
}

fn hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A container's folder is named `<name>~<16 hex digits>` (`xgamesave::container_dir`).
fn container_name(name: &str) -> bool {
    name.split_once('~').is_some_and(|(kind, id)| !kind.is_empty() && hex(id, 16))
}

/// A committed version is in `dir`: a folder `v<N>` with its `manifest`.
fn has_version(dir: &Path) -> bool {
    dirs(dir).iter().any(|(name, path)| {
        name.strip_prefix('v').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) && path.join("manifest").is_file()
    })
}

/// The save containers in `dir`.
fn containers(dir: &Path) -> Vec<(String, PathBuf)> {
    dirs(dir).into_iter().filter(|(name, path)| container_name(name) && has_version(path)).collect()
}

/// The containers' folder in a player's folder: the title's, by its name.
fn in_user(dir: &Path) -> Result<PathBuf, Problem> {
    let titles: Vec<(String, PathBuf)> = dirs(dir).into_iter().filter(|(_, path)| !containers(path).is_empty()).collect();
    match titles.iter().find(|(name, _)| name.eq_ignore_ascii_case(&scid())) {
        Some((_, path)) => Ok(path.clone()),
        None => Err(titles.first().map_or(Problem::NoSave, |(name, _)| Problem::OtherTitle(name.clone()))),
    }
}

/// The containers' folder in a `saves` folder: our player's, or the only player's there.
fn in_saves(dir: &Path) -> Result<PathBuf, Problem> {
    let players: Vec<(String, PathBuf)> = dirs(dir).into_iter().filter(|(name, _)| hex(name, 16)).collect();
    if let Some((_, path)) = players.iter().find(|(name, _)| name.eq_ignore_ascii_case(&user())) {
        return in_user(path);
    }
    match players.as_slice() {
        [] => Err(Problem::NoSave),
        [(_, path)] => in_user(path),
        _ => Err(Problem::ManyPlayers),
    }
}

/// The save where the player pointed: `picked` itself from the inside out (the containers'
/// folder, a player's, `saves`), then the folders that hold a `saves` (the title's, a data
/// folder, a home or another layer's folder with its `data`).
pub(crate) fn find(picked: &Path) -> Result<Source, Problem> {
    if picked.is_file() {
        let zip = picked.extension().is_some_and(|x| x.eq_ignore_ascii_case("zip"));
        return if zip { Ok(Source::Zip(picked.to_path_buf())) } else { Err(Problem::NotAZip) };
    }
    if !picked.is_dir() {
        return Err(Problem::NoSave);
    }
    let name = picked.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if container_name(&name) && has_version(picked) {
        return Err(Problem::OneContainer);
    }
    if !containers(picked).is_empty() {
        // (Its name tells the title where it is one of a service configuration.)
        let other = name.len() == 36 && name.starts_with("00000000-0000-0000-0000-0000") && !name.eq_ignore_ascii_case(&scid());
        return if other { Err(Problem::OtherTitle(name)) } else { Ok(Source::Containers(picked.to_path_buf())) };
    }
    let inside = dirs(picked);
    if inside.iter().any(|(_, path)| !containers(path).is_empty()) {
        return in_user(picked).map(Source::Containers);
    }
    if inside.iter().any(|(name, path)| hex(name, 16) && dirs(path).iter().any(|(_, title)| !containers(title).is_empty())) {
        return in_saves(picked).map(Source::Containers);
    }
    for root in [picked.to_path_buf(), picked.join(TITLE), picked.join("data").join(TITLE)] {
        if root.join(SAVES).is_dir() {
            return in_saves(&root.join(SAVES)).map(Source::Containers);
        }
    }
    // Only another title's folder has saves there: said, by its id.
    let other = [picked.to_path_buf(), picked.join("data")]
        .iter()
        .flat_map(|base| dirs(base))
        .find(|(name, path)| hex(name, 8) && path.join(SAVES).is_dir())
        .map(|(name, _)| name);
    Err(other.map_or(Problem::NoSave, Problem::OtherTitle))
}

/// The files under `dir` and their bytes.
fn count(dir: &Path) -> io::Result<(usize, u64)> {
    let (mut files, mut bytes) = (0, 0);
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            let (f, b) = count(&entry.path())?;
            (files, bytes) = (files + f, bytes + b);
        } else {
            (files, bytes) = (files + 1, bytes + entry.metadata()?.len());
        }
    }
    Ok((files, bytes))
}

fn copy_dir(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// The containers an import takes from `from`: all but the game's settings.
fn taken(from: &Path) -> Vec<(String, PathBuf)> {
    containers(from).into_iter().filter(|(name, _)| !name.starts_with(SETTINGS)).collect()
}

/// `path` is in `dir` (both as the file system names them).
fn within(path: &Path, dir: &Path) -> bool {
    match (std::fs::canonicalize(path), std::fs::canonicalize(dir)) {
        (Ok(path), Ok(dir)) => path.starts_with(dir),
        _ => false,
    }
}

/// A new folder of ours in `data` for the copy an import is staged from; removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(data: &Path) -> io::Result<Scratch> {
        for n in 0..100 {
            let dir = data.join(format!("launcher-import-{}-{n}", std::process::id()));
            match std::fs::create_dir(&dir) {
                Ok(()) => return Ok(Scratch(dir)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::new(io::ErrorKind::AlreadyExists, "no free folder to stage the import in"))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Imports the save at `picked` into `data` (the title's folder of the data folder). The save
/// there is zipped into `data\save-backups` first; the game's settings there are kept.
pub(crate) fn import(data: &Path, picked: &Path) -> Result<Done, Problem> {
    import_at(data, picked, &darner_hle::save_share::stamp())
}

/// [`import`], the backup named with `stamp` (the time).
fn import_at(data: &Path, picked: &Path, stamp: &str) -> Result<Done, Problem> {
    let source = find(picked)?;
    let had = data.join(SAVES).is_dir();
    let share = data.join(BACKUPS);
    let copied = match &source {
        Source::Zip(zip) => {
            let (Some(folder), Some(name)) = (zip.parent(), zip.file_name().and_then(|n| n.to_str())) else {
                return Err(Problem::NotAZip);
            };
            std::fs::create_dir_all(data)?;
            darner_hle::save_share::stage(data, folder, name)?;
            None
        }
        Source::Containers(from) => {
            if within(from, data) {
                return Err(Problem::Own);
            }
            let taken = taken(from);
            if taken.is_empty() {
                return Err(Problem::NoSave);
            }
            std::fs::create_dir_all(data)?;
            // Laid out as this program reads it, in a folder of ours that goes when done.
            let scratch = Scratch::new(data)?;
            let to = scratch.0.join("save").join(SAVES).join(user()).join(scid());
            let (mut files, mut bytes) = (0, 0);
            for (name, path) in &taken {
                copy_dir(path, &to.join(name))?;
                let (f, b) = count(path)?;
                (files, bytes) = (files + f, bytes + b);
            }
            darner_hle::save_share::stage(data, &scratch.0, "save")?;
            Some((taken.len(), files, bytes))
        }
    };
    let backup = darner_hle::save_share::apply(data, &share, stamp)?;
    Ok(Done { copied, backup: backup.filter(|_| had) })
}

/// The title's folder of this home's data folder: where the game's saves are read.
pub(crate) fn data() -> Option<PathBuf> {
    let dir = darner_core::Config::load()
        .ok()
        .map(|cfg| cfg.data_dir)
        .or_else(|| Some(darner_core::config::home_override()?.join("data")))?;
    Some(dir.join(TITLE))
}

/// What an import did or why it did not, for the window.
pub(crate) fn said(result: &Result<Done, Problem>, data: &Path) -> String {
    let turkish = crate::lang::turkish();
    match result {
        Ok(done) => {
            let what = match done.copied {
                Some((containers, files, bytes)) if turkish => format!("Kayıt aktarıldı: {containers} kayıt kabı, {files} dosya, {:.1} MB.", bytes as f64 / 1e6),
                Some((containers, files, bytes)) => format!("Save imported: {containers} save containers, {files} files, {:.1} MB.", bytes as f64 / 1e6),
                None if turkish => "Kayıt zip dosyasından aktarıldı.".to_owned(),
                None => "Save imported from the zip.".to_owned(),
            };
            let kept = match (&done.backup, turkish) {
                (Some(backup), true) => format!(" Eski kaydın yedeği: {}", backup.display()),
                (Some(backup), false) => format!(" The save it replaced is kept at: {}", backup.display()),
                (None, true) => format!(" Burada daha önce kayıt yoktu. Yeri: {}", data.join(SAVES).display()),
                (None, false) => format!(" There was no save here before. It is at: {}", data.join(SAVES).display()),
            };
            let settings = if turkish { " Oyun ayarların aynı kaldı." } else { " Your game settings were kept." };
            format!("{what}{kept}{settings}")
        }
        Err(problem) => match (problem, turkish) {
            (Problem::NoSave, true) => "Aktarılmadı: seçtiğin yerde bu oyunun kaydı bulunamadı. Diğer kurulumun klasörünü, onun data ya da saves klasörünü, ya da F1 menüsünün verdiği zip dosyasını seç.".to_owned(),
            (Problem::NoSave, false) => "Not imported: no save of this game was found there. Pick the other install's folder, its data or saves folder, or a zip the F1 menu exported.".to_owned(),
            (Problem::OtherTitle(name), true) => format!("Aktarılmadı: oradaki kayıt başka bir oyunun ({name})."),
            (Problem::OtherTitle(name), false) => format!("Not imported: the save there is another game's ({name})."),
            (Problem::ManyPlayers, true) => "Aktarılmadı: orada birden çok oyuncunun kaydı var. saves klasörünün içinden aktarmak istediğin oyuncunun klasörünü seç.".to_owned(),
            (Problem::ManyPlayers, false) => "Not imported: several players' saves are there. Pick the folder of the one to import, inside saves.".to_owned(),
            (Problem::OneContainer, true) => "Aktarılmadı: tek bir kayıt kabı seçtin. Bir üstündeki klasörü seç (bütün kayıt birlikte aktarılır).".to_owned(),
            (Problem::OneContainer, false) => "Not imported: that is one save container. Pick the folder above it (the whole save is imported together).".to_owned(),
            (Problem::NotAZip, true) => "Aktarılmadı: bir klasör ya da zip dosyası seç.".to_owned(),
            (Problem::NotAZip, false) => "Not imported: pick a folder or a zip file.".to_owned(),
            (Problem::Own, true) => "Aktarılmadı: bu zaten JustCity'nin kendi kaydı. Başka bir kurulumun kaydını seç.".to_owned(),
            (Problem::Own, false) => "Not imported: that is JustCity's own save. Pick another install's.".to_owned(),
            (Problem::Failed(why), true) => format!("Aktarılamadı: {why}. Mevcut kaydına dokunulmadı."),
            (Problem::Failed(why), false) => format!("The import failed: {why}. Your own save was left as it was."),
        },
    }
}

/// Windows' dialog for a folder or a file; what the player picked.
#[cfg(windows)]
pub(crate) fn pick(owner: usize) -> Option<PathBuf> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStringExt;
    #[repr(C)]
    struct BrowseInfo {
        owner: *mut c_void,
        root: *const c_void,
        display_name: *mut u16,
        title: *const u16,
        flags: u32,
        callback: *const c_void,
        param: isize,
        image: i32,
    }
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHBrowseForFolderW(info: *const BrowseInfo) -> *mut c_void;
        fn SHGetPathFromIDListEx(list: *const c_void, path: *mut u16, len: u32, options: u32) -> i32;
    }
    #[link(name = "ole32")]
    unsafe extern "system" {
        fn OleInitialize(reserved: *mut c_void) -> i32;
        fn OleUninitialize();
        fn CoTaskMemFree(block: *mut c_void);
    }
    /// The dialog that can be sized, with files as well as folders, and no "new folder".
    const NEW_STYLE: u32 = 0x40;
    const FILES_TOO: u32 = 0x4000;
    const NO_NEW_FOLDER: u32 = 0x200;
    let title: Vec<u16> = crate::lang::t(
        "Kaydın olduğu yeri seç: diğer kurulumun klasörü (ya da içindeki data / saves klasörü), ya da F1 menüsünün verdiği zip dosyası.",
        "Pick where the save is: the other install's folder (or the data / saves folder in it), or a zip the F1 menu exported.",
    )
    .encode_utf16()
    .chain(Some(0))
    .collect();
    let mut name = [0u16; 260];
    let mut path = vec![0u16; 2048];
    // SAFETY: the shell's dialog on this thread (the window's), with buffers of ours of the
    // sizes it is told; the list it returns is freed as its documentation says.
    unsafe {
        // The new dialog needs OLE on the thread; without it the old one is shown.
        let ole = OleInitialize(std::ptr::null_mut()) >= 0;
        let info = BrowseInfo {
            owner: owner as *mut c_void,
            root: std::ptr::null(),
            display_name: name.as_mut_ptr(),
            title: title.as_ptr(),
            flags: FILES_TOO | NO_NEW_FOLDER | if ole { NEW_STYLE } else { 0 },
            callback: std::ptr::null(),
            param: 0,
            image: 0,
        };
        let list = SHBrowseForFolderW(&info);
        let got = !list.is_null() && SHGetPathFromIDListEx(list, path.as_mut_ptr(), path.len() as u32, 0) != 0;
        if !list.is_null() {
            CoTaskMemFree(list);
        }
        if ole {
            OleUninitialize();
        }
        if !got {
            return None;
        }
    }
    let len = path.iter().position(|c| *c == 0).unwrap_or(path.len());
    (len > 0).then(|| PathBuf::from(std::ffi::OsString::from_wide(&path[..len])))
}

#[cfg(not(windows))]
pub(crate) fn pick(_owner: usize) -> Option<PathBuf> {
    None
}

/// Opens `dir` in Windows' file explorer; false when it is not there.
pub(crate) fn open(dir: &Path) -> bool {
    dir.is_dir() && std::process::Command::new("explorer.exe").arg(dir).spawn().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap_or_else(|e| format!("({e})"))
    }

    /// A container with one committed version, in `dir`.
    fn container(dir: &Path, name: &str, version: u32, text: &str) {
        put(&dir.join(name).join(format!("v{version}")).join("manifest"), "names");
        put(&dir.join(name).join(format!("v{version}")).join("0"), text);
    }

    /// Another layer's folder as it keeps the game's saves: `data\<title>\saves\<player>\<scid>`.
    fn layer(root: &Path, text: &str) -> PathBuf {
        let title = root.join("data").join(TITLE);
        let to = title.join(SAVES).join(user()).join(scid());
        container(&to, "Player~333dc56ddffd8ea0", 4, text);
        container(&to, "SARC0015~f3ad35e1a05a7da0", 1, text);
        container(&to, "SettingsProfileSettings~0b4e25fca06268d0", 1, "their settings");
        put(&title.join("storage").join("settings").join("settings.xml"), "their storage");
        to
    }

    #[test]
    fn the_save_is_found_from_every_folder_around_it() {
        let dir = tempfile::tempdir().unwrap();
        let containers = layer(dir.path(), "a");
        let title = dir.path().join("data").join(TITLE);
        let user_dir = title.join(SAVES).join(user());
        for picked in [dir.path().to_path_buf(), dir.path().join("data"), title.clone(), title.join(SAVES), user_dir, containers.clone()] {
            assert_eq!(find(&picked), Ok(Source::Containers(containers.clone())), "{}", picked.display());
        }
        assert_eq!(find(&containers.join("Player~333dc56ddffd8ea0")), Err(Problem::OneContainer));
        assert_eq!(find(&title.join("storage")), Err(Problem::NoSave));
        assert_eq!(find(&dir.path().join("none")), Err(Problem::NoSave));
        put(&dir.path().join("notes.txt"), "x");
        assert_eq!(find(&dir.path().join("notes.txt")), Err(Problem::NotAZip));
        put(&dir.path().join("save.ZIP"), "x");
        assert_eq!(find(&dir.path().join("save.ZIP")), Ok(Source::Zip(dir.path().join("save.ZIP"))));
    }

    #[test]
    fn another_titles_save_and_a_folder_without_one_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("data").join("12345678").join(SAVES).join(user()).join("00000000-0000-0000-0000-000012345678");
        container(&other, "Player~333dc56ddffd8ea0", 1, "x");
        assert_eq!(find(dir.path()), Err(Problem::OtherTitle("12345678".to_owned())));
        assert_eq!(find(&dir.path().join("data")), Err(Problem::OtherTitle("12345678".to_owned())));
        let scid_name = "00000000-0000-0000-0000-000012345678".to_owned();
        assert_eq!(find(other.parent().unwrap()), Err(Problem::OtherTitle(scid_name.clone())));
        assert_eq!(find(&other), Err(Problem::OtherTitle(scid_name)));
        // A folder named as a container with no committed version in it is no save.
        let empty = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(empty.path().join("Player~333dc56ddffd8ea0").join("v1.new")).unwrap();
        assert_eq!(find(empty.path()), Err(Problem::NoSave));
        let data = tempfile::tempdir().unwrap();
        assert_eq!(import(&data.path().join(TITLE), empty.path()), Err(Problem::NoSave));
        assert!(!data.path().join(TITLE).exists(), "nothing is made for an import that is refused");
    }

    #[test]
    fn another_players_folder_is_read_when_it_is_the_only_one() {
        let dir = tempfile::tempdir().unwrap();
        let saves = dir.path().join(SAVES);
        let theirs = saves.join("0009000000000ABC").join(scid());
        container(&theirs, "Player~333dc56ddffd8ea0", 2, "x");
        assert_eq!(find(&saves), Ok(Source::Containers(theirs.clone())));
        container(&saves.join("0009000000000DEF").join(scid()), "Player~333dc56ddffd8ea0", 2, "y");
        assert_eq!(find(&saves), Err(Problem::ManyPlayers));
        assert_eq!(find(&saves.join("0009000000000ABC")), Ok(Source::Containers(theirs)));
        let ours = saves.join(user()).join(scid());
        container(&ours, "Player~333dc56ddffd8ea0", 2, "z");
        assert_eq!(find(&saves), Ok(Source::Containers(ours)));
    }

    #[test]
    fn an_import_replaces_the_save_keeps_the_settings_and_zips_the_old_one() {
        let (home, theirs) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let data = home.path().join("data").join(TITLE);
        let mine = data.join(SAVES).join(user()).join(scid());
        container(&mine, "Player~333dc56ddffd8ea0", 128, "my save");
        container(&mine, "SARC0000~f3a9b4e1a0576c96", 1, "my other save");
        container(&mine, "SettingsProfileSettings~0b4e25fca06268d0", 4, "my settings");
        put(&data.join("storage").join("mine"), "my storage");
        // Another player's folder there, of a layer with another player id.
        let from = theirs.path().join("data").join(TITLE).join(SAVES).join("0009000000000ABC").join(scid());
        container(&from, "Player~333dc56ddffd8ea0", 4, "their save");
        container(&from, "SettingsProfileSettings~0b4e25fca06268d0", 1, "their settings");
        put(&theirs.path().join("data").join(TITLE).join("storage").join("theirs"), "their storage");

        let done = import_at(&data, theirs.path(), "first").unwrap();
        assert_eq!(done.copied, Some((1, 2, "names".len() as u64 + "their save".len() as u64)));
        assert_eq!(read(&mine.join("Player~333dc56ddffd8ea0").join("v4").join("0")), "their save");
        assert!(!mine.join("Player~333dc56ddffd8ea0").join("v128").exists(), "the old version is not mixed in");
        assert!(!mine.join("SARC0000~f3a9b4e1a0576c96").exists(), "the save is replaced whole");
        assert_eq!(read(&mine.join("SettingsProfileSettings~0b4e25fca06268d0").join("v4").join("0")), "my settings");
        assert_eq!(read(&data.join("storage").join("mine")), "my storage");
        assert!(!data.join("storage").join("theirs").exists(), "another layer's storage is not taken");
        assert!(!data.join(SAVES).join("0009000000000ABC").exists(), "the save is put under this program's player");
        let backup = done.backup.unwrap();
        assert!(backup.starts_with(data.join(BACKUPS)) && backup.extension().is_some_and(|x| x == "zip"), "{}", backup.display());
        // Nothing of the import's is left beside the save, and the source is as it was.
        let left: Vec<String> = dirs(&data).into_iter().map(|(name, _)| name).collect();
        assert_eq!(left, [BACKUPS, SAVES, "storage"]);
        assert_eq!(read(&from.join("Player~333dc56ddffd8ea0").join("v4").join("0")), "their save");

        // The zip of the old save brings it back.
        let again = import_at(&data, &backup, "later").unwrap();
        assert_eq!(again.copied, None);
        assert_eq!(read(&mine.join("Player~333dc56ddffd8ea0").join("v128").join("0")), "my save");
        assert_eq!(read(&mine.join("SARC0000~f3a9b4e1a0576c96").join("v1").join("0")), "my other save");
        assert_eq!(read(&mine.join("SettingsProfileSettings~0b4e25fca06268d0").join("v4").join("0")), "my settings");
    }

    #[test]
    fn a_first_import_has_no_backup_and_ones_own_save_is_not_imported() {
        let (home, theirs) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let data = home.path().join("data").join(TITLE);
        layer(theirs.path(), "their save");
        let done = import(&data, &theirs.path().join("data")).unwrap();
        assert_eq!(done.backup, None);
        assert_eq!(done.copied.map(|c| c.0), Some(2));
        let mine = data.join(SAVES).join(user()).join(scid());
        assert_eq!(read(&mine.join("Player~333dc56ddffd8ea0").join("v4").join("0")), "their save");
        assert!(!mine.join("SettingsProfileSettings~0b4e25fca06268d0").exists(), "their settings are not taken");
        assert!(!data.join("storage").exists());
        for own in [home.path().to_path_buf(), data.clone(), data.join(SAVES), mine.clone()] {
            assert_eq!(import(&data, &own), Err(Problem::Own), "{}", own.display());
        }
        assert_eq!(read(&mine.join("Player~333dc56ddffd8ea0").join("v4").join("0")), "their save");
        assert!(said(&Ok(done), &data).contains("2 kayıt kabı"));
        assert!(said(&Err(Problem::OtherTitle("12345678".to_owned())), &data).contains("12345678"));
    }
}
