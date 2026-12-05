//! JustCity: a rough guess of the frame rate in the open world for the launcher's window,
//! from the card and the processor by their names and the settings chosen.
//!
//! It is a guess and the window says so. One PC was measured (RTX 4050 Laptop 6 GB,
//! i5-13500H, 2026-12-04): in the busiest places (6,000 draws and more) 18 fps with the
//! Series S picture at 720 lines and 21 at 540, frame generation off; its player sees 20 to
//! 35 in the open world. The busy frame is taken as 26 ms of the processor's work, 12 ms of
//! the card's that does not depend on the picture's size and 17.5 ms that grows with its
//! pixels; a quiet place has half of the first two. Other cards and processors scale those
//! by a score read from their names. The guess is the range from a busy place to a quiet one.

/// What the launcher found of the PC.
#[derive(Clone, Default, Debug)]
pub(crate) struct Pc {
    pub(crate) gpu: String,
    pub(crate) vram_mb: u64,
    pub(crate) cpu: String,
    pub(crate) ram_gb: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Estimate {
    /// Frames the game renders a second: in a busy place, in a quiet one.
    pub(crate) rendered: (u32, u32),
    /// Frames shown with frame generation on: from, to.
    pub(crate) shown: Option<(u32, u32)>,
    /// The processor takes more of the frame than the card.
    pub(crate) cpu_bound: bool,
    /// The card has less memory than the settings want.
    pub(crate) short_of_memory: bool,
}

/// The first run of ASCII digits in `text` that is `len` long, as a number.
fn number_of(text: &str, len: usize) -> Option<u32> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i - start == len {
                return text[start..i].parse().ok();
            }
        } else {
            i += 1;
        }
    }
    None
}

/// The card against an RTX 4050 Laptop (1.0), from its name.
pub(crate) fn gpu_score(name: &str) -> f64 {
    let n = name.to_ascii_lowercase();
    if n.contains("rtx") || n.contains("gtx") {
        let Some(model) = number_of(&n, 4) else { return 0.3 };
        let tier = match model % 100 {
            90.. => 3.2,
            80.. => 2.5,
            70.. => 1.9,
            60.. => 1.4,
            _ => 1.0,
        };
        let series = match model / 100 {
            50.. => 1.25,
            40.. => 1.0,
            30.. => 0.75,
            20.. => 0.6,
            _ => 0.3,
        };
        let more = if n.contains(" ti") { 1.12 } else { 1.0 } * if n.contains("super") { 1.08 } else { 1.0 };
        // The measured card is a laptop's: a desktop card of the same name is faster.
        let desktop = if n.contains("laptop") || n.contains("max-q") { 1.0 } else { 1.15 };
        return tier * series * more * desktop;
    }
    if n.contains("rx ") || n.contains("rx-") {
        let Some(model) = number_of(&n, 4) else { return 0.4 };
        let tier = match model % 1000 / 100 {
            9.. => 2.8,
            8 => 2.2,
            7 => 1.7,
            6 => 1.2,
            _ => 0.8,
        };
        let series = match model / 1000 {
            9.. => 1.15,
            7 | 8 => 1.0,
            6 => 0.8,
            _ => 0.6,
        };
        return tier * series * if n.contains(" xt") { 1.1 } else { 1.0 };
    }
    if n.contains("arc") {
        return 0.9;
    }
    // A processor's own graphics.
    if n.contains("intel") || n.contains("uhd") || n.contains("iris") || n.contains("vega") || n.contains("radeon") {
        return 0.15;
    }
    0.6
}

