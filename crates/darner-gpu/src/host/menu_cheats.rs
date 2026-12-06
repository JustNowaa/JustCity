//! JustCity: the rows of the F1 menu's CHEATS page: what each shows, and the cheat a click or
//! Enter on it asks of the game (`crate::cheats`, made by `darner_hle::title_cheats`).
//!
//! The cheats themselves are ReVIctory's (https://github.com/ReTerryDavis/ReVIctory,
//! GPL-3.0-or-later): the game's own functions, called on its own task queue, each only after
//! the title's code at its addresses compared equal to what it was written for. A cheat whose
//! code differs shows `UNAVAILABLE` and is never asked. Story mode only; all of them are off
//! at every start and nothing here is saved.
//!
//! The TRAFFIC, PEDESTRIANS and CLEAR AREA rows are made by the game's script natives
//! instead (`darner_hle::title_natives`), as ViceMenu's World section makes them
//! (https://github.com/0x000NULL/vicehook, MIT; native names and ids from ScriptHook VI's
//! NativeDB, CC BY 4.0): each native is called only under the id its own code states.

use crate::cheats::{self as feed, Cheat, Outcome, VehicleEntry, WeaponEntry, WeatherEntry};

/// A row of the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Id {
    God,
    Heal,
    NeverWanted,
    ClearWanted,
    WantedUp,
    WantedDown,
    Stamina,
    Weapon,
    Ammo,
    Vehicle,
    Repair,
    VehicleGod,
    Flip,
    Delete,
    Hour,
    FreezeTime,
    Weather,
    NextWeather,
    Traffic,
    Peds,
    ClearPeds,
    ClearVehicles,
    Refresh,
}

/// What a row is: on or off, done once, or one of a list picked first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Toggle,
    Action,
    Pick,
}

pub(super) struct Entry {
    pub(super) label: &'static str,
    pub(super) id: Id,
    /// The first of the three lines under the list.
    pub(super) about: &'static str,
}

const fn e(label: &'static str, id: Id, about: &'static str) -> Entry {
    Entry { label, id, about }
}

/// The page's rows, top to bottom.
pub(super) const ROWS: &[Entry] = &[
    e("GOD MODE", Id::God, "YOUR HEALTH IS REFILLED ALL THE TIME."),
    e("HEAL", Id::Heal, "YOUR HEALTH BACK TO FULL."),
    e("NEVER WANTED", Id::NeverWanted, "THE WANTED LEVEL IS KEPT AT ZERO."),
    e("CLEAR WANTED LEVEL", Id::ClearWanted, "THE POLICE STOP LOOKING FOR YOU."),
    e("WANTED LEVEL +1", Id::WantedUp, "ONE STAR MORE."),
    e("WANTED LEVEL -1", Id::WantedDown, "ONE STAR LESS."),
    e("INFINITE STAMINA", Id::Stamina, "RUNNING DOES NOT TIRE YOU."),
    e("GIVE WEAPON", Id::Weapon, "THE WEAPON PICKED, WITH FULL AMMO, INTO YOUR HAND."),
    e("INFINITE AMMO", Id::Ammo, "THE WEAPON IN YOUR HAND NEVER RUNS OUT."),
    e("SPAWN VEHICLE", Id::Vehicle, "THE VEHICLE PICKED APPEARS AND YOU SIT IN IT."),
    e("REPAIR VEHICLE", Id::Repair, "THE VEHICLE YOU ARE IN IS REPAIRED."),
    e("VEHICLE GOD MODE", Id::VehicleGod, "THE VEHICLE YOU ARE IN IS KEPT REPAIRED."),
    e("FLIP VEHICLE", Id::Flip, "THE VEHICLE YOU ARE IN IS PUT BACK ON ITS WHEELS."),
    e("DELETE VEHICLE", Id::Delete, "THE VEHICLE YOU ARE IN, OR THE LAST ONE CALLED, IS REMOVED."),
    e("TIME OF DAY", Id::Hour, "THE GAME'S CLOCK IS SET TO THE HOUR PICKED."),
    e("FREEZE TIME", Id::FreezeTime, "THE GAME'S CLOCK STANDS STILL."),
    e("WEATHER", Id::Weather, "THE WEATHER PICKED, AT ONCE."),
    e("NEXT WEATHER", Id::NextWeather, "THE NEXT WEATHER OF THE GAME'S LIST."),
    e("TRAFFIC", Id::Traffic, "NEW VEHICLES PUT ON THE ROADS. THOSE THERE LEAVE IN TIME."),
    e("PEDESTRIANS", Id::Peds, "NEW PEOPLE PUT ON THE STREETS. THOSE THERE LEAVE IN TIME."),
    e("REMOVE PEOPLE NEARBY", Id::ClearPeds, "EVERYONE THE GAME HAS AROUND YOU IS REMOVED, STREET BY STREET AS FAR AS THEY CAN BE FOUND."),
    e("REMOVE VEHICLES NEARBY", Id::ClearVehicles, "EVERY VEHICLE FOUND AROUND YOU IS REMOVED WITH THE PEOPLE IN IT. NOT YOURS. ONE THE GAME WILL NOT DELETE IS HIDDEN."),
    e("REFRESH LISTS", Id::Refresh, "READS THE GAME'S VEHICLES, WEAPONS AND WEATHERS AGAIN."),
];

