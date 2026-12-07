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

/// A row of the window: the variable saved, its name, the values it takes (saved, shown) and
/// what it does (said under the rows while the pointer is on it).
#[derive(Clone)]
struct Row {
    var: String,
    label: String,
    values: Vec<(String, String)>,
    about: String,
}

/// A tab of the window: a group of rows, [`PER_PAGE`] of them on screen at a time.
struct Page {
    name: String,
    rows: Vec<Row>,
}

/// A row of the window's own: its texts in Turkish ([`crate::lang::l`] has the English), and
/// what it does in both.
struct Own {
    var: &'static str,
    label: &'static str,
    values: &'static [(&'static str, &'static str)],
    about: (&'static str, &'static str),
}

const CONSOLE: &str = "DARNER_MENU_CONSOLE";
const RES: &str = "DARNER_MENU_RES";
const S_RES: &str = "DARNER_MENU_S_RES";
const DLSS: &str = "DARNER_MENU_DLSS";
const PRESET: &str = "DARNER_MENU_PRESET";
/// The scene's size as a share of the picture's (`darner-gpu`, `streamline::custom_scale`).
const SCALE: &str = "DARNER_DLSS_SCALE";
/// The rows a page shows.
const PER_PAGE: usize = 9;

/// The first page: what is changed most.
const GENERAL: &[Own] = &[
    Own {
        var: crate::play::DETAIL,
        label: "Ayrıntı düzeyi",
        values: &[
            ("", "Otomatik (karta göre)"),
            ("potato", "Patates (en çok FPS, çirkin)"),
            ("performance", "Performans"),
            ("balanced", "Dengeli"),
            ("quality", "Kalite (tam ayrıntı)"),
            ("highest", "En yüksek görüntü (8 GB+ kart)"),
        ],
        about: (
            "Uzak ayrıntı, gölgeler, bitki örtüsü ve doku kalitesi. Patates: yalnız FPS için, Performans'ın altı (kaba modeller, tek kısa gölge, düşük doku, yarı trafik, 960x540); kendiliğinden seçilmez. Performans: hepsi en düşükte (6 GB kartlar için). Dengeli: uzak ayrıntı ve gölgeler açılır, dokular tam. Kalite: oyunun kendi ayrıntısı, 32 GB bellekte Series X görüntüsü. En yüksek görüntü: hız için kısılan her şey açılır (Series X görüntüsü, tam dokular, donanım ışın izleme, oyunun kendi ışığı ve su ışığı); çok ekran kartı belleği ister, FPS düşer. Otomatik: 7 GB altı kart Performans, 11 GB altı Dengeli, üstü Kalite. Bir düzey seçince ilgili satırlar ona göre yazılır; sonra elle değiştirdiğin satır geçerli olur.",
            "Distant detail, shadows, foliage and texture quality. Potato: for FPS alone, below Performance (coarse models, one short shadow, low textures, half the traffic, 960x540); never chosen by itself. Performance: all at their lowest (for 6 GB cards). Balanced: distant detail and shadows up, whole textures. Quality: the game's own detail, the Series X picture with 32 GB of memory. Highest picture: everything held back for speed comes on (the Series X picture, whole textures, hardware ray tracing, the game's own light and water light); it takes much video memory and frame rate. Automatic: Performance under 7 GB, Balanced under 11 GB, Quality above. Choosing a level writes the rows it is about; a row you change by hand afterwards holds.",
        ),
    },
    Own {
        var: CONSOLE,
        label: "Grafik profili",
        values: &[("series-s", "Hızlı (Series S)"), ("series-x", "Kaliteli (Series X)")],
        about: (
            "Oyunun hangi konsol sürümü gibi çalışacağı. Hızlı (Series S): 1920x1080 görüntü, daha az bellek, daha çok FPS. Kaliteli (Series X): daha keskin, daha ağır.",
            "Which console the game runs as. Fast (Series S): a 1920x1080 picture, less memory, more FPS. Quality (Series X): sharper and heavier.",
        ),
    },
    Own {
        var: RES,
        label: "Görüntü çözünürlüğü",
        values: &[("1440", "2560x1440"), ("1080to1440", "1920x1080 → 2560x1440"), ("4k", "3840x2160")],
        about: ("Kaliteli profilin görüntü boyutu.", "The picture's size in the Quality profile."),
    },
    Own {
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
        about: (
            "NVIDIA DLSS: oyun küçük bir sahne çizer, DLSS büyütür. RTX kart ister. Kapalıyken sahne boyutu seçilemez.",
            "NVIDIA DLSS: the game draws a smaller scene and DLSS upscales it. Needs an RTX card. Off, the scene's size cannot be chosen.",
        ),
    },
    Own {
        var: SCALE,
        label: "Oyun çözünürlüğü",
        values: &[
            ("", "otomatik"),
            ("66", "66"),
            ("63", "63"),
            ("60", "60"),
            ("58", "58"),
            ("55", "55"),
            ("52", "52"),
            ("50", "50"),
            ("47", "47"),
            ("44", "44"),
            ("41", "41"),
            ("38", "38"),
            ("35", "35"),
            ("33", "33"),
        ],
        about: (
            "Oyunun çizdiği boyut: dilediğini seç, DLSS onu ekrana büyütür (Hızlı profilde 1920x1080'e). Küçüldükçe FPS artar, görüntü yumuşar. DLSS açıkken seçilir; %66'dan büyüğüne oyunun belleği yetmez.",
            "The size the game draws at: choose any, DLSS upscales it to the screen (to 1920x1080 in the Fast profile). Smaller is faster and softer. Chosen with DLSS on; the game has no memory for more than 66%.",
        ),
    },
    Own {
        var: "DARNER_TRAFFIC_DENSITY",
        label: "Trafik yoğunluğu",
        values: &[("", "Oyunun kendi"), ("50", "%50"), ("25", "%25"), ("0", "Yok")],
        about: (
            "Yoldaki ve park hâlindeki araçların sayısı. Düşük: daha az çizim, daha çok FPS. Oyun açılırken uygulanır; oyun içinde F1 > Hileler sayfasından o oturum için değiştirilir.",
            "How many vehicles drive and stand parked. Lower: fewer draws, more FPS. Applied as the game starts; the F1 Cheats page changes it for the session.",
        ),
    },
    Own {
        var: "DARNER_PED_DENSITY",
        label: "Yaya yoğunluğu",
        values: &[("", "Oyunun kendi"), ("50", "%50"), ("25", "%25"), ("0", "Yok")],
        about: (
            "Sokaktaki insanların sayısı. Düşük: daha az çizim, daha çok FPS. Oyun açılırken uygulanır; oyun içinde F1 > Hileler sayfasından o oturum için değiştirilir.",
            "How many people are in the streets. Lower: fewer draws, more FPS. Applied as the game starts; the F1 Cheats page changes it for the session.",
        ),
    },
    Own {
        var: "DARNER_TEXTURE_QUALITY",
        label: "Doku kalitesi",
        values: &[("", "Tam"), ("high", "Yüksek"), ("medium", "Orta"), ("half", "Yarım"), ("low", "Düşük (en az bellek)")],
        about: (
            "Büyük dokuların en keskin katmanları ekran kartına alınmaz: daha az ekran kartı belleği. 6 GB kartlarda Orta önerilir.",
            "The sharpest levels of large textures are left off the card: less video memory. Medium is the one for 6 GB cards.",
        ),
    },
    Own {
        var: "DARNER_MENU_FRAMEGEN",
        label: "Frame generation",
        values: &[("0", "Kapalı"), ("2", "2x"), ("3", "3x"), ("4", "4x"), ("5", "5x"), ("6", "6x")],
        about: (
            "Oyunun kareleri arasına üretilmiş kareler ekler: daha akıcı görüntü, biraz daha gecikme. 3x ve üstü RTX 50 ister. Türü: Kare üretimi sayfasında.",
            "Adds made frames between the game's: smoother motion, a little more delay. 3x and more need an RTX 50. Its type: on the Frame generation page.",
        ),
    },
    Own {
        var: "DARNER_MENU_FPS",
        label: "FPS sınırı",
        values: &[("1000", "Sınırsız"), ("120", "120"), ("60", "60"), ("30", "30")],
        about: ("Saniyede en çok kaç kare gösterileceği. Sınır kareleri eşitler, kartı serin tutar.", "The most frames a second shown. A limit evens the frames and keeps the card cooler."),
    },
    Own {
        var: "DARNER_VICE_MOD",
        label: "Vice modu",
        values: &[("", "Açık"), ("0", "Kapalı")],
        about: (
            "mods klasöründeki Vice modu (ViceHook, ViceMenu, NowaTune). Kapalı: dosyalar yerinde kalır, oyun onları yüklemeden açılır.",
            "The Vice mod in the mods folder (ViceHook, ViceMenu, NowaTune). Off: the files stay, the game starts without loading them.",
        ),
    },
];

