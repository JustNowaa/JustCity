//! JustCity: the language of the launcher's and the preload's windows: Turkish or English.
//!
//! `DARNER_LANG` (`tr` or `en`) in the settings file decides, saved by the launcher's TR/EN
//! switch; without it, Turkish on a Windows shown in Turkish and English on any other. A start
//! passes the language on in the same variable, which the F1 menu and the panels read
//! (`darner-gpu`, `host/menu_tr.rs`).
//!
//! The windows' code holds its text in Turkish; [`l`] gives the English of a text from the
//! table here, and the windows' drawing helpers call it, so a text that is not in the table
//! is shown in Turkish and nothing is ever blank.

use std::sync::atomic::{AtomicU8, Ordering};

/// 0: not decided yet; 1: Turkish; 2: English.
static LANG: AtomicU8 = AtomicU8::new(0);

/// Windows is shown in Turkish.
fn system_turkish() -> bool {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetUserDefaultUILanguage() -> u16;
        }
        // SAFETY: a plain query. The low ten bits are the language; 0x1f is Turkish.
        (unsafe { GetUserDefaultUILanguage() } & 0x3ff) == 0x1f
    }
    #[cfg(not(windows))]
    false
}

/// Whether `code` (`tr`, `en`, anything else: Windows' own) is Turkish.
fn turkish_of(code: &str) -> bool {
    match code.trim() {
        "tr" => true,
        "en" => false,
        _ => system_turkish(),
    }
}

/// The language is Turkish. (The tests' texts are the Turkish ones.)
pub(crate) fn turkish() -> bool {
    if cfg!(test) {
        return true;
    }
    match LANG.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => {
            let turkish = turkish_of(&std::env::var("DARNER_LANG").unwrap_or_default());
            LANG.store(if turkish { 1 } else { 2 }, Ordering::Relaxed);
            turkish
        }
    }
}

/// Sets the language from a saved `DARNER_LANG` (empty: Windows' own).
pub(crate) fn set(code: &str) {
    LANG.store(if turkish_of(code) { 1 } else { 2 }, Ordering::Relaxed);
}

/// `tr` or `en`.
pub(crate) fn code() -> &'static str {
    if turkish() { "tr" } else { "en" }
}

/// The Turkish text or the English one.
pub(crate) fn t<'a>(turkish_text: &'a str, english: &'a str) -> &'a str {
    if turkish() { turkish_text } else { english }
}

/// `text` as the language has it: itself in Turkish; in English its line of [`TABLE`], or
/// itself when the table has none.
pub(crate) fn l(text: &str) -> &str {
    if turkish() {
        return text;
    }
    TABLE.iter().find(|(turkish_text, _)| *turkish_text == text).map_or(text, |(_, english)| english)
}