const ABOUT_TOGGLE: &str = "ENTER OR A CLICK TURNS IT ON OR OFF. OFF AT EVERY START.";
const ABOUT_ACTION: &str = "ENTER OR A CLICK DOES IT ONCE.";
const ABOUT_PICK: &str = "LEFT/RIGHT OR A CLICK ON THE VALUE PICKS ONE.";
const ABOUT_PICK_DO: &str = "ENTER OR A CLICK ON THE NAME DOES IT.";
const ABOUT_STORY: &str = "STORY MODE ONLY. MADE BY THE GAME'S OWN CODE (REVICTORY).";
const ABOUT_LEVEL: &str = "LEFT/RIGHT, ENTER OR A CLICK PICKS A LEVEL. AT ONCE.";
const ABOUT_NATIVES: &str = "STORY MODE ONLY. THE GAME'S SCRIPT COMMANDS (VICEHOOK).";
/// The density rows' levels, as `crate::cheats` counts them.
const LEVELS: [&str; 4] = ["NORMAL", "50%", "25%", "NONE"];
/// The note under the list while nothing was asked.
pub(super) const NOTE: &str = "CHEATS: STORY MODE ONLY. NOTHING IS SAVED.";

pub(super) const UNAVAILABLE: &str = "UNAVAILABLE";
pub(super) const CHECKING: &str = "CHECKING";
const NO_LIST: &str = "NO LIST YET";
const DO_IT: &str = "DO IT";

impl Id {
    pub(super) fn kind(self) -> Kind {
        match self {
            Id::God | Id::NeverWanted | Id::Stamina | Id::Ammo | Id::VehicleGod | Id::FreezeTime => Kind::Toggle,
            Id::Weapon | Id::Vehicle | Id::Hour | Id::Weather | Id::Traffic | Id::Peds => Kind::Pick,
            _ => Kind::Action,
        }
    }

    /// Whether the row's toggle is on now, as the game's side said last.
    fn on(self) -> bool {
        match self {
            Id::God => feed::god_mode(),
            Id::NeverWanted => feed::never_wanted(),
            Id::Stamina => feed::infinite_stamina(),
            Id::Ammo => feed::infinite_ammo(),
            Id::VehicleGod => feed::vehicle_god_mode(),
            Id::FreezeTime => feed::freeze_time(),
            _ => false,
        }
    }

    /// Whether the row is made by the game's script natives, not by a [`Cheat`].
    fn native(self) -> bool {
        matches!(self, Id::Traffic | Id::Peds | Id::ClearPeds | Id::ClearVehicles)
    }