/// The textures page (JustCity): how textures are loaded and what a waiting one shows. The
/// "Texture loading" row is after VIctory's launcher (Foxhound,
/// `launcher/Launcher.cs`, GPL-3.0: its `textures` option); the others are this
/// fork's switches of 2026-12-05. An empty value leaves the layer's own default.
const TEXTURES: &[Own] = &[
    Own {
        var: "DARNER_TITLE_MIP_BIAS",
        label: "Doku keskinliği (deneysel)",
        values: &[("", "Oyunun kendi"), ("-0.5", "Keskin (-0.5)"), ("-1", "Çok keskin (-1)"), ("0.5", "Yumuşak (+0.5)")],
        about: (
            "Oyunun kendi doku seviye kaydırması. Keskin: dokular daha net görünür ve oyun ince seviyeleri daha uzaktan getirir; daha çok bellek ister, uzakta kıpırtı yapabilir. Deneysel: açılışta sorun olursa Oyunun kendi'ne dön.",
            "The game's own texture level bias. Sharp: textures look crisper and the game streams fine levels from farther; needs more memory and can shimmer far away. Experimental: back to the game's own if a start goes wrong.",
        ),
    },
    Own {
        var: "DARNER_LEVELS_ON_DEMAND",
        label: "Doku yükleme",
        values: &[("0", "Tüm ayrıntı (önerilen)"), ("1", "İstendikçe (az bellek, bulanık)")],
        about: (
            "Tüm ayrıntı: her dokunun bütün katmanları yüklenir. İstendikçe: katmanlar gerektikçe yüklenir; daha az bellek, ama dolu kartta dokular bulanık ya da eksik kalabilir.",
            "All detail: every level of a texture is loaded. On demand: levels are loaded as they are needed; less memory, but on a full card textures can stay blurry or missing.",
        ),
    },
    Own {
        var: "DARNER_TEXTURE_LOOK_MS",
        label: "Bekleyen dokuya bakma sıklığı",
        values: &[("", "350 ms (önerilen)"), ("150", "150 ms (daha sık)"), ("1000", "1 saniye"), ("0", "Eski davranış")],
        about: (
            "Oyunun henüz diskten getirmediği bir dokuya ne sıklıkla yeniden bakılacağı. Sık: hızlı sürüşte dokular daha çabuk netleşir, işlemciye biraz yük biner. Eski davranış: 256 kareye kadar bekler.",
            "How often a texture the game has not streamed in yet is looked at again. Often: textures sharpen sooner at speed, for a little processor time. As before: waits up to 256 frames.",
        ),
    },
    Own {
        var: "DARNER_TEXSPK_PASS_MS",
        label: "Kare başına doku süresi",
        values: &[("16", "16 ms (önerilen)"), ("4", "4 ms (daha çok FPS)"), ("8", "8 ms"), ("12", "12 ms"), ("20", "20 ms (dokular önce)")],
        about: (
            "Her karede doku yüklemeye ayrılan en uzun süre. Yüksek: dokular daha çabuk gelir, yeni bölgelerde FPS düşer.",
            "The most time a frame spends loading textures. More: textures come sooner, and the frame rate drops in new areas.",
        ),
    },
    Own {
        var: "DARNER_CATCHUP_PARKED",
        label: "Dolu kartta hızlı yetişme",
        values: &[("", "Açık"), ("0", "Kapalı")],
        about: (
            "Çok doku sırada beklerken kart dolu olsa da doku süresi üç katına çıkar (dokular bilgisayar belleğine alınır). Kapalı: hızlı sürüşte daha çok FPS, daha geç dokular.",
            "With many textures waiting the texture time is tripled on a full card too (textures go to the PC's memory). Off: more FPS at speed, later textures.",
        ),
    },
    Own {
        var: "DARNER_PRIOR_LEVELS",
        label: "Beklerken eski doku",
        values: &[("", "Açık"), ("0", "Kapalı")],
        about: (
            "Bir dokunun yeni katmanları yüklenene kadar gri yerine eski kopyası gösterilir: ağaçlar ve yüzeyler kaybolup geri gelmez.",
            "Until a texture's new levels are loaded its old copy is shown instead of gray: trees and surfaces do not vanish and come back.",
        ),
    },
    Own {
        var: "DARNER_PRIOR_MOVED",
        label: "Taşınan dokuda eski doku",
        values: &[("", "Kapalı"), ("1", "Açık (deneysel)")],
        about: (
            "Oyun bir dokuyu bellekte başka yere taşıdığında da eski kopyası gösterilir. Deneysel: yanlış doku görürseniz kapatın.",
            "The old copy is shown also when the game moves a texture to another place in memory. Experimental: turn it off if wrong textures show.",
        ),
    },
    Own {
        var: "DARNER_LARP_MIPS",
        label: "larp doku akışı (deneysel)",
        values: &[("", "Kademe 2 (önerilen)"), ("1", "Kademe 1"), ("0", "Kapalı")],
        about: (
            "larp'ın doku akışı. Kademe 1: oyun bir dokunun seviyelerini getirdiği anda bekleyen doku hemen yüklenir, taşınan dokunun eski kopyası yerinde kalır. Kademe 2: ayrıca oyunun geri verdiği doku seviyeleri bellekte saklanır (1 GB'a kadar RAM), tekrar istenince yüklenmeden gösterilir; şehirde geç gelen dokuları azaltır. Deneysel: sorun olursa kapatın.",
            "larp's texture streaming. Stage 1: the moment the game brings a texture's levels, the waiting texture is uploaded, and a moved texture's old copy stays. Stage 2: also, the texture levels the game gives back are kept in memory (up to 1 GB of RAM) and shown without an upload when asked again; fewer late textures in the city. Experimental: turn it off on trouble.",
        ),
    },
    // The rows below: the title's own streaming, patched at load
    // (`darner_loader::{stream_pump, stream_limits, title_quality}`, after ReVIctory,
    // GPL-3.0-or-later: its launcher's Stream and PC quality presets).
    Own {
        var: "DARNER_TITLE_PUMP_RETIRE",
        label: "Oyunun doku akışı: biteni önce al",
        values: &[("", "Açık (önerilen)"), ("0", "Kapalı")],
        about: (
            "Oyunun doku akışı, yeni iş vermeden önce biten okumaları alır: aynı sayfaya dokunan katmanlar iki kare yerine bir karede gelir. Açılışta sorun olursa kapatın.",
            "The game's texture streaming takes finished reads before it issues more: levels that touch the same page come in one frame instead of two. Turn it off if the game fails to start.",
        ),
    },
    Own {
        var: "DARNER_TITLE_PUMP_POLL",
        label: "Oyunun doku akışı: biteni sık yokla",
        values: &[("", "Açık (önerilen)"), ("0", "Kapalı")],
        about: (
            "Oyunun okuma halkası her karede bizim kodumuzca da yoklanır: biten okumalar oyun yeni iş vermese de görülür, doku sırası takılmaz (ReVIctory'nin varsayılanı). Açılışta ya da sürüşte çökme olursa kapatın.",
            "The game's ring of reads is polled by code of ours every frame too: finished reads are seen even when the game issues no new work, and the texture queue does not stall (ReVIctory's default). Turn it off if the game crashes at start or while driving.",
        ),
    },
    Own {
        var: "DARNER_TITLE_TEX_JOB_CAPS",
        label: "Oyunun doku akışı: kare başına iş",
        values: &[("4", "4 kat (önerilen)"), ("1", "Oyunun kendi sınırı"), ("2", "2 kat"), ("3", "3 kat")],
        about: (
            "Oyunun bir karede istediği doku katmanı sayısının sınırı (kendi sınırı: 1024 sayfa, 512 değişiklik, 128 yeni doku). Yüksek: hızlı sürüşte dokular daha çabuk gelir, kare başına daha çok yükleme işi olur.",
            "The cap on the texture levels the game asks for in a frame (its own: 1,024 pages, 512 changes, 128 new textures). More: textures come sooner at speed, with more loading work a frame.",
        ),
    },
    Own {
        var: "DARNER_TITLE_STREAM_RING",
        label: "Oyunun doku akışı: aynı anda okuma",
        values: &[("32", "32 (önerilen)"), ("16", "16 (oyunun kendi)"), ("64", "64 (deneysel)")],
        about: (
            "Oyunun aynı anda yolda tutabildiği okuma grubu sayısı. Konsol için 16; hareket hâlinde hepsi dolar ve yeni dokular sıra bekler. 32 dokuların geç gelmesini azaltabilir. Deneysel: oyun açılmazsa 16'ya dönün.",
            "How many batches of reads the game keeps in flight. 16 for the console; while moving all are busy and new textures wait. 32 may make textures less late. Experimental: go back to 16 if the game fails to start.",
        ),
    },
    // No row for `DARNER_TITLE_QUALITY` (the switch stays): with ReVIctory's PC preset the title
    // stopped at a breakpoint of its own in its init, 10 s after the start, as a Series S on
    // an RTX 4050 6 GB (2026-12-05, three runs: title+0x2219650 under +0x4fac413, an
    // allocation of 0x21c000 bytes; its Series S pools seem not to hold the PC levels).
];

/// Added to the menu's frame generation page.
const WITH_FRAMEGEN: &[Own] = &[Own {
    var: "DARNER_REFLEX",
    label: "NVIDIA Reflex",
    values: &[("", "Kapalı"), ("1", "Açık"), ("2", "Açık + Boost")],
    about: (
        "Düşük gecikme: kare, sürücünün söylediği anda başlar. DLSS frame generation'ın çalıştığı kartlarda (RTX 40 ve sonrası) etkilidir; frame generation açıkken zaten açıktır.",
        "Low latency: a frame begins when the driver says. Works on cards that run DLSS frame generation (RTX 40 and later); with frame generation on it is on already.",
    ),
}];

/// The rows a preset of the menu sets: changing one by hand makes the preset "custom".
const PRESET_ROWS: [&str; 10] = [
    CONSOLE,
    RES,
    S_RES,
    DLSS,
    "DARNER_MENU_RT",
    "DARNER_AMBIENT",
    "DARNER_AMBIENT_SPECULAR",
    "DARNER_AMBIENT_AIR",
    "DARNER_PAINTED_EVERY",
    "DARNER_TEXTURE_QUALITY",
];