/// The processor against an i5-13500H (1.0), from its name.
pub(crate) fn cpu_score(name: &str) -> f64 {
    let n = name.to_ascii_lowercase();
    // A low-power laptop part: "...U" at the model's end.
    let low_power = n.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| {
        word.len() >= 5 && word.ends_with('u') && word[..word.len() - 1].bytes().all(|b| b.is_ascii_digit())
    });
    let low = if low_power { 0.78 } else { 1.0 };
    if n.contains("ryzen") {
        let series = match number_of(&n, 4).map_or(5, |m| m / 1000) {
            9.. => 1.15,
            8 => 1.0,
            7 => 1.05,
            5 | 6 => 0.9,
            3 | 4 => 0.72,
            _ => 0.58,
        };
        return series * if n.contains("x3d") { 1.2 } else { 1.0 } * low;
    }
    if n.contains("core(tm) ultra") || n.contains("core ultra") {
        return 1.05 * low;
    }
    if n.contains("intel") {
        let generation = number_of(&n, 5).map(|m| m / 1000).or_else(|| number_of(&n, 4).map(|m| m / 1000));
        let generation = match generation {
            Some(14..) => 1.05,
            Some(13) => 1.0,
            Some(12) => 0.95,
            Some(11) => 0.8,
            Some(10) => 0.72,
            Some(8 | 9) => 0.65,
            Some(_) => 0.5,
            None => 0.7,
        };
        let class = if n.contains("i9") {
            1.12
        } else if n.contains("i7") {
            1.07
        } else if n.contains("i3") {
            0.9
        } else {
            1.0
        };
        return generation * class * low;
    }
    0.8
}