    /// A cheat of the row's kind (its values do not matter): what the game's side allowed or
    /// refused is looked up by it.
    fn probe(self) -> Cheat {
        match self {
            // (Never asked for: these rows do not go through a cheat.)
            Id::Traffic | Id::Peds | Id::ClearPeds | Id::ClearVehicles => Cheat::RefreshCatalogs,
            Id::God => Cheat::GodMode(true),
            Id::Heal => Cheat::Heal,
            Id::NeverWanted => Cheat::NeverWanted(true),
            Id::ClearWanted => Cheat::ClearWanted,
            Id::WantedUp => Cheat::WantedUp,
            Id::WantedDown => Cheat::WantedDown,
            Id::Stamina => Cheat::InfiniteStamina(true),
            Id::Weapon => Cheat::GiveWeapon { hash: 0, equip: true },
            Id::Ammo => Cheat::InfiniteAmmo(true),
            Id::Vehicle => Cheat::SpawnVehicle { hash: 0, warp_in: true },
            Id::Repair => Cheat::RepairVehicle,
            Id::VehicleGod => Cheat::VehicleGodMode(true),
            Id::Flip => Cheat::FlipVehicle,
            Id::Delete => Cheat::DeleteVehicle,
            Id::Hour => Cheat::SetTime { hour: 12, minute: 0 },
            Id::FreezeTime => Cheat::FreezeTime(true),
            Id::Weather => Cheat::SetWeather { index: 0, lock: false },
            Id::NextWeather => Cheat::NextWeather,
            Id::Refresh => Cheat::RefreshCatalogs,
        }
    }
}

/// The three lines under the list for row `i`.
pub(super) fn about(i: usize) -> [&'static str; 3] {
    let Some(row) = ROWS.get(i) else { return [""; 3] };
    if row.id.native() {
        return [row.about, if matches!(row.id, Id::ClearPeds | Id::ClearVehicles) { ABOUT_ACTION } else { ABOUT_LEVEL }, ABOUT_NATIVES];
    }
    match row.id.kind() {
        Kind::Toggle => [row.about, ABOUT_TOGGLE, ABOUT_STORY],
        Kind::Action => [row.about, ABOUT_ACTION, ABOUT_STORY],
        Kind::Pick => [row.about, ABOUT_PICK, ABOUT_PICK_DO],
    }
}

/// How a row's value is to be coloured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tone {
    On,
    Off,
    Plain,
    Missing,
}

/// What the game's side says now, read once for a picture or a click.
pub(super) struct Snap {
    /// Why no cheat can be taken at all, if so.
    unavailable: Option<String>,
    /// Each kind of cheat, allowed or not; `None`: the game's code is not compared yet.
    each: Option<Vec<(Cheat, Result<(), String>)>>,
    vehicles: Vec<VehicleEntry>,
    weapons: Vec<WeaponEntry>,
    weathers: Vec<WeatherEntry>,
    /// Whether the natives' rows can be used; `None`: not known yet.
    natives: Option<Result<(), String>>,
}

impl Snap {
    pub(super) fn take() -> Snap {
        Snap {
            natives: feed::natives(),
            unavailable: feed::cheats_unavailable(),
            each: feed::cheats().each,
            vehicles: feed::vehicles(),
            weapons: feed::weapons(),
            weathers: feed::weathers().entries,
        }
    }

    /// Whether row `id` can be used: `None` while that is not known yet.
    fn row_ready(&self, id: Id) -> Option<bool> {
        if !id.native() {
            return self.ready(id.probe());
        }
        if self.unavailable.is_some() {
            return Some(false);
        }
        Some(self.natives.as_ref()?.is_ok())
    }

    /// Whether `cheat`'s kind can be asked: `None` while that is not known yet.
    fn ready(&self, cheat: Cheat) -> Option<bool> {
        if self.unavailable.is_some() {
            return Some(false);
        }
        let each = self.each.as_ref()?;
        Some(each.iter().any(|(kind, allowed)| *kind == cheat.kind() && allowed.is_ok()))
    }
}

/// A name of the game's as a row shows it: upper case, as the rest of the menu.
fn shown_name(name: &str) -> String {
    name.trim().to_uppercase()
}

/// What the player picked on the page's lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Picks {
    vehicle: usize,
    weapon: usize,
    weather: usize,
    hour: u8,
    /// The lists were asked for once.
    asked: bool,
}

impl Picks {
    pub(super) const fn new() -> Picks {
        Picks { vehicle: 0, weapon: 0, weather: 0, hour: 12, asked: false }
    }