/// A text of the F1 menu (capitals only, as its font has them) as a window's text: small
/// letters, the names that are capitals kept, the first letter of each sentence a capital.
fn pretty(text: &str, turkish: bool) -> String {
    const KEEP: [&str; 30] = [
        "DLSS", "DLAA", "FSR", "FPS", "GPU", "CPU", "RAM", "VRAM", "NIS", "MFG", "RTX", "PC", "GB", "KB", "MB", "HDR", "NVIDIA", "AMD",
        "IME", "HUD", "X", "S", "K", "J", "M", "L", "TR", "EN", "OK", "ID",
    ];
    let lower = |word: &str| -> String {
        word.chars()
            .flat_map(|c| match c {
                'I' if turkish => vec!['ı'],
                'İ' => vec!['i'],
                c => c.to_lowercase().collect(),
            })
            .collect()
    };
    let core = |word: &str| -> String { word.chars().filter(|c| c.is_alphanumeric()).collect() };
    let mut out = String::new();
    for (i, word) in text.split(' ').enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let (head, tail) = word.split_once('\'').map_or((word, None), |(h, t)| (h, Some(t)));
        let name = core(head);
        let digits = name.chars().any(|c| c.is_ascii_digit());
        let kept = KEEP.contains(&name.as_str()) || (digits && !name.starts_with(|c: char| c.is_ascii_digit()));
        out.push_str(&if kept { head.to_owned() } else { lower(head) });
        if let Some(tail) = tail {
            out.push('\'');
            out.push_str(&lower(tail));
        }
    }
    // A capital at the start, and after each full stop.
    let mut said = String::with_capacity(out.len());
    let (mut capital, mut stop) = (true, false);
    for c in out.chars() {
        if stop && c == ' ' {
            capital = true;
        }
        stop = c == '.';
        if capital && c.is_alphabetic() {
            match c {
                'i' if turkish => said.push('İ'),
                'ı' => said.push('I'),
                c => said.extend(c.to_uppercase()),
            }
            capital = false;
        } else {
            said.push(c);
            if c.is_alphanumeric() {
                capital = false;
            }
        }
    }
    said
}

/// The window's tabs in the language chosen: its own first one, then every page of the F1
/// menu with all its rows (`darner_hle::launcher_rows`).
fn pages() -> Vec<Page> {
    let turkish = crate::lang::turkish();
    let l = crate::lang::l;
    let own = |o: &Own| Row {
        var: o.var.to_owned(),
        label: l(o.label).to_owned(),
        values: o.values.iter().map(|(v, s)| ((*v).to_owned(), l(s).to_owned())).collect(),
        about: crate::lang::t(o.about.0, o.about.1).to_owned(),
    };
    let menu = |s: &'static str| -> &'static str { if turkish { darner_hle::launcher_text(s).unwrap_or(s) } else { s } };
    let say = |s: &'static str| pretty(menu(s), turkish);
    let mut pages = vec![
        Page { name: l("Genel").to_owned(), rows: GENERAL.iter().map(own).collect() },
        Page { name: l("Dokular").to_owned(), rows: TEXTURES.iter().map(own).collect() },
        keys_page(&own),
        saves_page(),
    ];
    let rows = darner_hle::launcher_rows();
    for (page, name) in darner_hle::launcher_pages() {
        let mut of: Vec<Row> = rows
            .iter()
            .filter(|r| r.page == page)
            .map(|r| Row {
                var: r.var.to_owned(),
                label: say(r.label),
                values: r.values.iter().map(|(v, s)| ((*v).to_owned(), say(s))).collect(),
                about: pretty(&r.about.iter().filter(|line| !line.is_empty()).map(|line| menu(line)).collect::<Vec<_>>().join(" "), turkish),
            })
            .collect();
        if page == "framegen" {
            of.extend(WITH_FRAMEGEN.iter().map(own));
        }
        if !of.is_empty() {
            pages.push(Page { name: say(name), rows: of });
        }
    }
    pages
}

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
    /// The rows, by tab ([`pages`]), the tab shown, and which [`PER_PAGE`] rows of it.
    pages: Vec<Page>,
    page: usize,
    part: usize,
    /// The keys page: the bindings file and its text as last read or written, the row
    /// waiting for a key, the defaults row clicked once, and what the last change did.
    keys_file: PathBuf,
    keys_text: String,
    listening: Option<String>,
    armed: bool,
    note: Option<String>,
    /// AMD's files for FSR 3 frame generation are on this PC, and the upscaler FSR 4 needs
    /// with them ([`crate::play::fsr_files`]).
    fsr: (bool, bool),
}

/// What is missing for the frame generation chosen, to say in the window; `None`: nothing.
fn fsr_note(menu: &[(String, String)], fsr: (bool, bool)) -> Option<&'static str> {
    if saved(menu, "DARNER_MENU_FRAMEGEN") == "0" {
        return None;
    }
    let t = crate::lang::t;
    match (saved(menu, "DARNER_MENU_FG_TYPE"), fsr) {
        ("fsr", (false, _)) => Some(t(
            "FSR 3 seçili ama AMD'nin dosyaları bu bilgisayarda yok: sağdaki \"FSR dosyalarını indir\" düğmesi AMD'nin GitHub'ından indirir (85 MB). İnmeden frame generation çalışmaz. FSR 3 ayrıca DLSS'in açık olmasını ister.",
            "FSR 3 is chosen but AMD's files are not on this PC: the button \"Download FSR files\" on the right fetches them from AMD's GitHub (85 MB). Without them frame generation stays off. FSR 3 also needs DLSS on.",
        )),
        ("fsr", _) if saved(menu, DLSS) == "off" => Some(t(
            "FSR 3 frame generation DLSS'in büyütmesiyle çalışır: DLSS kapalıyken çalışmaz. DLSS'i olmayan kartlarda FSR 4'ü seç.",
            "FSR 3 frame generation works with DLSS's upscaling: not with DLSS off. On a card without DLSS choose FSR 4.",
        )),
        ("fsr4", (_, false)) => Some(t(
            "FSR 4 seçili ama AMD'nin dosyaları bu bilgisayarda eksik: sağdaki \"FSR dosyalarını indir\" düğmesi hepsini AMD'nin GitHub'ından indirir (85 MB). İnmeden FSR 4 çalışmaz.",
            "FSR 4 is chosen but AMD's files are missing on this PC: the button \"Download FSR files\" on the right fetches them all from AMD's GitHub (85 MB). Without them FSR 4 stays off.",
        )),
        _ => None,
    }
}

/// JustCity: the keys page ("Tuşlar"). The mouse and keyboard bindings the game reads
/// (`bindings.ini` beside the settings; `darner-hle`'s `mnk`), changed here as F1's KEY
/// BINDINGS changes them in the game: a row's keys become the one pressed, written at once
/// in the file's own form. Pure text work here; the window listens for the key.
mod keys {
    /// A row of the page: `BIND:` and the name the file has.
    pub(super) const PREFIX: &str = "BIND:";
    pub(super) const SENSITIVITY: &str = "Sensitivity";
    /// The row that writes the default file.
    pub(super) const RESET: &str = "@reset";
    /// The name in the file, and on the row (Turkish; `lang.rs` has the English).
    pub(super) const ROWS: [(&str, &str); 20] = [
        ("MoveUp", "İleri git"),
        ("MoveDown", "Geri git"),
        ("MoveLeft", "Sola git"),
        ("MoveRight", "Sağa git"),
        ("RT", "Ateş et / gaz (RT)"),
        ("LT", "Nişan al / fren (LT)"),
        ("A", "Onayla (A)"),
        ("B", "Geri (B)"),
        ("X", "X düğmesi"),
        ("Y", "Araca bin / in (Y)"),
        ("LB", "LB düğmesi"),
        ("RB", "RB düğmesi"),
        ("LS", "Sol çubuk tıklaması (LS)"),
        ("RS", "Sağ çubuk tıklaması (RS)"),
        ("Menu", "Menü düğmesi"),
        ("View", "Görünüm düğmesi (View)"),
        ("DpadUp", "Yön tuşu yukarı"),
        ("DpadDown", "Yön tuşu aşağı"),
        ("DpadLeft", "Yön tuşu sol"),
        ("DpadRight", "Yön tuşu sağ"),
    ];

    /// A key as the bindings file names it (what the input module reads): as F1's KEY
    /// BINDINGS writes it, and the wheel's two pseudo keys by their names.
    pub(super) fn name(vk: u8) -> String {
        match vk {
            b'A'..=b'Z' | b'0'..=b'9' => (vk as char).to_string(),
            1 => "Mouse1".into(),
            2 => "Mouse2".into(),
            4 => "Mouse3".into(),
            5 => "Mouse4".into(),
            6 => "Mouse5".into(),
            0x0E => "WheelUp".into(),
            0x0F => "WheelDown".into(),
            8 => "Backspace".into(),
            9 => "Tab".into(),
            13 => "Enter".into(),
            16 => "Shift".into(),
            17 => "Ctrl".into(),
            18 => "Alt".into(),
            32 => "Space".into(),
            37 => "Left".into(),
            38 => "Up".into(),
            39 => "Right".into(),
            40 => "Down".into(),
            _ => format!("0x{vk:02X}"),
        }
    }