/// Turkish (as the windows' code has it) -> English.
#[rustfmt::skip]
const TABLE: &[(&str, &str)] = &[
    // The launcher: its rows and their values.
    ("Grafik profili", "Graphics profile"),
    ("Hızlı (Series S)", "Fast (Series S)"),
    ("Kaliteli (Series X)", "Quality (Series X)"),
    ("Sahne çözünürlüğü (Hızlı)", "Scene resolution (Fast)"),
    ("640x360 (kollar titrer)", "640x360 (arms flicker)"),
    ("Çözünürlük (Kaliteli)", "Resolution (Quality)"),
    ("Kalite", "Quality"),
    ("Dengeli", "Balanced"),
    ("Performans", "Performance"),
    ("Ultra performans", "Ultra performance"),
    ("DLAA (yerel)", "DLAA (native)"),
    ("Kapalı", "Off"),
    ("Doku kalitesi", "Texture quality"),
    ("Tam", "Full"),
    ("Yüksek", "High"),
    ("Orta", "Medium"),
    ("Yarım", "Half"),
    ("Düşük (en az bellek)", "Low (least memory)"),
    ("Frame generation türü", "Frame generation type"),
    ("Otomatik", "Auto"),
    ("FSR 3 (eski kartlar)", "FSR 3 (older cards)"),
    ("FSR 4 (deneysel)", "FSR 4 (experimental)"),
    ("FPS sınırı", "FPS limit"),
    ("Sınırsız", "Unlimited"),
    ("Genel", "General"),
    ("Görüntü çözünürlüğü", "Picture resolution"),
    ("Oyun çözünürlüğü", "Game resolution"),
    ("otomatik", "auto"),
    ("Soldan bir başlık seç, ayarı oklarla değiştir. Değişiklikler anında kaydedilir; bir ayarın üstüne gelince ne yaptığı burada yazar.", "Choose a group on the left and change a setting with its arrows. Changes are saved at once; what a setting does is said here while the pointer is on it."),
    ("Sahne çözünürlüğü (DLSS)", "Scene resolution (DLSS)"),
    ("DLSS modunun kendi boyutu", "The DLSS mode's own size"),
    ("Vice modu", "Vice mod"),
    ("Açık", "On"),
    ("Açık + Boost", "On + Boost"),
    ("Hazırla (tüm shader ve pipeline'lar)", "Prepare (every shader and pipeline)"),
    ("Değişiklikler anında kaydedilir. F1 menüsündeki bütün ayarlar burada: sayfayı üstteki oklarla çevir.", "Changes are saved at once. Every setting of the F1 menu is here: the arrows at the top turn the page."),
    // The launcher: the rest.
    ("Darner motoru üzerine geliştirilmiştir", "Built on the Darner engine"),
    ("GRAFİK AYARLARI", "GRAPHICS SETTINGS"),
    ("Değişiklikler anında kaydedilir. Daha fazla ayar: oyunda F1.", "Changes are saved at once. More settings: F1 in the game."),
    ("Ayar kaydedilemedi: ayar dosyasına yazılamıyor.", "The setting was not saved: the settings file cannot be written."),
    ("TAHMİNİ FPS", "ESTIMATED FPS"),
    ("kalabalık yer – sakin yer", "busy place – quiet place"),
    ("kabaca tahmin", "rough guess"),
    ("Frame generation kapalı", "Frame generation off"),
    ("Hızı işlemci sınırlıyor", "Limited by the processor"),
    ("Hızı ekran kartı sınırlıyor", "Limited by the graphics card"),
    ("Ekran kartı belleği az gelebilir: doku kalitesini düşür", "Video memory may run short: lower textures"),
    ("bilinmiyor", "unknown"),
    ("Varsayılan", "Default"),
    ("OYUN HAZIRLIĞI", "GAME PREPARATION"),
    ("HAZIR", "READY"),
    ("KISMEN HAZIR", "PARTLY READY"),
    ("HAZIR DEĞİL", "NOT READY"),
    ("Oyun akıcı açılır. Tekrar hazırlamana gerek yok.", "The game runs smoothly. No need to prepare again."),
    ("Oyun bir kere açıldı: artık tam hazırlık yapılabilir. Hazırla'ya bas.", "The game has run once: it can be prepared in full now. Press Prepare."),
    ("İlk hazırlık tamam. Oyunu bir kere açıp kapat, sonra tekrar Hazırla'ya bas.", "The first step is done. Start the game once, close it, then press Prepare again."),
    ("Hızlı hazırlık yapıldı. Tam hazırlık takılmayı en aza indirir.", "Quick preparation done. The full one leaves the least stutter."),
    ("Hazırlamadan oynarsan oyun sık sık takılır. Bir kere yapılır, uzun sürebilir.", "Unprepared, the game stutters all the time. Done once; it can take long."),
    ("OYNA", "PLAY"),
    ("Çık", "Quit"),
    ("Hızlı hazırla", "Quick prepare"),
    ("Hazırla (önerilen)", "Full prepare"),
    ("Hazırla ve oyna", "Prepare and play"),
    ("FSR dosyalarını indir (AMD, 85 MB)", "Download FSR files (AMD, 85 MB)"),
    ("FSR dosyaları indiriliyor…", "Downloading FSR files…"),
    ("İndirilemedi: tekrar dene", "Download failed: try again"),
    ("Vazgeç", "Back"),
    ("Önce oyunu hazırlaman gerekiyor", "The game has to be prepared first"),
    // The preload's window.
    ("Shader'lar çevriliyor", "Translating shaders"),
    ("Pipeline'lar derleniyor", "Compiling pipelines"),
    ("Yükleme için kaydediliyor", "Saving for loading"),
    ("Başlıyor", "Starting"),
    ("Önceden yapılanlar okunuyor", "Reading what was made before"),
    ("Sayılıyor", "Counting"),
    ("JustCity: shader'lar hazırlanıyor", "JustCity: preparing the game"),
    ("Bir kere yapılır, oyun oynarken bunları yapmak için durmasın diye.", "Done once, so that the game does not stop to do it while you play."),
    ("Şimdi oyna: yapılanlar kalır, kalanlar oyunda gerektikçe yapılır.", "Play now: what is made stays, the rest is made in the game as needed."),
    ("Şimdi oyna", "Play now"),
    ("Bitince oyun kendiliğinden açılır. Kapatırsan yapılanlar kalır, sonra kaldığı yerden sürer.", "The game starts by itself when it is done. Closed, what is made stays and it goes on from there next time."),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_turkish_text_has_one_english_line() {
        for (i, (turkish_text, english)) in TABLE.iter().enumerate() {
            assert!(!english.is_empty(), "{turkish_text:?} has no English");
            assert!(TABLE[..i].iter().all(|(earlier, _)| earlier != turkish_text), "{turkish_text:?} is there twice");
        }
    }
}