    /// The cheat Enter on `id` asks for; `None`: its list is still empty.
    fn cheat(&self, id: Id, snap: &Snap) -> Option<Cheat> {
        Some(match id {
            Id::God => Cheat::GodMode(!id.on()),
            Id::NeverWanted => Cheat::NeverWanted(!id.on()),
            Id::Stamina => Cheat::InfiniteStamina(!id.on()),
            Id::Ammo => Cheat::InfiniteAmmo(!id.on()),
            Id::VehicleGod => Cheat::VehicleGodMode(!id.on()),
            Id::FreezeTime => Cheat::FreezeTime(!id.on()),
            Id::Weapon => {
                let w = snap.weapons.get(self.weapon.min(snap.weapons.len().checked_sub(1)?))?;
                Cheat::GiveWeapon { hash: w.hash, equip: true }
            }
            Id::Vehicle => {
                let v = snap.vehicles.get(self.vehicle.min(snap.vehicles.len().checked_sub(1)?))?;
                Cheat::SpawnVehicle { hash: v.hash, warp_in: true }
            }
            Id::Weather => {
                let w = snap.weathers.get(self.weather.min(snap.weathers.len().checked_sub(1)?))?;
                Cheat::SetWeather { index: w.index, lock: false }
            }
            Id::Hour => Cheat::SetTime { hour: self.hour, minute: 0 },
            other => other.probe(),
        })
    }

    /// Row `i`'s value as it is shown, how it is coloured, and whether it stands between
    /// arrows (one of a list).
    pub(super) fn shown(&self, i: usize, snap: &Snap) -> (String, Tone, bool) {
        let Some(row) = ROWS.get(i) else { return (String::new(), Tone::Missing, false) };
        let id = row.id;
        match snap.row_ready(id) {
            Some(true) => {}
            Some(false) => return (UNAVAILABLE.to_owned(), Tone::Missing, false),
            None => return (CHECKING.to_owned(), Tone::Missing, false),
        }
        let nth = |at: usize, n: usize, name: String| format!("{name} {}/{n}", at.min(n - 1) + 1);
        match id {
            _ if id.kind() == Kind::Toggle => {
                if id.on() {
                    ("ON".to_owned(), Tone::On, false)
                } else {
                    ("OFF".to_owned(), Tone::Off, false)
                }
            }
            Id::Weapon if snap.weapons.is_empty() => (NO_LIST.to_owned(), Tone::Missing, false),
            Id::Vehicle if snap.vehicles.is_empty() => (NO_LIST.to_owned(), Tone::Missing, false),
            Id::Weather if snap.weathers.is_empty() => (NO_LIST.to_owned(), Tone::Missing, false),
            Id::Weapon => {
                let n = snap.weapons.len();
                (nth(self.weapon, n, shown_name(&snap.weapons[self.weapon.min(n - 1)].name)), Tone::Plain, true)
            }
            Id::Vehicle => {
                let n = snap.vehicles.len();
                (nth(self.vehicle, n, shown_name(&snap.vehicles[self.vehicle.min(n - 1)].display_label())), Tone::Plain, true)
            }
            Id::Weather => {
                let n = snap.weathers.len();
                (nth(self.weather, n, shown_name(&snap.weathers[self.weather.min(n - 1)].name)), Tone::Plain, true)
            }
            Id::Hour => (format!("{:02}:00", self.hour), Tone::Plain, true),
            Id::Traffic | Id::Peds => {
                let level = if id == Id::Traffic { feed::native_traffic() } else { feed::native_peds() } as usize;
                (LEVELS[level.min(3)].to_owned(), if level == 0 { Tone::Off } else { Tone::On }, true)
            }
            _ => (DO_IT.to_owned(), Tone::Plain, false),
        }
    }

    /// A press on row `i`: `step` -1 or +1 picks the one before or after on a list (and does
    /// what Enter does on the other rows), 0 is Enter. The cheat to ask for, if any: never one
    /// the game's side did not allow.
    pub(super) fn input(&mut self, i: usize, step: isize, snap: &Snap) -> Option<Cheat> {
        let id = ROWS.get(i)?.id;
        if snap.row_ready(id) != Some(true) {
            return None;
        }
        // The natives' rows: said to the game's side at once, no cheat asked.
        let turned = |level: u32| (level as isize + if step < 0 { -1 } else { 1 }).rem_euclid(4) as u32;
        match id {
            Id::Traffic => feed::set_native_traffic(turned(feed::native_traffic())),
            Id::Peds => feed::set_native_peds(turned(feed::native_peds())),
            Id::ClearPeds => feed::native_ask_clear(feed::CLEAR_PEDS),
            Id::ClearVehicles => feed::native_ask_clear(feed::CLEAR_VEHICLES),
            _ => {}
        }
        if id.native() {
            return None;
        }
        if id.kind() == Kind::Pick && step != 0 {
            let turn = |at: usize, n: usize| if n == 0 { 0 } else { (at.min(n - 1) as isize + step).rem_euclid(n as isize) as usize };
            match id {
                Id::Weapon => self.weapon = turn(self.weapon, snap.weapons.len()),
                Id::Vehicle => self.vehicle = turn(self.vehicle, snap.vehicles.len()),
                Id::Weather => self.weather = turn(self.weather, snap.weathers.len()),
                _ => self.hour = turn(usize::from(self.hour), 24) as u8,
            }
            return None;
        }
        self.cheat(id, snap)
    }