    /// A key of the file as the window says it: the file's own word, or for a code a name
    /// where the key has a common one.
    pub(super) fn said(key: &str) -> String {
        let code = key.strip_prefix("0x").or_else(|| key.strip_prefix("0X")).and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match code {
            Some(vk @ 0x70..=0x7B) => format!("F{}", vk - 0x6F),
            Some(vk @ 0x60..=0x69) => format!("Num {}", vk - 0x60),
            Some(0x14) => "Caps Lock".into(),
            Some(0x1B) => "Esc".into(),
            Some(0x2D) => "Insert".into(),
            Some(0x2E) => "Delete".into(),
            Some(0x24) => "Home".into(),
            Some(0x23) => "End".into(),
            Some(0x21) => "Page Up".into(),
            Some(0x22) => "Page Down".into(),
            Some(0xA0) => "Sol Shift".into(),
            Some(0xA1) => "Sağ Shift".into(),
            Some(0xA2) => "Sol Ctrl".into(),
            Some(0xA3) => "Sağ Ctrl".into(),
            Some(0xA4) => "Sol Alt".into(),
            Some(0xA5) => "Sağ Alt".into(),
            _ => key.to_owned(),
        }
    }

    /// The value of a `name = value` line (case aside), comments cut.
    fn setting<'a>(line: &'a str, name: &str) -> Option<&'a str> {
        let (k, v) = line.split('#').next()?.split_once('=')?;
        k.trim().eq_ignore_ascii_case(name).then_some(v)
    }

    /// What the file sets `name` to ("" if nothing).
    pub(super) fn value(text: &str, name: &str) -> String {
        text.lines().find_map(|l| setting(l, name)).map(|v| v.trim().to_owned()).unwrap_or_default()
    }

    /// The keys the file binds to `name`, over all its lines.
    pub(super) fn keys_of(text: &str, name: &str) -> Vec<String> {
        text.lines()
            .filter_map(|l| setting(l, name))
            .flat_map(|v| v.split(','))
            .map(|k| k.trim().to_owned())
            .filter(|k| !k.is_empty())
            .collect()
    }

    fn end_of(text: &str) -> &'static str {
        if text.contains("\r\n") { "\r\n" } else { "\n" }
    }

    /// `name` set to `value`: its first line replaced, others of it dropped, a new line at
    /// the end when it had none.
    pub(super) fn with(text: &str, name: &str, value: &str) -> String {
        let end = end_of(text);
        let mut out: Vec<String> = Vec::new();
        let mut done = false;
        for line in text.lines() {
            if setting(line, name).is_some() {
                if !done {
                    out.push(format!("{name} = {value}"));
                    done = true;
                }
                continue;
            }
            out.push(line.to_owned());
        }
        if !done {
            out.push(format!("{name} = {value}"));
        }
        out.join(end) + end
    }

    /// The file without a line for `name`: bound to nothing. (A line with no key after the
    /// `=` does not read, and the game then turns mouse and keyboard off.)
    pub(super) fn without(text: &str, name: &str) -> String {
        let end = end_of(text);
        text.lines().filter(|l| setting(l, name).is_none()).collect::<Vec<_>>().join(end) + end
    }

    /// `key` bound to the row `name`, alone. A row that had the key loses it; left with no
    /// key, it takes the one `name` had (the two rows swap), or none when `name` had none.
    /// The new text, and the label of the first row the key was taken from.
    pub(super) fn bound(text: &str, name: &str, key: &str) -> (String, Option<&'static str>) {
        let same = |a: &str| a.eq_ignore_ascii_case(key);
        let mut mine = keys_of(text, name).into_iter().find(|k| !same(k));
        let mut out = with(text, name, key);
        let mut from = None;
        for (other, label) in ROWS {
            if other.eq_ignore_ascii_case(name) {
                continue;
            }
            let theirs = keys_of(&out, other);
            if !theirs.iter().any(|k| same(k)) {
                continue;
            }
            let mut rest: Vec<String> = theirs.into_iter().filter(|k| !same(k)).collect();
            if rest.is_empty()
                && let Some(mine) = mine.take()
            {
                rest.push(mine);
            }
            out = if rest.is_empty() { without(&out, other) } else { with(&out, other, &rest.join(", ")) };
            from.get_or_insert(label);
        }
        (out, from)
    }

    /// The sensitivity a step up or down (0.015 each, as F1 steps it): the new text.
    pub(super) fn sensitivity(text: &str, steps: isize) -> String {
        let now = value(text, SENSITIVITY).parse::<f32>().ok().filter(|v| v.is_finite() && *v > 0.0).unwrap_or(0.135);
        with(text, SENSITIVITY, &format!("{:.3}", (now + 0.015 * steps as f32).clamp(0.015, 1.5)))
    }
}

/// A key or mouse button is waited for, for the row [`State::listening`] names: the window's
/// procedure hands the next one to [`heard`] instead of acting on it.
static LISTENING: AtomicBool = AtomicBool::new(false);
/// The left button went down as the key bound: its release is not a click.
static SWALLOW_UP: AtomicBool = AtomicBool::new(false);

/// The keys page's rows: the bindings, the sensitivity, the defaults, the pad's pictures.
fn keys_page(own: &dyn Fn(&Own) -> Row) -> Page {
    let (l, t) = (crate::lang::l, crate::lang::t);
    let about = t(
        "Kutuya tıkla, sonra yeni tuşa ya da fare düğmesine bas (tekerlek de olur); Esc vazgeçer. Tuş başka bir satırdaysa iki satır yer değiştirir. Fare ve klavye açıkken geçerlidir (Kontroller sayfası) ve oyunun bir sonraki açılışında kullanılır. Oyundaki tuş ipuçları da buna uyar.",
        "Click the box, then press the new key or mouse button (the wheel too); Esc cancels. If the key is on another row the two rows swap. Used while mouse and keyboard is on (the Controls page), from the game's next start. The key prompts in the game follow it.",
    );
    let row = |name: &str, label: &str, about: &str| Row {
        var: format!("{}{name}", keys::PREFIX),
        label: l(label).to_owned(),
        values: Vec::new(),
        about: about.to_owned(),
    };
    let mut rows: Vec<Row> = keys::ROWS.iter().map(|(name, label)| row(name, label, about)).collect();
    rows.push(row(
        keys::SENSITIVITY,
        "Fare hassasiyeti",
        t(
            "Farenin bakışı ne kadar çevirdiği. Oklarla 0,015'lik adımlarla değişir (0,015 ile 1,5 arası).",
            "How far the mouse turns the view. The arrows change it in steps of 0.015 (0.015 to 1.5).",
        ),
    ));
    rows.push(row(
        keys::RESET,
        "Varsayılan tuşlar",
        t(
            "Bütün tuşları ve hassasiyeti JustCity'nin varsayılanına döndürür. İki kere tıklaman gerekir.",
            "Puts every key and the sensitivity back to JustCity's defaults. It takes two clicks.",
        ),
    ));
    rows.push(own(&PAD_GLYPHS));
    Page { name: l("Tuşlar").to_owned(), rows }
}

/// The pictures of a gamepad's buttons in the game's prompts (`apps/darner/src/run.rs`,
/// `darner_game::prompts::use_playstation_shapes`).
const PAD_GLYPHS: Own = Own {
    var: "DARNER_PAD_GLYPHS",
    label: "Kumanda simgeleri",
    values: &[("", "Xbox (oyunun kendi)"), ("dualsense", "DualSense (PlayStation)")],
    about: (
        "Oyundaki düğme ipuçlarının resimleri. DualSense: A, B, X, Y yerine çarpı, daire, kare, üçgen; LB/RB/LT/RT yerine L1/R1/L2/R2; çubuk tıklamaları L3/R3. Çubuklar ve yön tuşları oyunun kendi resminde kalır. Fare ve klavye açıkken tuş ipuçları gösterilir, bu ayar etkisizdir. Deneysel: oyunda henüz denenmedi.",
        "The pictures of the button prompts in the game. DualSense: a cross, circle, square and triangle for A, B, X, Y; L1/R1/L2/R2 for LB/RB/LT/RT; L3/R3 for the stick clicks. The sticks and the d-pad keep the game's pictures. With mouse and keyboard on the key prompts are shown and this does nothing. Experimental: not tried in the game yet.",
    ),
};

/// The rows of the saves page are named with this and what they do ([`SAVE_ROWS`]).
const SAVE_PREFIX: &str = "save:";
/// The saves page: what each row does, its name and what its box says.
const SAVE_ROWS: [(&str, &str, &str); 3] = [
    ("import", "Kayıt aktar", "Klasör ya da zip seç…"),
    ("open", "Kayıt klasörü", "Klasörü aç"),
    ("backups", "Kayıt yedekleri", "Yedekleri aç"),
];

/// The saves page: a save brought over from another install ([`crate::save_import`]), and
/// the folders of the save and of its backups.
fn saves_page() -> Page {
    let (l, t) = (crate::lang::l, crate::lang::t);
    let about = [
        t(
            "Oyunun kaydını başka bir kurulumdan getirir. Tıkla ve kaydın olduğu yeri seç: diğer kurulumun klasörü (içindeki data ya da saves klasörü de olur; kaydı aynı düzende tutan başka bir katmanınki de), ya da F1 menüsündeki EXPORT SAVE ile alınmış zip. Buradaki kaydın önce yedeklenir (zip), oyun ayarların aynı kalır. Oyun kapalıyken yap.",
            "Brings the game's save over from another install. Click and pick where the save is: the other install's folder (its data or saves folder too; another layer's that keeps saves the same way as well), or a zip the F1 menu's EXPORT SAVE wrote. The save here is backed up first (a zip) and your game settings are kept. Do it while the game is closed.",
        ),
        t("Oyunun kayıtlarının bu bilgisayarda durduğu klasörü açar.", "Opens the folder the game's saves are kept in on this PC."),
        t(
            "Aktarmadan önce alınan yedeklerin klasörünü açar. Bir yedeğe dönmek için \"Kayıt aktar\" ile o zip dosyasını seç.",
            "Opens the folder of the backups made before an import. To go back to one, pick its zip with \"Import save\".",
        ),
    ];
    let rows = SAVE_ROWS
        .iter()
        .zip(about)
        .map(|((name, label, _), about)| Row { var: format!("{SAVE_PREFIX}{name}"), label: l(label).to_owned(), values: Vec::new(), about: about.to_owned() })
        .collect();
    Page { name: l("Kayıtlar").to_owned(), rows }
}