/// The guess for `pc` with the settings `saved` gives by their names (`DARNER_MENU_...`).
pub(crate) fn estimate<'a>(pc: &Pc, saved: impl Fn(&str) -> &'a str) -> Estimate {
    let series_s = saved("DARNER_MENU_CONSOLE") != "series-x";
    let dlss = saved("DARNER_MENU_DLSS");
    // The scene's pixels against 1280x720.
    let pixels = if series_s {
        let lines: f64 = if dlss == "off" || dlss == "dlaa" { 720.0 } else { saved("DARNER_MENU_S_RES").parse().unwrap_or(720.0) };
        (lines / 720.0).powi(2)
    } else {
        let output = match saved("DARNER_MENU_RES") {
            "4k" => 9.0,
            "1440" => 4.0,
            _ => 2.25,
        };
        output
            * match dlss {
                "quality" => 0.44,
                "balanced" => 0.33,
                "performance" => 0.25,
                "ultraperformance" => 0.11,
                _ => 1.0,
            }
    };
    // A scene size of the player's own (`DARNER_DLSS_SCALE`, a share of the picture) in
    // place of the DLSS mode's.
    let custom = saved("DARNER_DLSS_SCALE").parse::<f64>().ok().filter(|p| (33.0..=66.0).contains(p) && dlss != "off" && dlss != "dlaa");
    let pixels = match custom {
        Some(percent) if series_s => (1080.0 * percent / 100.0 / 720.0).powi(2),
        Some(percent) => {
            let output = match saved("DARNER_MENU_RES") {
                "4k" => 9.0,
                "1440" => 4.0,
                _ => 2.25,
            };
            output * (percent / 100.0).powi(2)
        }
        None => pixels,
    };
    let framegen = saved("DARNER_MENU_FRAMEGEN").parse::<u32>().ok().filter(|n| (2..=6).contains(n));
    // AMD's FSR 3 doubles only.
    let framegen = framegen.map(|n| if saved("DARNER_MENU_FG_TYPE") == "fsr" { 2 } else { n });
    // The card's memory the settings want, in GB.
    let wanted = match saved("DARNER_TEXTURE_QUALITY") {
        "low" => 4.0,
        "half" => 5.0,
        "medium" => 6.0,
        "high" => 7.0,
        _ => 8.0,
    } + if series_s { 0.0 } else { 2.0 }
        + if framegen.is_some() { 1.5 } else { 0.0 };
    let has = (pc.vram_mb as f64 / 1024.0).round();
    let short = if pc.vram_mb == 0 { 0.0 } else { (wanted - has).max(0.0) };
    let crowded = (1.0 + 0.15 * short).min(1.6);

    let (cpu, gpu) = (cpu_score(&pc.cpu).max(0.1), gpu_score(&pc.gpu).max(0.05));
    let cpu_ms = 26.0 / cpu * if series_s { 1.0 } else { 1.15 };
    let fixed_ms = 12.0 * if series_s { 1.0 } else { 1.3 } * crowded / gpu;
    let pixel_ms = 17.5 * pixels / gpu;
    let cap = saved("DARNER_MENU_FPS").parse::<f64>().ok().filter(|c| (1.0..1000.0).contains(c)).unwrap_or(f64::MAX);
    // `busy`: how much of the busiest place's work there is to do.
    let fps = |busy: f64| {
        let frame_ms = (cpu_ms + fixed_ms) * busy + pixel_ms;
        (1000.0 / (frame_ms * if framegen.is_some() { 1.08 } else { 1.0 })).min(cap)
    };
    let range = |times: f64| (((fps(1.0) * times).floor() as u32).max(1), ((fps(0.5) * times).round() as u32).max(2));
    Estimate {
        rendered: range(1.0),
        shown: framegen.map(|n| range(0.85 * f64::from(n))),
        cpu_bound: cpu_ms > fixed_ms + pixel_ms,
        short_of_memory: short > 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measured() -> Pc {
        Pc { gpu: "NVIDIA GeForce RTX 4050 Laptop GPU".into(), vram_mb: 6141, cpu: "13th Gen Intel(R) Core(TM) i5-13500H".into(), ram_gb: 32 }
    }

    fn with<'a>(lines: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> &'a str {
        move |name| lines.iter().find(|(k, _)| *k == name).map_or("", |(_, v)| *v)
    }

    #[test]
    fn the_measured_pc_gets_what_it_measured() {
        let pc = measured();
        assert!((gpu_score(&pc.gpu) - 1.0).abs() < 1e-9 && (cpu_score(&pc.cpu) - 1.0).abs() < 1e-9);
        let base = [("DARNER_MENU_CONSOLE", "series-s"), ("DARNER_MENU_DLSS", "quality"), ("DARNER_TEXTURE_QUALITY", "medium"), ("DARNER_MENU_FRAMEGEN", "0"), ("DARNER_MENU_FPS", "1000")];
        let mut at_720 = base.to_vec();
        at_720.push(("DARNER_MENU_S_RES", "720"));
        let e = estimate(&pc, with(&at_720));
        assert_eq!(e.rendered.0, 18, "{e:?}");
        assert_eq!((e.shown, e.short_of_memory), (None, false));
        let mut at_540 = base.to_vec();
        at_540.push(("DARNER_MENU_S_RES", "540"));
        let e = estimate(&pc, with(&at_540));
        // what its player sees: 20 to 35
        assert!((20..=21).contains(&e.rendered.0) && (33..=36).contains(&e.rendered.1), "{e:?}");
    }

    #[test]
    fn names_are_read_as_scores() {
        assert!(gpu_score("NVIDIA GeForce RTX 4090") > gpu_score("NVIDIA GeForce RTX 4070 Ti"));
        assert!(gpu_score("NVIDIA GeForce RTX 4070 Ti") > gpu_score("NVIDIA GeForce RTX 4070"));
        assert!(gpu_score("NVIDIA GeForce RTX 3060") > gpu_score("NVIDIA GeForce GTX 1650"));
        assert!(gpu_score("AMD Radeon RX 7800 XT") > gpu_score("AMD Radeon RX 6600"));
        assert!(gpu_score("Intel(R) UHD Graphics") < 0.2);
        assert!(cpu_score("AMD Ryzen 7 7800X3D 8-Core Processor") > cpu_score("AMD Ryzen 5 3600 6-Core Processor"));
        assert!(cpu_score("Intel(R) Core(TM) i7-8565U CPU @ 1.80GHz") < cpu_score("Intel(R) Core(TM) i7-8700K CPU @ 3.70GHz"));
    }

    #[test]
    fn frame_generation_and_a_cap_show_in_the_guess() {
        let pc = measured();
        let lines = [("DARNER_MENU_CONSOLE", "series-s"), ("DARNER_MENU_DLSS", "quality"), ("DARNER_MENU_S_RES", "720"), ("DARNER_TEXTURE_QUALITY", "medium"), ("DARNER_MENU_FRAMEGEN", "2")];
        let e = estimate(&pc, with(&lines));
        let shown = e.shown.expect("frame generation is on");
        assert!(shown.0 > e.rendered.0 && e.short_of_memory, "{e:?}");
        let capped = [("DARNER_MENU_CONSOLE", "series-s"), ("DARNER_MENU_S_RES", "360"), ("DARNER_MENU_DLSS", "ultraperformance"), ("DARNER_TEXTURE_QUALITY", "low"), ("DARNER_MENU_FPS", "10")];
        assert!(estimate(&pc, with(&capped)).rendered.1 <= 12);
    }
}