    /// JustCity (the drawer, `menu_drawer.rs`): what row `i` picks from, by name, and which
    /// of them is picked. Empty for a row that is no list, or whose list is not read yet.
    pub(super) fn options(&self, i: usize, snap: &Snap) -> (Vec<String>, usize) {
        let Some(row) = ROWS.get(i) else { return (Vec::new(), 0) };
        let within = |at: usize, n: usize| at.min(n.saturating_sub(1));
        match row.id {
            Id::Weapon => (snap.weapons.iter().map(|w| w.name.trim().to_owned()).collect(), within(self.weapon, snap.weapons.len())),
            Id::Vehicle => (snap.vehicles.iter().map(|v| v.display_label().trim().to_owned()).collect(), within(self.vehicle, snap.vehicles.len())),
            Id::Weather => (snap.weathers.iter().map(|w| w.name.trim().to_owned()).collect(), within(self.weather, snap.weathers.len())),
            Id::Hour => ((0..24).map(|h| format!("{h:02}:00")).collect(), usize::from(self.hour.min(23))),
            Id::Traffic => (LEVELS.iter().map(|l| (*l).to_owned()).collect(), (feed::native_traffic() as usize).min(3)),
            Id::Peds => (LEVELS.iter().map(|l| (*l).to_owned()).collect(), (feed::native_peds() as usize).min(3)),
            _ => (Vec::new(), 0),
        }
    }

    /// JustCity (the drawer): entry `at` of row `i`'s list is picked. The density rows are
    /// said to the game's side at once, as a press on them is; the others only pick (the
    /// row's button asks for the cheat, [`Picks::input`] with step 0). Nothing for a row the
    /// game's side did not allow.
    pub(super) fn pick(&mut self, i: usize, at: usize, snap: &Snap) {
        let Some(row) = ROWS.get(i) else { return };
        if snap.row_ready(row.id) != Some(true) {
            return;
        }
        let within = |n: usize| at.min(n.saturating_sub(1));
        match row.id {
            Id::Weapon => self.weapon = within(snap.weapons.len()),
            Id::Vehicle => self.vehicle = within(snap.vehicles.len()),
            Id::Weather => self.weather = within(snap.weathers.len()),
            Id::Hour => self.hour = at.min(23) as u8,
            Id::Traffic => feed::set_native_traffic(at.min(3) as u32),
            Id::Peds => feed::set_native_peds(at.min(3) as u32),
            _ => {}
        }
    }

    /// The page is shown: its lists are asked for once the game's side can read them.
    pub(super) fn tick(&mut self, snap: &Snap) -> Option<Cheat> {
        if self.asked || snap.ready(Cheat::RefreshCatalogs) != Some(true) {
            return None;
        }
        self.asked = true;
        (snap.vehicles.is_empty() || snap.weapons.is_empty() || snap.weathers.is_empty()).then_some(Cheat::RefreshCatalogs)
    }
}

/// What came of the cheat asked for last, for the note under the list, while it is news.
pub(super) fn note() -> Option<String> {
    if let Some(said) = feed::native_said() {
        return Some(said.to_uppercase());
    }
    let done = feed::cheats().done;
    let (cheat, outcome, text, at) = done.last()?;
    if at.elapsed().as_secs() >= 15 {
        return None;
    }
    let how = match outcome {
        Outcome::Waiting => "...",
        Outcome::Applied => "OK",
        Outcome::Refused => "NO",
    };
    Some(format!("{} {how}: {text}", cheat.label()).replace('\u{2212}', "-").to_uppercase())
}