/// What a row of the saves page says in its box.
fn save_shown(name: &str) -> String {
    let said = SAVE_ROWS.iter().find(|(row, _, _)| *row == name).map_or("", |(_, _, said)| *said);
    crate::lang::l(said).to_owned()
}

/// What the row on screen does when it is one of the saves page.
fn save_row(row: usize) -> Option<String> {
    let state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let name = on_screen(state.as_ref()?).0.get(row)?.var.strip_prefix(SAVE_PREFIX)?.to_owned();
    Some(name)
}

/// A click on a row of the saves page. `owner`: the window, for the dialog. (The window's
/// state is not held while the dialog is up: the window is painted behind it.)
fn save_click(name: &str, owner: usize) {
    let t = crate::lang::t;
    let note = match (crate::save_import::data(), name) {
        (None, _) => Some(t("Kayıt klasörü bulunamadı.", "The save folder was not found.").to_owned()),
        (Some(data), "import") => {
            crate::save_import::pick(owner).map(|picked| crate::save_import::said(&crate::save_import::import(&data, &picked), &data))
        }
        (Some(data), "open") => (!crate::save_import::open(&data.join(crate::save_import::SAVES))).then(|| {
            t(
                "Henüz kayıt yok: oyun bir kere kaydedince ya da bir kayıt aktarınca klasör oluşur.",
                "No save yet: the folder is made once the game saves or a save is imported.",
            )
            .to_owned()
        }),
        (Some(data), _) => (!crate::save_import::open(&data.join(crate::save_import::BACKUPS)))
            .then(|| t("Henüz yedek yok: yedek, bir kayıt aktarılırken alınır.", "No backup yet: one is made when a save is imported.").to_owned()),
    };
    if let Some(state) = STATE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        stop_listening(state);
        state.note = note;
    }
}

/// What a row of the keys page shows in its box.
fn keys_shown(state: &State, name: &str) -> String {
    let l = crate::lang::l;
    if state.listening.as_deref() == Some(name) {
        return l("Bir tuşa bas…  (Esc: vazgeç)").to_owned();
    }
    match name {
        keys::SENSITIVITY => match keys::value(&state.keys_text, name) {
            v if v.is_empty() => "0.135".to_owned(),
            v => v,
        },
        keys::RESET if state.armed => l("Emin misin? Tekrar tıkla").to_owned(),
        keys::RESET => l("Varsayılana dön").to_owned(),
        _ => {
            let bound: Vec<String> = keys::keys_of(&state.keys_text, name).iter().map(|k| keys::said(k)).collect();
            if bound.is_empty() { l("atanmamış").to_owned() } else { bound.join(", ") }
        }
    }
}

/// Writes the bindings; what the page shows changes only once the file took it.
fn save_keys(state: &mut State, text: String) {
    state.failed = std::fs::write(&state.keys_file, &text).is_err();
    if !state.failed {
        state.keys_text = text;
    }
}

/// Ends a wait for a key with the row as it was, and what a click had begun.
fn stop_listening(state: &mut State) {
    state.listening = None;
    state.armed = false;
    state.note = None;
    LISTENING.store(false, Ordering::Relaxed);
}

/// Esc, or the window no longer in front, while a key was waited for.
fn cancel_listening() {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    match state.as_mut() {
        Some(state) => stop_listening(state),
        None => LISTENING.store(false, Ordering::Relaxed),
    }
}

/// A click on a row of the keys page: the sensitivity steps, the defaults ask once more and
/// are then written, a binding waits for its key.
fn keys_step(state: &mut State, name: &str, steps: isize) {
    state.note = None;
    match name {
        keys::SENSITIVITY => {
            state.armed = false;
            let text = keys::sensitivity(&state.keys_text, steps);
            save_keys(state, text);
        }
        keys::RESET if state.armed => {
            state.armed = false;
            save_keys(state, crate::play::MNK_BINDINGS.to_owned());
            if !state.failed {
                state.note = Some(crate::lang::l("Tuşlar varsayılana döndü.").to_owned());
            }
        }
        keys::RESET => state.armed = true,
        _ => {
            state.armed = false;
            state.listening = Some(name.to_owned());
            LISTENING.store(true, Ordering::Relaxed);
        }
    }
}

/// The key or mouse button (a virtual key; 0x0E and 0x0F: the wheel up and down) pressed
/// while a row waited: bound to it and written.
fn heard(vk: u8) {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    LISTENING.store(false, Ordering::Relaxed);
    let Some(state) = state.as_mut() else { return };
    let Some(name) = state.listening.take() else { return };
    let t = crate::lang::t;
    if matches!(vk, 0 | 0xFF) {
        return;
    }
    // F1 opens the settings in the game, whatever is bound to it.
    if vk == 0x70 {
        state.note = Some(t("F1 oyun içi menünün tuşu: başka bir tuş seç.", "F1 opens the menu in the game: choose another key.").to_owned());
        return;
    }
    let key = keys::name(vk);
    let (text, from) = keys::bound(&state.keys_text, &name, &key);
    save_keys(state, text);
    if !state.failed
        && let Some(label) = from
    {
        let (key, label) = (keys::said(&key), crate::lang::l(label));
        state.note = Some(if crate::lang::turkish() {
            format!("{key} daha önce \"{label}\" satırındaydı: o satırdan alındı (satır boş kaldıysa iki satır yer değiştirdi).")
        } else {
            format!("{key} was on \"{label}\": taken from that row (the two rows swapped if it was left empty).")
        });
    }
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// 0: nothing chosen; 1: play; 2: quit; 3: the quick compile; 4: compile all.
static CHOICE: AtomicU8 = AtomicU8::new(0);
/// What is under the pointer: 0 nothing, 1 to 4 the buttons ([`CHOICE`]), 5 to 7 the
/// question's (prepare, play anyway, back), `10 + 2 * row` the row's "previous", one more
/// its "next", 40 and 41 the page before and the page after.
static HOVER: AtomicU8 = AtomicU8::new(0);
/// The question before playing unprepared is up.
static ASKING: AtomicBool = AtomicBool::new(false);
/// The fetching of AMD's files from the window's button (9 in `HOVER`): 0 not asked for, 1
/// running, 2 it ended without the files.
static FETCH: AtomicU8 = AtomicU8::new(0);

/// The button's text, or `None` with all of AMD's files on this PC (no button then).
fn fetch_label(fsr: (bool, bool)) -> Option<&'static str> {
    match FETCH.load(Ordering::Relaxed) {
        1 => Some("FSR dosyaları indiriliyor…"),
        _ if fsr.0 && fsr.1 => None,
        2 => Some("İndirilemedi: tekrar dene"),
        _ => Some("FSR dosyalarını indir (AMD, 85 MB)"),
    }
}

/// Runs this program's `get-fsr` in a console window of its own (its progress and what went
/// wrong are read there) and, when that has ended, looks for the files again; `done` is then
/// called on the waiting thread. Nothing while one runs.
fn fetch_fsr(done: impl FnOnce() + Send + 'static) {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_CONSOLE: u32 = 0x10;
    if FETCH.swap(1, Ordering::Relaxed) == 1 {
        return;
    }
    std::thread::spawn(move || {
        let ran = std::env::current_exe()
            .and_then(|exe| std::process::Command::new(exe).arg("get-fsr").creation_flags(CREATE_NEW_CONSOLE).status());
        let fsr = crate::play::fsr_files();
        if let Some(state) = STATE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            state.fsr = fsr;
        }
        FETCH.store(if ran.is_ok_and(|s| s.success()) && fsr.0 { 0 } else { 2 }, Ordering::Relaxed);
        done();
    });
}

fn saved<'a>(menu: &'a [(String, String)], var: &str) -> &'a str {
    menu.iter().rev().find(|(k, _)| k == var).map_or("", |(_, v)| v.as_str())
}

/// The lines to save when `var` becomes `value`, given the settings so far: the row itself,
/// the preset no longer one of the menu's, and the Series S scene size and the DLSS mode
/// kept matched as the F1 menu keeps them (with DLSS on, the size is its mode).
fn changes(menu: &[(String, String)], var: &str, value: &str) -> Vec<(String, String)> {
    let mut out = vec![(var.to_owned(), value.to_owned())];
    if var == PRESET {
        // A preset of the menu: the rows it sets, as F1 sets them.
        out.extend(darner_hle::launcher_preset(value).iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
        return out;
    }
    if var == crate::play::DETAIL {
        // The level's rows, written out: a line saved before (the F1 menu saves every row)
        // would win over the level otherwise, as a `DARNER_TEXTURE_QUALITY=medium` left in a
        // file kept textures a level down at "balanced" (2026-12-05).
        let rows: &[(&str, &str)] = match value {
            // Below `performance` (`play::apply_detail`): the rows a potato start also has.
            "potato" => &[
                ("DARNER_TEXTURE_QUALITY", "low"),
                ("DARNER_TRAFFIC_DENSITY", "50"),
                ("DARNER_PED_DENSITY", "50"),
                (CONSOLE, "series-s"),
                (S_RES, "540"),
                (DLSS, "performance"),
                ("DARNER_MENU_RT", "off"),
                (PRESET, "custom"),
            ],
            "performance" => &[("DARNER_TEXTURE_QUALITY", "medium")],
            "balanced" | "quality" => &[("DARNER_TEXTURE_QUALITY", "")],
            // What another layer on the same game shows by default and this one held back
            // for speed: the console profile, whole textures, ray tracing on the card and
            // the title's own light for the estimate that stood in for it.
            "highest" => &[
                ("DARNER_TEXTURE_QUALITY", ""),
                (CONSOLE, "series-x"),
                (RES, "1080to1440"),
                (DLSS, "quality"),
                ("DARNER_MENU_RT", "hardware"),
                ("DARNER_PROBE_NEUTRAL", "0"),
                ("DARNER_SHADOW_LIFT", "0"),
                ("DARNER_WATER_LIGHT", "1"),
                (PRESET, "custom"),
            ],
            _ => &[],
        };
        out.extend(rows.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
        return out;
    }
    if PRESET_ROWS.contains(&var) {
        out.push((PRESET.to_owned(), "custom".to_owned()));
    }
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
fn stepped(row: &Row, now: &str, steps: isize) -> String {
    let n = row.values.len() as isize;
    if n == 0 {
        return now.to_owned();
    }
    // A row nothing was saved for steps from play mode's own value, the one shown.
    let from = |value: &str| row.values.iter().position(|(v, _)| v == value);
    let at = from(now)
        .or_else(|| now.is_empty().then(|| crate::play::default_of(&row.var).and_then(from)).flatten())
        .map_or(0, |i| (i as isize + steps).rem_euclid(n));
    row.values[at as usize].0.clone()
}

/// A row that does nothing in the profile chosen: the other profile's size. Not shown.
fn hidden(var: &str, menu: &[(String, String)]) -> bool {
    let series_s = saved(menu, CONSOLE) != "series-x";
    (var == RES && series_s) || (var == S_RES && !series_s)
}

/// The rows on screen: those of the tab shown that apply, [`PER_PAGE`] of them; which part
/// of the tab they are, and how many parts it has.
fn on_screen(state: &State) -> (Vec<Row>, usize, usize) {
    let all: Vec<Row> =
        state.pages.get(state.page).map_or(Vec::new(), |p| p.rows.iter().filter(|r| !hidden(&r.var, &state.menu)).cloned().collect());
    let parts = all.len().div_ceil(PER_PAGE).max(1);
    let part = state.part.min(parts - 1);
    (all.into_iter().skip(part * PER_PAGE).take(PER_PAGE).collect(), part, parts)
}

fn step(row: usize, steps: isize) {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(state) = state.as_mut() else { return };
    let Some(row) = on_screen(state).0.get(row).cloned() else { return };
    if let Some(name) = row.var.strip_prefix(keys::PREFIX) {
        keys_step(state, name, steps);
        return;
    }
    // (The saves page's rows are clicked, not stepped: `save_click`.)
    if row.var.starts_with(SAVE_PREFIX) {
        return;
    }
    (state.armed, state.note) = (false, None);
    let value = stepped(&row, saved(&state.menu, &row.var), steps);
    let lines = changes(&state.menu, &row.var, &value);
    let pairs: Vec<(&str, &str)> = lines.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    state.failed = crate::play::save_menu(&state.file, &pairs).is_err();
    state.menu.extend(lines);
}

/// The part of the tab `steps` after the one shown: `around` from the last to the first, or
/// stopping at the ends (the wheel).
fn turn_page(steps: isize, around: bool) {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(state) = state.as_mut() else { return };
    stop_listening(state);
    let (_, part, parts) = on_screen(state);
    let to = part as isize + steps;
    state.part = if around { to.rem_euclid(parts as isize) } else { to.clamp(0, parts as isize - 1) } as usize;
}

/// Shows a tab from its first row.
fn choose_tab(tab: usize) {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(state) = state.as_mut() else { return };
    stop_listening(state);
    if tab < state.pages.len() {
        (state.page, state.part) = (tab, 0);
    }
}

/// How the window names a row's saved value: its name in the row, or the value itself; the
/// scene's size as its share and its pixels for the picture of the profile chosen.
fn shown_value(row: &Row, menu: &[(String, String)]) -> String {
    let now = saved(menu, &row.var);
    if row.var == SCALE {
        // In pixels, as a game's settings say a resolution: the size drawn, of the picture of
        // the profile chosen.
        let series_s = saved(menu, CONSOLE) != "series-x";
        let (w, h) = match (series_s, saved(menu, RES)) {
            (true, _) => (1920, 1080),
            (false, "4k") => (3840, 2160),
            (false, _) => (2560, 1440),
        };
        let dlss = match saved(menu, DLSS) {
            "" => crate::play::default_of(DLSS).unwrap_or("quality"),
            mode => mode,
        };
        let size = |share: u32| format!("{}x{}", w * share / 1000, h * share / 1000);
        return match (dlss, now.parse::<u32>()) {
            // Without DLSS the game's own sizes hold.
            ("off", _) if series_s => "1280x720".to_owned(),
            ("off", _) if saved(menu, RES) == "1080to1440" => "1920x1080".to_owned(),
            ("off" | "dlaa", _) => format!("{w}x{h}"),
            (_, Ok(percent)) => format!("{}  ·  %{percent}", size(percent * 10)),
            (mode, _) => {
                let share = match mode {
                    "balanced" => 580,
                    "performance" => 500,
                    "ultraperformance" => 333,
                    _ => 667,
                };
                format!("{}  ·  {}", size(share), crate::lang::l("otomatik"))
            }
        };
    }
    let named = |value: &str| row.values.iter().find(|(v, _)| v == value).map(|(_, s)| s.clone());
    if let Some(name) = named(now) {
        return name;
    }
    if !now.is_empty() {
        return now.to_owned();
    }
    // Nothing saved: what play mode starts with, as F1 shows it in the game.
    crate::play::default_of(&row.var).and_then(named).unwrap_or_else(|| crate::lang::l("Varsayılan").to_owned())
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

/// The game's card's own memory in MB and the PC's memory in GB (0: not known), for the
/// detail level a start has by itself (`crate::play::base_menu`).
pub(crate) fn card_and_ram() -> (u64, u64) {
    let pc = pc::find();
    (pc.vram_mb, pc.ram_gb)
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
    state.pages = pages();
}

/// Shows the launcher and returns the choice. Play when it cannot be shown.
pub(crate) fn run() -> Choice {
    let Some(start) = crate::play::launcher_start() else { return Choice::Play };
    crate::lang::set(saved(&start.menu, "DARNER_LANG"));
    // The bindings the game will read: the file beside the settings (`crate::play` names it
    // at a start), or the one a `DARNER_MNK_BINDINGS` line names; not there yet, the defaults.
    let keys_file = match saved(&start.menu, "DARNER_MNK_BINDINGS") {
        "" => start.file.with_file_name("bindings.ini"),
        named => PathBuf::from(named),
    };
    let keys_text = std::fs::read_to_string(&keys_file).unwrap_or_else(|_| crate::play::MNK_BINDINGS.to_owned());
    LISTENING.store(false, Ordering::Relaxed);
    SWALLOW_UP.store(false, Ordering::Relaxed);
    *STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(State {
        keys_file,
        keys_text,
        listening: None,
        armed: false,
        note: None,
        file: start.file,
        menu: start.menu,
        book: start.book,
        prepared: start.prepared,
        warn: start.warn,
        pc: pc::find(),
        failed: false,
        pages: pages(),
        page: 0,
        part: 0,
        fsr: crate::play::fsr_files(),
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
        ASKING, CHOICE, CONSOLE, DLSS, HOVER, Ordering, PER_PAGE, Prepared, SCALE, STATE, State, choose_tab, estimate, guess_lines, on_screen,
        fetch_fsr, fetch_label, fsr_note, prepared_lines, saved, short_name, shown_value, step, switch_language, turn_page,
        LISTENING, SWALLOW_UP, cancel_listening, heard, keys, keys_shown,
        SAVE_PREFIX, save_click, save_row, save_shown,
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
        WM_ERASEBKGND, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MOUSEMOVE, WM_PAINT,
        WM_RBUTTONDOWN, WM_SYSKEYDOWN, WM_XBUTTONDOWN, WNDCLASSEXW, WS_CAPTION, WS_MINIMIZEBOX, WS_SYSMENU,
    };

    const VK_ESCAPE: usize = 0x1B;
    const DT_WORDBREAK: u32 = 0x10;
    /// The client area at 96 dots an inch.
    const WM_MOUSEWHEEL: u32 = 0x020A;
    /// The client area at 96 dots an inch. Laid out as a game's settings: the tabs on the
    /// left, the rows of the tab chosen in the middle, the guess and the preparing on the right.
    const SIZE: (i32, i32) = (1064, 672);
    const HEADER: i32 = 128;
    const LEFT: i32 = 20;
    const RIGHT: i32 = SIZE.0 - 20;
    /// Where the tabs, the rows and the right column begin.
    const TOP: i32 = HEADER + 14;
    /// The tabs: their column, and how far apart they are.
    const TABS: (i32, i32) = (LEFT, LEFT + 176);
    const TAB_STEP: i32 = 34;
    const TAB_HEIGHT: i32 = 29;
    /// The most tabs there is room for.
    const TABS_MOST: usize = 13;
    const ROWS_LEFT: i32 = TABS.1 + 20;
    const ROW_TOP: i32 = TOP;
    const ROW_STEP: i32 = 40;
    const ROW_HEIGHT: i32 = 34;
    const VALUE: (i32, i32) = (444, 728);
    /// Under the rows: what the row under the pointer does.
    const ABOUT: [i32; 4] = [ROWS_LEFT, ROW_TOP + ROW_STEP * PER_PAGE as i32 + 38, VALUE.1, 652];
    /// The right column: the guess and the preparing.
    const SIDE: i32 = 748;
    const GUESS: [i32; 4] = [SIDE, TOP, RIGHT, TOP + 190];
    const READY: [i32; 4] = [SIDE, TOP + 202, RIGHT, TOP + 364];
    /// The question, over the middle of the window.
    const ASK: [i32; 4] = [252, 176, 812, 484];

    const PINK: u32 = GREEN;
    const ORANGE: u32 = GREEN_HOT;
    const MINT: u32 = rgb(96, 230, 170);
    const AMBER: u32 = rgb(255, 196, 84);
    const CARD: u32 = rgb(32, 16, 54);
    const PANEL: u32 = rgb(40, 16, 62);

    /// The buttons by their number in `HOVER`, where they are and what they say: play,
    /// quit, the quick compile, compile all.
    /// (No quick compile any more: the game is entered with every pipeline made.)
    const BUTTONS: [(u8, [i32; 4], &str); 3] = [
        (1, [SIDE, 600, RIGHT, 652], "OYNA"),
        (2, [TABS.0, 616, TABS.1, 652], "Çık"),
        (4, [SIDE + 16, READY[3] - 50, RIGHT - 16, READY[3] - 16], "Hazırla (tüm shader ve pipeline'lar)"),
    ];
    /// Under the rows of a tab with more than fit: which part is shown, the part before on its
    /// left half and the part after on its right.
    const PAGES: [i32; 4] = [VALUE.0, ROW_TOP + ROW_STEP * PER_PAGE as i32 + 2, VALUE.1, ROW_TOP + ROW_STEP * PER_PAGE as i32 + 28];
    /// Fetches AMD's FSR files, between the preparing and PLAY; there while some are missing.
    /// 9 in `HOVER`.
    const FSR: [i32; 4] = [SIDE, READY[3] + 22, RIGHT, READY[3] + 58];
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

    /// A tab's box in the left column.
    fn tab_box(tab: usize) -> [i32; 4] {
        let top = TOP + TAB_STEP * tab as i32;
        [TABS.0, top, TABS.1, top + TAB_HEIGHT]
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
        let (tabs, rows, parts, fetch) = STATE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or((0, 0, 1, false), |s| {
            let (rows, _, parts) = on_screen(s);
            (s.pages.len(), rows.len(), parts, fetch_label(s.fsr).is_some())
        });
        if fetch && inside(rect(FSR)) {
            return 9;
        }
        if let Some(tab) = (0..tabs.min(TABS_MOST)).find(|tab| inside(rect(tab_box(*tab)))) {
            return 60 + tab as u8;
        }
        let r = rect(PAGES);
        if parts > 1 && inside(r) {
            return 40 + u8::from(x >= (r.left + r.right) / 2);
        }
        for row in 0..rows.min(PER_PAGE) {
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
            text(dc, "JustCity", [LEFT + 10, 16, RIGHT, 74], 46, 800, rgb(96, 16, 96), DT_LEFT);
            text(dc, "JustCity", [LEFT + 8, 14, RIGHT, 72], 46, 800, WHITE, DT_LEFT);
            text(dc, "Darner motoru üzerine geliştirilmiştir", [LEFT + 10, 70, RIGHT, 90], 13, 600, rgb(255, 226, 238), DT_LEFT);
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
            // The tabs, as the groups of a game's settings: the one shown is lit.
            round(dc, [TABS.0 - 6, TOP - 6, TABS.1 + 6, 608], 14, PANEL, EDGE);
            for (i, tab) in state.pages.iter().enumerate().take(TABS_MOST) {
                let at = tab_box(i);
                let (chosen, over) = (i == state.page, !asking && hover == 60 + i as u8);
                if chosen {
                    round(dc, at, 10, TRACK, PINK);
                    round(dc, [at[0] + 6, at[1] + 7, at[0] + 10, at[3] - 7], 4, PINK, PINK);
                } else if over {
                    round(dc, at, 10, CARD, EDGE);
                }
                let colour = if chosen || over { WHITE } else { SOFT };
                text(dc, &tab.name, [at[0] + 18, at[1], at[2] - 6, at[3]], 13, if chosen { 700 } else { 500 }, colour, DT_LEFT | DT_VCENTER);
            }
            let (rows, part, parts) = on_screen(state);
            // A tab with more rows than fit: its parts, the arrows (or the wheel) turn them.
            if parts > 1 {
                let turning = (!asking && (40..=41).contains(&hover)).then_some(hover - 40);
                round(dc, PAGES, 12, if turning.is_some() { TRACK } else { PANEL }, if turning.is_some() { PINK } else { EDGE });
                text(dc, &format!("{} / {parts}", part + 1), PAGES, 12, 700, PINK, DT_CENTER | DT_VCENTER);
                let turn = |side: u8| if turning == Some(side) { ORANGE } else { SOFT };
                text(dc, "‹", [PAGES[0] + 2, PAGES[1], PAGES[0] + 32, PAGES[3] - 3], 18, 700, turn(0), DT_CENTER | DT_VCENTER);
                text(dc, "›", [PAGES[2] - 32, PAGES[1], PAGES[2] - 2, PAGES[3] - 3], 18, 700, turn(1), DT_CENTER | DT_VCENTER);
            }
            let dlss = saved(&state.menu, DLSS);
            for (i, row) in rows.iter().enumerate().take(PER_PAGE) {
                // Without DLSS to upscale it the game draws at its own size: said, dimmed.
                let unused = row.var == SCALE && (matches!(dlss, "off" | "dlaa") || (dlss.is_empty() && !series_s));
                let at = value_box(i);
                // (A long name of the menu's in a smaller size, so that it fits before the box.)
                let size = match row.label.chars().count() {
                    0..=26 => 14,
                    27..=32 => 12,
                    _ => 10,
                };
                text(dc, &row.label, [ROWS_LEFT, at[1], VALUE.0 - 8, at[3]], size, 400, if unused { DIM } else { SOFT }, DT_LEFT | DT_VCENTER);
                let over = (!asking && (10..40).contains(&hover) && usize::from(hover - 10) / 2 == i).then_some((hover - 10) % 2);
                // A row of the keys page: its keys, lit while it waits for one; a click
                // anywhere in the box, so no arrows but on the sensitivity.
                let bind = row.var.strip_prefix(keys::PREFIX);
                let waits = bind.is_some() && bind == state.listening.as_deref();
                let lit = over.is_some() || waits;
                round(dc, at, 12, if lit { TRACK } else { CARD }, if lit { PINK } else { EDGE });
                // A row of the saves page: what a click on its box does.
                let act = row.var.strip_prefix(SAVE_PREFIX);
                let shown = match (bind, act) {
                    (Some(name), _) => keys_shown(state, name),
                    (None, Some(name)) => save_shown(name),
                    (None, None) => shown_value(row, &state.menu),
                };
                text(dc, &shown, at, 14, 600, if unused { DIM } else if waits { ORANGE } else { WHITE }, DT_CENTER | DT_VCENTER);
                if act.is_none() && bind.is_none_or(|name| name == keys::SENSITIVITY) {
                    let arrow = |side: u8| if over == Some(side) { ORANGE } else { DIM };
                    text(dc, "‹", [at[0] + 2, at[1], at[0] + 32, at[3] - 3], 20, 700, arrow(0), DT_CENTER | DT_VCENTER);
                    text(dc, "›", [at[2] - 32, at[1], at[2] - 2, at[3] - 3], 20, 700, arrow(1), DT_CENTER | DT_VCENTER);
                }
            }
            // Under the rows: what the row under the pointer does.
            let pointed = (!asking && (10..40).contains(&hover)).then(|| rows.get(usize::from(hover - 10) / 2)).flatten();
            if state.failed {
                para(dc, "Ayar kaydedilemedi: ayar dosyasına yazılamıyor.", ABOUT, 12, AMBER);
            } else if let Some(note) = &state.note {
                para(dc, note, ABOUT, 12, MINT);
            } else if let Some(row) = pointed.filter(|r| !r.about.is_empty()) {
                para(dc, &row.about, ABOUT, 12, SOFT);
            } else if let Some(note) = fsr_note(&state.menu, state.fsr) {
                para(dc, note, ABOUT, 12, AMBER);
            } else {
                para(dc, "Soldan bir başlık seç, ayarı oklarla değiştir. Değişiklikler anında kaydedilir; bir ayarın üstüne gelince ne yaptığı burada yazar.", ABOUT, 12, DIM);
            }
            // The language switch: the one in use is bright.
            let turkish = crate::lang::turkish();
            round(dc, LANGUAGE, 12, PANEL, if !asking && hover == 8 { PINK } else { EDGE });
            let middle = (LANGUAGE[0] + LANGUAGE[2]) / 2;
            text(dc, "TR", [LANGUAGE[0], LANGUAGE[1], middle, LANGUAGE[3]], 13, 700, if turkish { WHITE } else { DIM }, DT_CENTER | DT_VCENTER);
            text(dc, "EN", [middle, LANGUAGE[1], LANGUAGE[2], LANGUAGE[3]], 13, 700, if turkish { DIM } else { WHITE }, DT_CENTER | DT_VCENTER);
            guess(dc, state);
            ready(dc, state, if asking { 0 } else { hover });
            if let Some(label) = fetch_label(state.fsr) {
                button(dc, FSR, label, false, !asking && hover == 9, 13);
            }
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
        // A row of the keys page waits for a key: the next key, mouse button or wheel notch
        // is that key, and nothing else of the window answers it (Enter would start the game).
        if LISTENING.load(Ordering::Relaxed) {
            let key = match message {
                WM_KEYDOWN | WM_SYSKEYDOWN if wparam == VK_ESCAPE => {
                    cancel_listening();
                    redraw();
                    return 0;
                }
                WM_KEYDOWN | WM_SYSKEYDOWN => Some(u8::try_from(wparam).unwrap_or(0)),
                WM_LBUTTONDOWN => {
                    SWALLOW_UP.store(true, Ordering::Relaxed);
                    Some(1)
                }
                WM_RBUTTONDOWN => Some(2),
                WM_MBUTTONDOWN => Some(4),
                // The high word: XBUTTON1 is Mouse4, XBUTTON2 Mouse5.
                WM_XBUTTONDOWN => Some(if (wparam >> 16 & 0xFFFF) == 2 { 6 } else { 5 }),
                WM_MOUSEWHEEL => Some(if ((wparam >> 16 & 0xFFFF) as i16) > 0 { 0x0E } else { 0x0F }),
                WM_KILLFOCUS => {
                    cancel_listening();
                    redraw();
                    None
                }
                _ => None,
            };
            if let Some(vk) = key {
                heard(vk);
                redraw();
                return 0;
            }
        }
        unsafe {
            match message {
                WM_ERASEBKGND => return 1,
                // (A release with no press of ours before it is a click again.)
                WM_LBUTTONDOWN => SWALLOW_UP.store(false, Ordering::Relaxed),
                WM_LBUTTONUP if SWALLOW_UP.swap(false, Ordering::Relaxed) => return 0,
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
                        9 => {
                            // (The window's handle as a number: the waiting thread only asks
                            // for a repaint with it, which any thread may.)
                            let window = hwnd as usize;
                            fetch_fsr(move || {
                                // SAFETY: a repaint asked of a window; one that is gone refuses.
                                unsafe { InvalidateRect(window as HWND, std::ptr::null(), 0) };
                            });
                            redraw();
                        }
                        page @ 40..=41 => {
                            turn_page(if page == 41 { 1 } else { -1 }, true);
                            HOVER.store(thing_at(x, y), Ordering::Relaxed);
                            redraw();
                        }
                        tab @ 60.. => {
                            choose_tab(usize::from(tab - 60));
                            HOVER.store(thing_at(x, y), Ordering::Relaxed);
                            redraw();
                        }
                        arrow => {
                            let arrow = usize::from(arrow - 10);
                            match save_row(arrow / 2) {
                                Some(name) => save_click(&name, hwnd as usize),
                                None => step(arrow / 2, if arrow % 2 == 1 { 1 } else { -1 }),
                            }
                            redraw();
                        }
                    }
                    return 0;
                }
                WM_MOUSEWHEEL if !ASKING.load(Ordering::Relaxed) => {
                    // The wheel turns a long tab's parts: towards the player is further down.
                    let delta = (wparam >> 16 & 0xFFFF) as i16;
                    if delta != 0 {
                        turn_page(if delta < 0 { 1 } else { -1 }, false);
                        HOVER.store(0, Ordering::Relaxed);
                        redraw();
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

    /// The keys page writes the file's own form: one key replaces a row's, a key another
    /// row had is taken from it (the rows swap when that leaves it empty), and no line is
    /// ever left without a key, which the game's reader refuses.
    #[test]
    fn a_key_is_bound_alone_and_taken_from_the_row_that_had_it() {
        let file = "# note
Sensitivity = 0.135
MoveUp = W
A = Shift, Enter
Y = F
";
        // a free key: only that row changes, comments and other rows as they were
        let (out, from) = keys::bound(file, "MoveUp", "N");
        assert_eq!(out, "# note
Sensitivity = 0.135
MoveUp = N
A = Shift, Enter
Y = F
");
        assert_eq!(from, None);
        // the only key of another row: the two swap
        let (out, from) = keys::bound(file, "MoveUp", "F");
        assert_eq!((keys::keys_of(&out, "MoveUp"), keys::keys_of(&out, "Y")), (vec!["F".to_owned()], vec!["W".to_owned()]));
        assert_eq!(from, Some("Araca bin / in (Y)"));
        // one of two keys of another row: that row keeps its other key
        let (out, _) = keys::bound(file, "Y", "enter");
        assert_eq!((keys::keys_of(&out, "Y"), keys::keys_of(&out, "A")), (vec!["enter".to_owned()], vec!["Shift".to_owned()]));
        // a row with no key takes another's only key: that row's line goes, none is left empty
        let (out, _) = keys::bound(file, "X", "F");
        assert!(keys::keys_of(&out, "Y").is_empty() && !out.contains("Y ="), "{out}");
        assert!(out.lines().all(|l| l.starts_with('#') || !l.trim_end().ends_with('=')), "{out}");
        // the row's own key again: nothing else moves
        assert_eq!(keys::bound(file, "MoveUp", "W").0, file);
        // names as the game's reader has them, and the sensitivity's steps
        assert_eq!((keys::name(b'N'), keys::name(1), keys::name(0x0E), keys::name(0x71)), ("N".into(), "Mouse1".into(), "WheelUp".into(), "0x71".into()));
        assert_eq!(keys::said("0x71"), "F2");
        assert_eq!(keys::value(&keys::sensitivity(file, 1), keys::SENSITIVITY), "0.150");
        assert_eq!(keys::value(&keys::sensitivity("", -100), keys::SENSITIVITY), "0.015");
        // every row of the page is a name the default file binds
        for (name, _) in keys::ROWS {
            assert!(!keys::keys_of(crate::play::MNK_BINDINGS, name).is_empty(), "{name}");
        }
        let all = pages();
        let page = all.iter().find(|p| p.rows.iter().any(|r| r.var == "BIND:MoveUp")).expect("the keys page");
        assert_eq!(page.rows.len(), keys::ROWS.len() + 3);
    }

    #[test]
    fn a_row_steps_through_its_values_and_wraps() {
        let all = pages();
        let dlss = all[0].rows.iter().find(|r| r.var == DLSS).unwrap();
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
    fn every_setting_of_the_menu_has_its_row() {
        let all = pages();
        assert!(all.iter().all(|p| !p.rows.is_empty()));
        let has = |var: &str| all.iter().any(|p| p.rows.iter().any(|r| r.var == var));
        for row in darner_hle::launcher_rows() {
            assert!(has(row.var), "{} has no row", row.var);
        }
        assert!(has(SCALE) && has("DARNER_REFLEX") && has("DARNER_VICE_MOD"));
    }

    #[test]
    fn a_preset_sets_its_rows_and_a_row_of_one_makes_it_custom() {
        let has = |out: &[(String, String)], k: &str, v: &str| out.iter().any(|(a, b)| a == k && b == v);
        let out = changes(&[], PRESET, "low");
        assert!(has(&out, PRESET, "low") && has(&out, CONSOLE, "series-s") && has(&out, DLSS, "performance"));
        assert!(has(&changes(&[], CONSOLE, "series-x"), PRESET, "custom"));
        // a row no preset sets leaves the preset alone
        assert_eq!(changes(&[], "DARNER_VICE_MOD", "0").len(), 1);
    }

    #[test]
    fn the_menu_capitals_are_said_as_text() {
        assert_eq!(pretty("FRAME GENERATION", false), "Frame generation");
        assert_eq!(pretty("STATS PANEL (F3)", false), "Stats panel (F3)");
        assert_eq!(pretty("DLSS MODEL", false), "DLSS model");
        assert_eq!(pretty("1920X1080 TO 2560X1440", false), "1920x1080 to 2560x1440");
        assert_eq!(pretty("IŞIK TAHMİNİ", true), "Işık tahmini");
        assert_eq!(pretty("ONE. TWO", false), "One. Two");
    }

    #[test]
    fn the_scene_size_is_shown_in_pixels() {
        let all = pages();
        let scale = all[0].rows.iter().find(|r| r.var == SCALE).unwrap();
        assert_eq!(shown_value(scale, &menu(&[(CONSOLE, "series-s"), (SCALE, "50")])), "960x540  ·  %50");
        assert_eq!(shown_value(scale, &menu(&[(CONSOLE, "series-x"), (RES, "1440"), (SCALE, "50")])), "1280x720  ·  %50");
        // nothing chosen: the DLSS mode's own size; without DLSS the game's
        assert_eq!(shown_value(scale, &menu(&[(CONSOLE, "series-s"), (DLSS, "performance")])), "960x540  ·  otomatik");
        assert_eq!(shown_value(scale, &menu(&[(CONSOLE, "series-s"), (DLSS, "off"), (SCALE, "50")])), "1280x720");
    }

    #[test]
    fn the_other_profiles_size_is_not_a_row() {
        let s = menu(&[(CONSOLE, "series-s")]);
        assert!(hidden(RES, &s) && !hidden(S_RES, &s) && !hidden(SCALE, &s));
        let x = menu(&[(CONSOLE, "series-x")]);
        assert!(!hidden(RES, &x) && hidden(S_RES, &x));
    }

    #[test]
    fn names_and_numbers_are_said_shortly() {
        assert_eq!(short_name("NVIDIA GeForce RTX 4050 Laptop GPU"), "RTX 4050 Laptop GPU");
        assert_eq!(short_name("13th Gen Intel(R) Core(TM) i5-13500H"), "i5-13500H");
        assert_eq!(short_name(""), "bilinmiyor");
        assert_eq!(range((18, 23)), "18–23");
        let e = Estimate { rendered: (16, 21), shown: Some((27, 35)), cpu_bound: true, short_of_memory: false };
        assert_eq!(guess_lines(&e), ("16–21 FPS".to_owned(), "Frame generation ile ekranda: 27–35".to_owned()));
    }
}