/// Why no cheat can be taken at all, if so, for the note.
pub(super) fn unavailable() -> Option<String> {
    feed::cheats_unavailable().map(|why| format!("CHEATS UNAVAILABLE: {why}").to_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(ready: bool) -> Snap {
        Snap {
            unavailable: None,
            each: Some(Cheat::ALL.iter().map(|c| (c.kind(), if ready { Ok(()) } else { Err("differs".to_owned()) })).collect()),
            vehicles: vec![
                VehicleEntry { hash: 7, name: "Dominator".to_owned(), make: "Vapid".to_owned(), class_name: String::new() },
                VehicleEntry { hash: 9, name: "Bus".to_owned(), make: String::new(), class_name: String::new() },
            ],
            weapons: Vec::new(),
            weathers: Vec::new(),
            natives: Some(if ready { Ok(()) } else { Err("differs".to_owned()) }),
        }
    }

    /// A cheat the game's side refused says so in its row and is never asked for; one not
    /// compared yet says that.
    #[test]
    fn a_refused_cheat_is_unavailable_and_not_asked() {
        let mut picks = Picks::new();
        let refused = snap(false);
        for i in 0..ROWS.len() {
            assert_eq!(picks.shown(i, &refused).0, UNAVAILABLE, "{}", ROWS[i].label);
            for step in [-1, 0, 1] {
                assert_eq!(picks.input(i, step, &refused), None);
            }
        }
        let unknown = Snap { each: None, ..snap(true) };
        assert_eq!(picks.shown(0, &unknown).0, CHECKING);
        assert_eq!(picks.input(0, 0, &unknown), None);
        let off = Snap { unavailable: Some("off".to_owned()), ..snap(true) };
        assert_eq!(picks.shown(0, &off).0, UNAVAILABLE);
        assert_eq!(picks.input(0, 0, &off), None);
    }

    /// Left and right only pick on a list; Enter asks for the one picked. An empty list asks
    /// for nothing.
    #[test]
    fn a_list_is_picked_from_then_asked_for() {
        let mut picks = Picks::new();
        let s = snap(true);
        let at = |id: Id| ROWS.iter().position(|r| r.id == id).unwrap();
        assert_eq!(picks.shown(at(Id::Vehicle), &s), ("VAPID DOMINATOR 1/2".to_owned(), Tone::Plain, true));
        assert_eq!(picks.input(at(Id::Vehicle), 1, &s), None);
        assert_eq!(picks.shown(at(Id::Vehicle), &s).0, "BUS 2/2");
        assert_eq!(picks.input(at(Id::Vehicle), 0, &s), Some(Cheat::SpawnVehicle { hash: 9, warp_in: true }));
        assert_eq!(picks.input(at(Id::Vehicle), 1, &s), None);
        assert_eq!(picks.input(at(Id::Vehicle), 0, &s), Some(Cheat::SpawnVehicle { hash: 7, warp_in: true }));
        assert_eq!(picks.shown(at(Id::Weapon), &s).0, NO_LIST);
        assert_eq!(picks.input(at(Id::Weapon), 0, &s), None);
        assert_eq!(picks.input(at(Id::Hour), -1, &s), None);
        assert_eq!(picks.input(at(Id::Hour), 0, &s), Some(Cheat::SetTime { hour: 11, minute: 0 }));
        assert_eq!(picks.input(at(Id::Heal), 1, &s), Some(Cheat::Heal));
        // The natives' rows ask for no cheat: a press turns the level, round its four.
        let before = feed::native_traffic();
        assert_eq!(picks.input(at(Id::Traffic), 1, &s), None);
        assert_eq!(feed::native_traffic(), (before + 1) % 4);
        assert_eq!(picks.shown(at(Id::Traffic), &s).0, LEVELS[((before + 1) % 4) as usize]);
        assert_eq!(picks.input(at(Id::Traffic), -1, &s), None);
        assert_eq!(feed::native_traffic(), before);
        let unknown = Snap { natives: None, ..snap(true) };
        assert_eq!(picks.shown(at(Id::Peds), &unknown).0, CHECKING);
        assert_eq!(picks.input(at(Id::ClearPeds), 0, &unknown), None);
        assert!(!feed::native_active());
        // Every row has its three lines, none wider than the box's text.
        for i in 0..ROWS.len() {
            assert!(about(i).iter().all(|l| !l.is_empty() && l.len() <= 60), "{}", ROWS[i].label);
        }
        // The lists are asked for once.
        assert_eq!(picks.tick(&s), Some(Cheat::RefreshCatalogs));
        assert_eq!(picks.tick(&s), None);
    }
}
