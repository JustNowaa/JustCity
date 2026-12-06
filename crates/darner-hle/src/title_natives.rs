//! JustCity: the F1 cheat page's rows that go through the game's script natives: traffic and
//! pedestrian density, and clearing the area around the player (`darner_gpu::cheats`, the
//! `native_*` part; `DARNER_CHEATS=0`: off).
//!
//! What to call is ViceMenu's World section (https://github.com/0x000NULL/vicehook, MIT,
//! Copyright 2026 Ethan Aldrich; `menu/menu.cpp`): the five `..._DENSITY_MULTIPLIER_THIS_FRAME`
//! natives every frame while a density is not the game's own, and `CLEAR_AREA` at the
//! player's place with 50 m. The natives' names and ids are those of ViceHook's
//! `sdk/inc/natives.h`, generated from ScriptHook VI's NativeDB
//! (https://github.com/modpapi/scripthook-vi), licensed CC BY 4.0; the ids are the handlers'
//! own. The value types are ViceHook's `sdk/inc/types.h`: every argument is 8-byte cells, an
//! entity is two cells, a vector is two cells (x and y in one, z in the next).
//!
//! Two ways to the script update thread, the only place natives are called from:
//! - ViceHook is not loaded: `darner_loader::native_hook` found the natives by the id each
//!   handler states and made `PLAYER_PED_ID` call [`tick_hook`] first (the game's scripts
//!   call it every frame). A native whose id the image does not state is never called. The
//!   densities are set right in that call. Removing needs frames in between, so it runs on a
//!   fiber of ours on that thread (below, "Removing without ViceHook").
//! - ViceHook is loaded (the mods folder): it has its own tick on that native and reads the
//!   same bytes, so nothing is patched; a script is registered with it through its exports
//!   (`scriptRegister`, `scriptWait`, `nativeInit`, `nativePush64`, `nativeCall`,
//!   `nativeExists`) the first time one of these rows is used.
//!
//! Removing (2026-12-06). `CLEAR_AREA` as ViceMenu calls it was made five times in the user's
//! first run and nothing left the street. The second try asked `GET_CLOSEST_PED` /
//! `GET_CLOSEST_VEHICLE` with guessed arguments and said "96 removed" of people nobody saw
//! go: the id it had for `DOES_ENTITY_EXIST` was wrong, so its check meant nothing. Both are
//! gone. What is here is Kerosene's way (https://github.com/ACDevkit/Kerosene, MIT,
//! Copyright (c) 2026 ACDevkit; `src/game.cpp`: `nearbyPeds`, `nearbyVehicles`,
//! `deleteEntity`), which its README lists as working in game on this build:
//! - `GET_PED_NEARBY_PEDS(player, buffer, -1)` and `GET_PED_NEARBY_VEHICLES(player, buffer)`
//!   do not fill the buffer: they write into its first cell a pointer to an array of the
//!   game's own, `{type, ?, count, ?, element type, then 16-byte entity references}` (seen by
//!   Kerosene in game, 2026-12-02). The pointer and the count are checked before anything is
//!   read (committed readable pages, at most 512), and every reference with
//!   `DOES_ENTITY_EXIST` and `IS_ENTITY_A_PED` / `IS_ENTITY_A_VEHICLE`.
//! - Deleting: `SET_ENTITY_AS_MISSION_ENTITY(e, TRUE, TRUE)`, then `DELETE_PED` or
//!   `DELETE_VEHICLE` with the ADDRESS of a copy of the reference (the native clears it),
//!   `DELETE_ENTITY` the same way if it is still there.
//! - Whether they went is read from the game's array again, and from `DOES_ENTITY_EXIST`.
//! The player, the vehicle the player is in or was last in, and people in that vehicle are
//! left. The ids are from the same NativeDB header (read twice, 2026-12-06), and all of them
//! are stated by handlers of the user's image (`natscan.py`, 2026-12-06).
//!
//! Removing without ViceHook (2026-12-06; written, NOT yet run in game). The user's run
//! without the Vice mod had these rows "not offered": the call-in found no place
//! (`native_hook`, the `mov` between the handler's `cmp` and `js`), and removing said "needs
//! the Vice mod", because it must give frames back in its middle and only ViceHook's script
//! fiber could. Now our own way has one too, the same kind ViceHook makes on this thread: the
//! first removal turns the script update thread into a fiber (`ConvertThreadToFiberEx`; left
//! so, as ViceHook leaves it; a thread that already is one is taken as it is) and makes a
//! second one (`CreateFiberEx`, 4 MiB of stack kept back) on which [`remove`] runs. The tick
//! switches to it at most once a frame of the title (`darner_gpu::frames_begun`, or after a
//! quarter second without one), and it switches back where ViceHook's `scriptWait(0)` would
//! be, and when it is done. Only one thread drives it: the one the tick came on first (another
//! takes over if that one has not ticked for two seconds and nothing is under way). While the
//! fiber runs the thread is "inside" the tick, so the natives it calls (`PLAYER_PED_ID` too)
//! do not come in again. A panic of ours ends on the fiber; nothing unwinds across the
//! switch. What is NOT there on our own way: ViceHook's catch of a native's fault. A native
//! that faults ends the run.
//!
//! Reach and vehicles (2026-12-06, the user's third run). The list of the player reached
//! 28 to 61 m ("it still removes those within 100 m"), and of 16 vehicles listed none went
//! although people did. Neither Kerosene nor ViceHook has a list of everything (no pool is
//! read by either), so the reach is widened with the same two natives: every person found
//! is asked for the people and vehicles near them in turn, breadth first, until nothing new
//! comes (bounded in hops, entities and time a frame; the script's fiber gives the frame
//! back in between, ViceHook's `scriptWait`). Why the vehicles stayed is not known: Kerosene
//! deletes only vehicles it spawned or the player's own with this routine, and its menu
//! says "Couldn't delete" when it fails. So a vehicle goes through ordered attempts and the
//! log says which worked: the people in its seats are deleted first
//! (`GET_PED_IN_VEHICLE_SEAT`), then Kerosene's routine, the same again a frame later, and
//! last it is put out of the world's way (`SET_ENTITY_COORDS` far under its place, not
//! shown, without collision, held still), which is said as "hidden", not "removed"; those
//! hidden are tried again at the next asking. The first vehicle's answers at each step
//! (population type, passengers, mission entity or not, this script's or not) are logged.
//!
//! Not measured or tried in game when written (2026-12-06): on the first way neither the
//! densities nor the removing have run in game yet. A native that faults ends the run on the
//! first way (no exception frame is put around the call); ViceHook catches it on the second.

use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

use darner_gpu::cheats as feed;

/// `Entity PLAYER_PED_ID()` (verified-medium in the NativeDB).
pub const PLAYER_PED_ID: u64 = 0x6471_F11F_F69D_8A77;
/// `Vector3 GET_ENTITY_COORDS(Entity, BOOL)` (verified-medium).
const GET_ENTITY_COORDS: u64 = 0x6C66_0BB2_5792_A0F9;
/// `void CLEAR_AREA(Vector3, float, int)` (corroborated).
const CLEAR_AREA: u64 = 0x1588_2A4E_C477_D569;
/// `void SET_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME(float)` (corroborated).
const VEHICLE_DENSITY: u64 = 0x03D8_4ECC_9F9C_8B14;
/// `void SET_RANDOM_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME(float)` (corroborated).
const RANDOM_VEHICLE_DENSITY: u64 = 0x6F1E_15F3_E06E_2BBB;
/// `void SET_PARKED_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME(float)` (corroborated).
const PARKED_VEHICLE_DENSITY: u64 = 0xC729_E2B5_0120_5689;
/// `void SET_PED_DENSITY_MULTIPLIER_THIS_FRAME(float)` (inferred-medium).
const PED_DENSITY: u64 = 0x20E1_0293_D13A_DD21;
/// `void SET_SCENARIO_PED_DENSITY_MULTIPLIER_THIS_FRAME(float)` (corroborated).
const SCENARIO_PED_DENSITY: u64 = 0x5E3F_C767_85AA_9EBC;

/// `void GET_PED_NEARBY_PEDS(Entity, Any, int)`: see the module's note.
const GET_PED_NEARBY_PEDS: u64 = 0x8173_B594_DC07_0A03;
/// `void GET_PED_NEARBY_VEHICLES(Entity, Any)`.
const GET_PED_NEARBY_VEHICLES: u64 = 0x05DE_F27D_3007_9634;
/// `void SET_ENTITY_AS_MISSION_ENTITY(Entity, BOOL, BOOL)`.
const SET_ENTITY_AS_MISSION_ENTITY: u64 = 0xF7D1_A791_23E6_3D77;
/// `BOOL IS_ENTITY_A_PED(Entity)`.
const IS_ENTITY_A_PED: u64 = 0xD225_B15A_307E_896E;
/// `BOOL IS_ENTITY_A_VEHICLE(Entity)`.
const IS_ENTITY_A_VEHICLE: u64 = 0xA033_13B3_3C26_950B;
/// `void DELETE_PED(Any)` (corroborated).
const DELETE_PED: u64 = 0x066C_9A3A_33F1_0EBF;
/// `void DELETE_VEHICLE(Any)`.
const DELETE_VEHICLE: u64 = 0x73B5_8F07_1DF5_6F62;
/// `void DELETE_ENTITY(Any)`.
const DELETE_ENTITY: u64 = 0x42E6_5B68_B32C_7387;
/// `BOOL DOES_ENTITY_EXIST(Entity)`. (0xD1FA2EF6BD12A94F stood here before: not this
/// native's id, and the reason the first remove rows said "removed" of what stayed.)
const DOES_ENTITY_EXIST: u64 = 0xD1F0_E988_2BD4_2914;
/// `BOOL IS_PED_A_PLAYER(Entity)`.
const IS_PED_A_PLAYER: u64 = 0x7393_4974_EDAC_B3CB;
/// `Entity GET_VEHICLE_PED_IS_USING(Entity, BOOL)`.
const GET_VEHICLE_PED_IS_USING: u64 = 0xE5D1_5782_9F6B_52FE;
/// `Entity GET_PLAYERS_LAST_VEHICLE()`.
const GET_PLAYERS_LAST_VEHICLE: u64 = 0xF4F4_E615_D069_188D;

/// `BOOL IS_ENTITY_A_MISSION_ENTITY(Entity)` (corroborated).
const IS_ENTITY_A_MISSION_ENTITY: u64 = 0xB24B_442E_EC7E_6F09;
/// `BOOL DOES_ENTITY_BELONG_TO_THIS_SCRIPT(Entity)` (corroborated).
const DOES_ENTITY_BELONG_TO_THIS_SCRIPT: u64 = 0x341E_CCCD_9DD4_E67F;
/// `Hash GET_ENTITY_POPULATION_TYPE(Entity)` (corroborated).
const GET_ENTITY_POPULATION_TYPE: u64 = 0x4928_47A4_521D_779D;
/// `void SET_ENTITY_COORDS(Entity, Vector3, BOOL, BOOL, BOOL, BOOL, float)` (verified-medium).
const SET_ENTITY_COORDS: u64 = 0xF9F5_FD94_F97B_C258;
/// `void SET_ENTITY_VISIBLE(Entity, BOOL)` (corroborated).
const SET_ENTITY_VISIBLE: u64 = 0x37B2_7ED0_E86B_4B03;
/// `void SET_ENTITY_COLLISION(Entity, BOOL, BOOL, BOOL)` (corroborated).
const SET_ENTITY_COLLISION: u64 = 0xF6BA_C473_0990_7DF6;
/// `void FREEZE_ENTITY_POSITION(Entity, BOOL)` (corroborated).
const FREEZE_ENTITY_POSITION: u64 = 0x294E_68AB_8261_0485;
/// `Entity GET_PED_IN_VEHICLE_SEAT(Entity, int)` (corroborated).
const GET_PED_IN_VEHICLE_SEAT: u64 = 0x8F49_AC99_44BF_22DD;
/// `int GET_VEHICLE_NUMBER_OF_PASSENGERS(Entity)` (corroborated).
const GET_VEHICLE_NUMBER_OF_PASSENGERS: u64 = 0x8832_864D_A60C_0E9A;

/// What the density rows need on our own way: the tick and the five they call. Without one
/// of these none of the natives' rows is offered.
const DENSITY_NEEDS: [u64; 6] = [PLAYER_PED_ID, VEHICLE_DENSITY, RANDOM_VEHICLE_DENSITY, PARKED_VEHICLE_DENSITY, PED_DENSITY, SCENARIO_PED_DENSITY];

/// What the remove rows call besides `PLAYER_PED_ID`, with the names for the log. Without
/// one of these the density rows are still offered and removing says so.
const REMOVE_NEEDS: [(u64, &str); 22] = [
    (GET_ENTITY_COORDS, "GET_ENTITY_COORDS"),
    (GET_PED_NEARBY_PEDS, "GET_PED_NEARBY_PEDS"),
    (GET_PED_NEARBY_VEHICLES, "GET_PED_NEARBY_VEHICLES"),
    (SET_ENTITY_AS_MISSION_ENTITY, "SET_ENTITY_AS_MISSION_ENTITY"),
    (IS_ENTITY_A_PED, "IS_ENTITY_A_PED"),
    (IS_ENTITY_A_VEHICLE, "IS_ENTITY_A_VEHICLE"),
    (DELETE_PED, "DELETE_PED"),
    (DELETE_VEHICLE, "DELETE_VEHICLE"),
    (DELETE_ENTITY, "DELETE_ENTITY"),
    (DOES_ENTITY_EXIST, "DOES_ENTITY_EXIST"),
    (IS_PED_A_PLAYER, "IS_PED_A_PLAYER"),
    (GET_VEHICLE_PED_IS_USING, "GET_VEHICLE_PED_IS_USING"),
    (GET_PLAYERS_LAST_VEHICLE, "GET_PLAYERS_LAST_VEHICLE"),
    (IS_ENTITY_A_MISSION_ENTITY, "IS_ENTITY_A_MISSION_ENTITY"),
    (DOES_ENTITY_BELONG_TO_THIS_SCRIPT, "DOES_ENTITY_BELONG_TO_THIS_SCRIPT"),
    (GET_ENTITY_POPULATION_TYPE, "GET_ENTITY_POPULATION_TYPE"),
    (SET_ENTITY_COORDS, "SET_ENTITY_COORDS"),
    (SET_ENTITY_VISIBLE, "SET_ENTITY_VISIBLE"),
    (SET_ENTITY_COLLISION, "SET_ENTITY_COLLISION"),
    (FREEZE_ENTITY_POSITION, "FREEZE_ENTITY_POSITION"),
    (GET_PED_IN_VEHICLE_SEAT, "GET_PED_IN_VEHICLE_SEAT"),
    (GET_VEHICLE_NUMBER_OF_PASSENGERS, "GET_VEHICLE_NUMBER_OF_PASSENGERS"),
];

/// The natives looked for in the image: those of [`DENSITY_NEEDS`] and [`REMOVE_NEEDS`], and
/// `CLEAR_AREA` (looked for, no longer called).
pub const WANTED: [u64; 29] = [
    PLAYER_PED_ID,
    GET_ENTITY_COORDS,
    CLEAR_AREA,
    VEHICLE_DENSITY,
    RANDOM_VEHICLE_DENSITY,
    PARKED_VEHICLE_DENSITY,
    PED_DENSITY,
    SCENARIO_PED_DENSITY,
    GET_PED_NEARBY_PEDS,
    GET_PED_NEARBY_VEHICLES,
    SET_ENTITY_AS_MISSION_ENTITY,
    IS_ENTITY_A_PED,
    IS_ENTITY_A_VEHICLE,
    DELETE_PED,
    DELETE_VEHICLE,
    DELETE_ENTITY,
    DOES_ENTITY_EXIST,
    IS_PED_A_PLAYER,
    GET_VEHICLE_PED_IS_USING,
    GET_PLAYERS_LAST_VEHICLE,
    IS_ENTITY_A_MISSION_ENTITY,
    DOES_ENTITY_BELONG_TO_THIS_SCRIPT,
    GET_ENTITY_POPULATION_TYPE,
    SET_ENTITY_COORDS,
    SET_ENTITY_VISIBLE,
    SET_ENTITY_COLLISION,
    FREEZE_ENTITY_POSITION,
    GET_PED_IN_VEHICLE_SEAT,
    GET_VEHICLE_NUMBER_OF_PASSENGERS,
];

/// Why the image is not to be patched, if so: ViceHook is in the process (mods are loaded
/// before the title).
pub fn leave_unpatched() -> Option<&'static str> {
    vice_module().map(|_| "ViceHook is loaded: the cheat page's natives go through it")
}

fn vice_module() -> Option<usize> {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    let name: Vec<u16> = "ViceHook.dll".encode_utf16().chain([0]).collect();
    // SAFETY: a null-terminated name; nothing is loaded.
    let module = unsafe { GetModuleHandleW(name.as_ptr()) } as usize;
    (module != 0).then_some(module)
}

/// A native's context, as the title's handlers take it.
#[repr(C)]
pub struct Context {
    args: *mut u64,
    ret: *mut u64,
    argc: i32,
    retc: i32,
}

/// The first four result cells of the native `id` called with `args`; `None`: not there.
type Call = fn(u64, &[u64]) -> Option<[u64; 4]>;

/// Through the handler found in the image.
fn call_own(id: u64, args: &[u64]) -> Option<[u64; 4]> {
    let handler = darner_loader::native_hook::handler(id)?;
    let mut cells = [0u64; 32];
    let mut ret = [0u64; 16];
    let n = args.len().min(32);
    cells[..n].copy_from_slice(&args[..n]);
    let mut context = Context { args: cells.as_mut_ptr(), ret: ret.as_mut_ptr(), argc: n as i32, retc: 4 };
    // SAFETY: a native's handler of the running title, found under this id in its own code,
    // called on the script update thread (inside the game's own call of a native) with a
    // context of the layout it reads.
    unsafe {
        let handler: extern "system" fn(*mut Context) = std::mem::transmute(handler);
        handler(&mut context);
    }
    Some([ret[0], ret[1], ret[2], ret[3]])
}

/// ViceHook's exports.
struct Vice {
    init: extern "C" fn(u64),
    push: extern "C" fn(u64),
    call: extern "C" fn() -> *const u64,
    exists: extern "C" fn(u64) -> i32,
    register: extern "C" fn(usize, extern "C" fn()),
    wait: extern "C" fn(u32),
}

static VICE: OnceLock<Option<Vice>> = OnceLock::new();

fn vice() -> Option<&'static Vice> {
    VICE.get_or_init(|| {
        use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
        let module = vice_module()?;
        let export = |name: &[u8]| {
            // SAFETY: a loaded module and a null-terminated name.
            unsafe { GetProcAddress(module as _, name.as_ptr()) }.map(|f| f as usize)
        };
        // SAFETY: the exports' signatures are those of ViceHook's `sdk/inc/main.h`.
        unsafe {
            Some(Vice {
                init: std::mem::transmute::<usize, extern "C" fn(u64)>(export(b"nativeInit\0")?),
                push: std::mem::transmute::<usize, extern "C" fn(u64)>(export(b"nativePush64\0")?),
                call: std::mem::transmute::<usize, extern "C" fn() -> *const u64>(export(b"nativeCall\0")?),
                exists: std::mem::transmute::<usize, extern "C" fn(u64) -> i32>(export(b"nativeExists\0")?),
                register: std::mem::transmute::<usize, extern "C" fn(usize, extern "C" fn())>(export(b"scriptRegister\0")?),
                wait: std::mem::transmute::<usize, extern "C" fn(u32)>(export(b"scriptWait\0")?),
            })
        }
    })
    .as_ref()
}

/// Through ViceHook, from its script fiber.
fn call_vice(id: u64, args: &[u64]) -> Option<[u64; 4]> {
    let v = vice()?;
    if (v.exists)(id) == 0 {
        return None;
    }
    (v.init)(id);
    for &cell in args {
        (v.push)(cell);
    }
    let ret = (v.call)();
    if ret.is_null() {
        return None;
    }
    // SAFETY: ViceHook's result cells, sixteen of them.
    Some(unsafe { [*ret, *ret.add(1), *ret.add(2), *ret.add(3)] })
}

/// The script registered with ViceHook: the rows' work every frame, for as long as the game
/// runs.
extern "C" fn vice_script() {
    let Some(v) = vice() else { return };
    // What a removal does between its parts: the frame given back, the densities kept.
    let pause = || {
        (v.wait)(0);
        densities(call_vice);
    };
    loop {
        work(call_vice, &pause);
        (v.wait)(0);
    }
}

/// What the game's density is multiplied by at a row's level (0: the game's own, not set).
fn multiplier(level: u32) -> Option<f32> {
    match level {
        1 => Some(0.5),
        2 => Some(0.25),
        3 => Some(0.0),
        _ => None,
    }
}

fn cell(value: f32) -> u64 {
    u64::from(value.to_bits())
}

/// Microseconds since the first call.
fn now_us() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_micros() as u64
}

/// The rows' work on ViceHook's script fiber: the densities, and people and vehicles removed
/// once when asked (`pause`: how the frame is given back meanwhile). Our own way's is
/// [`own_tick`].
fn work(call: Call, pause: &dyn Fn()) {
    if !feed::native_active() {
        return;
    }
    densities(call);
    let what = feed::native_take_clear();
    if what != 0 {
        let said = remove(call, what, pause);
        tracing::info!(said, what, "title natives: removing asked on the F1 cheat page (through ViceHook)");
        feed::native_say(said);
    }
}

/// The densities (at most every 2 ms: the game's scripts call the tick native many times a
/// frame, and a frame is far longer).
fn densities(call: Call) {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = now_us();
    let (traffic, peds) = (multiplier(feed::native_traffic()), multiplier(feed::native_peds()));
    // Said once at each change, with what is called from then on.
    static SAID: AtomicU64 = AtomicU64::new(u64::MAX);
    let levels = u64::from(feed::native_traffic()) << 8 | u64::from(feed::native_peds());
    if SAID.swap(levels, Relaxed) != levels {
        tracing::info!(
            ?traffic,
            ?peds,
            "title natives: densities set on the F1 cheat page; every frame from now SET_VEHICLE/RANDOM_VEHICLE/PARKED_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME(traffic) and SET_PED/SCENARIO_PED_DENSITY_MULTIPLIER_THIS_FRAME(peds); None: not called, the game's own"
        );
    }
    if (traffic.is_some() || peds.is_some()) && now.saturating_sub(LAST.load(Relaxed)) >= 2_000 {
        LAST.store(now, Relaxed);
        if let Some(m) = traffic {
            for id in [VEHICLE_DENSITY, RANDOM_VEHICLE_DENSITY, PARKED_VEHICLE_DENSITY] {
                call(id, &[cell(m)]);
            }
        }
        if let Some(m) = peds {
            for id in [PED_DENSITY, SCENARIO_PED_DENSITY] {
                call(id, &[cell(m)]);
            }
        }
    }
}

/// How far from the player something is removed: everything found unless
/// `DARNER_CHEAT_REMOVE_M=<metres>` says less (it was 100 m; the user asked for the whole of
/// what the game keeps, 2026-12-06).
fn remove_radius() -> f32 {
    static M: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *M.get_or_init(|| std::env::var("DARNER_CHEAT_REMOVE_M").ok().and_then(|v| v.trim().parse::<f32>().ok()).filter(|m| *m > 0.0).unwrap_or(f32::MAX))
}
/// The most references read from one of the game's arrays (Kerosene's bound).
const ARRAY_MOST: u64 = 512;
/// The most turns of "ask those found for those near them".
const HOPS_MOST: u32 = 12;
/// The most people or vehicles gathered at one asking.
const GATHER_MOST: usize = 2000;
/// The longest a removal works in one frame before it gives the frame back, in microseconds.
const FRAME_US: u64 = 3_000;
/// How far under its place a vehicle that would not be deleted is put.
const HIDE_UNDER_M: f32 = 400.0;
/// Vehicles hidden at an earlier asking, to be tried again.
static HIDDEN: std::sync::Mutex<Vec<[u64; 2]>> = std::sync::Mutex::new(Vec::new());

/// Whether `n` bytes at `p` are committed pages that can be read.
fn readable(p: u64, n: u64) -> bool {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_GUARD, PAGE_NOACCESS, VirtualQuery};
    let Some(end) = p.checked_add(n) else { return false };
    if p < 0x1_0000 || end > 0x7FFF_FFFF_0000 {
        return false;
    }
    let mut at = p & !0xFFF;
    while at < end {
        // SAFETY: a query about an address; nothing is read.
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        let got = unsafe { VirtualQuery(at as *const _, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
        // 0xEE: the protections that can be read (as Kerosene's check).
        if got == 0 || info.State != MEM_COMMIT || info.Protect & (PAGE_GUARD | PAGE_NOACCESS) != 0 || info.Protect & 0xEE == 0 {
            return false;
        }
        at += 0x1000;
    }
    true
}

/// The entity references of the game's own array that `native` (one of the two
/// `GET_PED_NEARBY_...`) names for the player `me`; `None`: the native is not there or what
/// it named is not such an array.
fn nearby(call: Call, native: u64, me: [u64; 2]) -> Option<Vec<[u64; 2]>> {
    #[repr(align(16))]
    struct Buffer([u64; 8]);
    let mut buffer = Buffer([0; 8]);
    let at = buffer.0.as_mut_ptr() as u64;
    if native == GET_PED_NEARBY_PEDS {
        // (-1 as the 32-bit integer the native reads: Kerosene passes -1.)
        call(native, &[me[0], me[1], at, 0xFFFF_FFFF])?;
    } else {
        call(native, &[me[0], me[1], at])?;
    }
    // SAFETY: our own buffer, written by the native on this thread.
    let array = unsafe { std::ptr::read_volatile(buffer.0.as_ptr()) };
    if !readable(array, 0x30) {
        return None;
    }
    // SAFETY: 0x30 readable bytes there, checked above.
    let count = unsafe { (array as *const u64).add(2).read_unaligned() };
    if count > ARRAY_MOST {
        return None;
    }
    if count == 0 {
        return Some(Vec::new());
    }
    if !readable(array + 0x28, count * 16) {
        return None;
    }
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count as usize {
        // SAFETY: within the bytes checked above.
        let e = unsafe { [(array as *const u64).add(5 + i * 2).read_unaligned(), (array as *const u64).add(6 + i * 2).read_unaligned()] };
        if e != [0; 2] && !out.contains(&e) {
            out.push(e);
        }
    }
    Some(out)
}

/// Removes people (`what` bit 0) and vehicles (bit 1) around the player; what to say of it.
fn remove(call: Call, what: u32, pause: &dyn Fn()) -> String {
    use std::collections::HashSet;
    const LACKS: &str = "Remove: the game's code lacks the commands";
    let started = now_us();
    let Some(me) = call(PLAYER_PED_ID, &[]) else { return LACKS.to_owned() };
    let me = [me[0], me[1]];
    if me == [0; 2] {
        return "Remove: no player yet".to_owned();
    }
    let coords = |e: [u64; 2]| -> Option<[f32; 3]> {
        let r = call(GET_ENTITY_COORDS, &[e[0], e[1], 0])?;
        Some([f32::from_bits(r[0] as u32), f32::from_bits((r[0] >> 32) as u32), f32::from_bits(r[1] as u32)])
    };
    let Some(here) = coords(me) else { return LACKS.to_owned() };
    let yes = |native: u64, e: [u64; 2]| call(native, &[e[0], e[1]]).is_some_and(|r| r[0] as u32 != 0);
    let exists = |e: [u64; 2]| yes(DOES_ENTITY_EXIST, e);
    let far = |e: [u64; 2]| -> Option<f32> {
        let c = coords(e)?;
        let d = [c[0] - here[0], c[1] - here[1], c[2] - here[2]];
        let far = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        far.is_finite().then_some(far)
    };
    let using = |ped: [u64; 2]| call(GET_VEHICLE_PED_IS_USING, &[ped[0], ped[1], 0]).map_or([0; 2], |r| [r[0], r[1]]);
    let mine = using(me);
    let last = call(GET_PLAYERS_LAST_VEHICLE, &[]).map_or([0; 2], |r| [r[0], r[1]]);
    // The frame is given back when this part of it is used up.
    let since = Cell::new(now_us());
    let frames = Cell::new(0u32);
    let breathe = || {
        if now_us().saturating_sub(since.get()) >= FRAME_US {
            pause();
            frames.set(frames.get() + 1);
            since.set(now_us());
        }
    };
    let next_frame = || {
        pause();
        frames.set(frames.get() + 1);
        since.set(now_us());
    };

    // Everything that can be reached: those near the player, those near each person found,
    // and so on. `None`: the player's own list could not be read.
    let gather = || -> Option<(Vec<[u64; 2]>, Vec<[u64; 2]>, u32, u32)> {
        let mut peds: Vec<[u64; 2]> = Vec::new();
        let mut vehicles: Vec<[u64; 2]> = Vec::new();
        let mut known: HashSet<[u64; 2]> = HashSet::from([me]);
        let mut frontier = vec![me];
        let (mut hops, mut asked) = (0u32, 0u32);
        while !frontier.is_empty() && hops < HOPS_MOST {
            hops += 1;
            let mut next = Vec::new();
            for from in frontier {
                breathe();
                if from != me && !(exists(from) && yes(IS_ENTITY_A_PED, from)) {
                    continue;
                }
                asked += 1;
                let near_peds = nearby(call, GET_PED_NEARBY_PEDS, from);
                let near_vehicles = nearby(call, GET_PED_NEARBY_VEHICLES, from);
                if from == me && near_peds.is_none() && near_vehicles.is_none() {
                    return None;
                }
                for e in near_peds.unwrap_or_default() {
                    if peds.len() < GATHER_MOST && known.insert(e) {
                        peds.push(e);
                        next.push(e);
                    }
                }
                for e in near_vehicles.unwrap_or_default() {
                    if vehicles.len() < GATHER_MOST && known.insert(e) {
                        vehicles.push(e);
                    }
                }
            }
            frontier = next;
        }
        Some((peds, vehicles, hops, asked))
    };
    let Some((peds, vehicles, hops, asked)) = gather() else {
        tracing::info!("title natives: the game's lists of people and vehicles near the player could not be read (no such natives, or not the array expected)");
        return "Remove: the game's list could not be read".to_owned();
    };

    // Kerosene's `deleteEntity`: made the script's own, deleted through the native of its
    // kind with the address of a copy (which the native clears), then the general one.
    // [gone after the kind's native, gone after the general one].
    let delete = |kind: u64, e: [u64; 2]| -> [bool; 2] {
        let _ = call(SET_ENTITY_AS_MISSION_ENTITY, &[e[0], e[1], 1, 1]);
        let mut held = e;
        let _ = call(kind, &[held.as_mut_ptr() as u64]);
        if !exists(e) {
            return [true, true];
        }
        held = e;
        let _ = call(DELETE_ENTITY, &[held.as_mut_ptr() as u64]);
        [false, !exists(e)]
    };
    let may_go_ped = |e: [u64; 2]| e != me && exists(e) && yes(IS_ENTITY_A_PED, e) && !yes(IS_PED_A_PLAYER, e) && !(mine != [0; 2] && using(e) == mine);
    let mut farthest = 0f32;

    // Vehicles: [seen, deleted at once, deleted a frame later, hidden, kept], and the people
    // deleted out of their seats.
    let mut v_counts = [0u32; 5];
    let mut out_of_seats = 0u32;
    let mut gone: Vec<[u64; 2]> = Vec::new();
    let mut hidden_now: Vec<[u64; 2]> = Vec::new();
    let mut first_vehicle = String::new();
    let mut hidden_before = [0u32; 2];
    if what & feed::CLEAR_VEHICLES != 0 {
        // Those hidden at an earlier asking first: perhaps they go now.
        let before: Vec<[u64; 2]> = std::mem::take(&mut *HIDDEN.lock().unwrap_or_else(|e| e.into_inner()));
        for e in before {
            breathe();
            if !exists(e) {
                hidden_before[0] += 1;
            } else if delete(DELETE_VEHICLE, e)[1] {
                hidden_before[0] += 1;
            } else {
                hidden_before[1] += 1;
                hidden_now.push(e);
            }
        }
        for &e in &vehicles {
            breathe();
            if e == mine || e == last || hidden_now.contains(&e) || !exists(e) || !yes(IS_ENTITY_A_VEHICLE, e) {
                continue;
            }
            let Some(d) = far(e) else { continue };
            if d > remove_radius() {
                continue;
            }
            farthest = farthest.max(d);
            v_counts[0] += 1;
            let note = first_vehicle.is_empty();
            let int = |native: u64| call(native, &[e[0], e[1]]).map(|r| r[0] as u32);
            let before = note.then(|| {
                (int(GET_ENTITY_POPULATION_TYPE), int(GET_VEHICLE_NUMBER_OF_PASSENGERS), int(IS_ENTITY_A_MISSION_ENTITY), int(DOES_ENTITY_BELONG_TO_THIS_SCRIPT))
            });
            // The people in its seats (-1: the driver's, as the earlier games count them).
            let mut seated = 0u32;
            for seat in -1i32..=8 {
                let Some(r) = call(GET_PED_IN_VEHICLE_SEAT, &[e[0], e[1], u64::from(seat as u32)]) else { break };
                let ped = [r[0], r[1]];
                if ped != [0; 2] && may_go_ped(ped) && delete(DELETE_PED, ped)[1] {
                    seated += 1;
                }
            }
            out_of_seats += seated;
            let at_once = delete(DELETE_VEHICLE, e);
            let marked = note.then(|| (int(IS_ENTITY_A_MISSION_ENTITY), int(DOES_ENTITY_BELONG_TO_THIS_SCRIPT)));
            let mut how = if at_once[1] { 1 } else { 0 };
            let mut later = [false; 2];
            if how == 0 {
                next_frame();
                later = if exists(e) { delete(DELETE_VEHICLE, e) } else { [true, true] };
                if later[1] {
                    how = 2;
                }
            }
            let mut put = None;
            if how == 0
                && let Some(c) = coords(e)
            {
                let under = c[2] - HIDE_UNDER_M;
                let _ = call(SET_ENTITY_VISIBLE, &[e[0], e[1], 0]);
                let _ = call(SET_ENTITY_COLLISION, &[e[0], e[1], 0, 0, 0]);
                let _ = call(
                    SET_ENTITY_COORDS,
                    &[e[0], e[1], u64::from(c[0].to_bits()) | u64::from(c[1].to_bits()) << 32, u64::from(under.to_bits()), 0, 0, 0, 0, cell(0.0)],
                );
                let _ = call(FREEZE_ENTITY_POSITION, &[e[0], e[1], 1]);
                // Read back: only a vehicle that is now far under where it was counts.
                put = coords(e).map(|now| now[2]);
                if put.is_some_and(|z| (z - under).abs() < 50.0) {
                    how = 3;
                }
            }
            match how {
                1 | 2 => gone.push(e),
                3 => hidden_now.push(e),
                _ => {}
            }
            v_counts[if how == 0 { 4 } else { how }] += 1;
            if note {
                first_vehicle = format!(
                    "{:016x}:{:016x} at {d:.0} m: before (population type, passengers, mission entity, this script's) {before:?}; {seated} deleted out of its seats; gone after DELETE_VEHICLE {} then DELETE_ENTITY {}; after the marking (mission entity, this script's) {marked:?}; a frame later {later:?}; put under at z {put:?}; ended as {}",
                    e[0],
                    e[1],
                    at_once[0],
                    at_once[1],
                    ["kept", "deleted at once", "deleted a frame later", "hidden"][how]
                );
            }
        }
        *HIDDEN.lock().unwrap_or_else(|e| e.into_inner()) = hidden_now.clone();
    }

    // People: [seen, deleted, kept].
    let mut p_counts = [0u32; 3];
    if what & feed::CLEAR_PEDS != 0 {
        for &e in &peds {
            breathe();
            if !may_go_ped(e) {
                continue;
            }
            let Some(d) = far(e) else { continue };
            if d > remove_radius() {
                continue;
            }
            farthest = farthest.max(d);
            p_counts[0] += 1;
            if delete(DELETE_PED, e)[1] {
                p_counts[1] += 1;
                gone.push(e);
            } else {
                p_counts[2] += 1;
            }
        }
    }

    // The check that does not lean on a native's meaning: the game's own lists, a frame
    // later, gathered the same way.
    next_frame();
    let (after_peds, after_vehicles, ..) = gather().unwrap_or_default();
    let listed_still = gone.iter().filter(|e| after_peds.contains(e) || after_vehicles.contains(e)).count() as u32;
    tracing::info!(
        hops,
        asked,
        found_people = peds.len(),
        found_vehicles = vehicles.len(),
        farthest_m = farthest as u32,
        vehicles_seen = v_counts[0],
        vehicles_deleted_at_once = v_counts[1],
        vehicles_deleted_a_frame_later = v_counts[2],
        vehicles_hidden = v_counts[3],
        vehicles_kept = v_counts[4],
        people_out_of_seats = out_of_seats,
        hidden_earlier_now_deleted = hidden_before[0],
        hidden_earlier_still_there = hidden_before[1],
        people_seen = p_counts[0],
        people_deleted = p_counts[1],
        people_kept = p_counts[2],
        listed_still,
        listed_after_people = after_peds.len(),
        listed_after_vehicles = after_vehicles.len(),
        frames = frames.get(),
        ms = (now_us().saturating_sub(started) / 1000),
        first_vehicle = %first_vehicle,
        player = %format!("{:016x}:{:016x}", me[0], me[1]),
        own = %format!("{:016x}:{:016x}", mine[0], mine[1]),
        "title natives: removing around the player (GET_PED_NEARBY_PEDS/_VEHICLES asked of the player and of every person found in turn; a vehicle: the people in its seats, SET_ENTITY_AS_MISSION_ENTITY, DELETE_VEHICLE, DELETE_ENTITY, the same a frame later, then put under the ground unseen; then the lists read again)"
    );
    let removed = v_counts[1] + v_counts[2] + p_counts[1];
    let removed = removed - listed_still.min(removed);
    let (hidden, kept, seen) = (v_counts[3], v_counts[4] + p_counts[2] + listed_still, v_counts[0] + p_counts[0]);
    if seen == 0 {
        return "Nothing around to remove".to_owned();
    }
    let mut said = format!("{removed} removed");
    if hidden > 0 {
        said.push_str(&format!(", {hidden} vehicles hidden (the game would not delete them)"));
    }
    if kept > 0 {
        said.push_str(&format!(", {kept} kept by the game"));
    }
    said.push_str(&format!("; the farthest at {} m", farthest as u32));
    said
}

thread_local! {
    /// This thread is in [`tick_hook`] (a native called from it comes through the hook again).
    static INSIDE: Cell<bool> = const { Cell::new(false) };
}

// Our own way's removing (no ViceHook): a fiber of ours on the script update thread. See the
// module's note, "Removing without ViceHook".

/// A removal is under way on our fiber: asked for and taken, its outcome not yet said.
static RUNNING: AtomicBool = AtomicBool::new(false);
/// One thread at a time looks at the removal's state.
static BUSY: AtomicBool = AtomicBool::new(false);
/// The thread that drives the removal (0: none yet), and when its tick last came.
static OWNER: AtomicU32 = AtomicU32::new(0);
static OWNER_SEEN_US: AtomicU64 = AtomicU64::new(0);
/// Our fiber (0: not made yet), and the fiber it gives the thread back to.
static REMOVAL_FIBER: AtomicUsize = AtomicUsize::new(0);
static BACK_FIBER: AtomicUsize = AtomicUsize::new(0);
/// What the removal under way is to remove.
static REMOVAL_WHAT: AtomicU32 = AtomicU32::new(0);
/// The title's frame and the time at which the removal last gave the thread back.
static PAUSED_FRAME: AtomicU64 = AtomicU64::new(0);
static PAUSED_US: AtomicU64 = AtomicU64::new(0);
/// The natives of [`REMOVE_NEEDS`] the image does not state (set by [`start`]).
static REMOVE_LACKS: OnceLock<Vec<&'static str>> = OnceLock::new();

/// `FIBER_FLAG_FLOAT_SWITCH`: the floating point state is switched with the fiber.
const FIBER_FLOAT_SWITCH: u32 = 1;
/// The stack kept back for our fiber (the natives run on it).
const FIBER_STACK: usize = 4 << 20;
/// The longest the removal waits for a new frame of the title before it goes on anyway.
const FRAME_WAIT_US: u64 = 250_000;
/// How long the driving thread may be quiet before another takes over.
const OWNER_QUIET_US: u64 = 2_000_000;

/// The fiber this thread runs (`NtTib.FiberData`, what the `GetCurrentFiber` macro reads);
/// only meaningful where `IsThreadAFiber` says yes.
fn current_fiber() -> usize {
    let fiber: usize;
    // SAFETY: reads one field of this thread's own block.
    unsafe {
        std::arch::asm!("mov {}, gs:[0x20]", out(reg) fiber, options(nostack, readonly, preserves_flags));
    }
    fiber
}

/// What our removal does between its parts: the thread goes back to the game until a later
/// frame.
fn own_pause() {
    PAUSED_FRAME.store(darner_gpu::frames_begun(), Relaxed);
    PAUSED_US.store(now_us(), Relaxed);
    // SAFETY: the fiber that switched to ours in this tick, which waits in `own_switch`.
    unsafe { windows_sys::Win32::System::Threading::SwitchToFiber(BACK_FIBER.load(Relaxed) as *const _) };
}

/// Our fiber: one removal each time it is switched to while none is under way. Never returns
/// (that would end the thread); nothing unwinds out of it.
unsafe extern "system" fn removal_fiber(_: *mut std::ffi::c_void) {
    loop {
        let what = REMOVAL_WHAT.load(Relaxed);
        let said = std::panic::catch_unwind(|| remove(call_own, what, &own_pause)).unwrap_or_else(|_| "Remove: stopped by a mistake of ours (see the log)".to_owned());
        tracing::info!(said, what, "title natives: removing asked on the F1 cheat page (our own way, no ViceHook: on our fiber on the script update thread)");
        feed::native_say(said);
        RUNNING.store(false, Relaxed);
        // SAFETY: as in `own_pause`.
        unsafe { windows_sys::Win32::System::Threading::SwitchToFiber(BACK_FIBER.load(Relaxed) as *const _) };
    }
}

/// Switches this thread to our fiber until it pauses or is done; `Err`: why it could not.
fn own_switch() -> Result<(), &'static str> {
    use windows_sys::Win32::System::Threading::{ConvertThreadToFiberEx, CreateFiberEx, IsThreadAFiber, SwitchToFiber};
    // SAFETY: this thread's own state; our fiber is switched to only from here, by one thread
    // at a time ([`BUSY`]), and only while it waits in one of its two switches back.
    unsafe {
        let back = if IsThreadAFiber() != 0 { current_fiber() } else { ConvertThreadToFiberEx(std::ptr::null(), FIBER_FLOAT_SWITCH) as usize };
        if back == 0 {
            return Err("the game's thread could not be made a fiber");
        }
        let mut ours = REMOVAL_FIBER.load(Relaxed);
        if ours == 0 {
            ours = CreateFiberEx(0, FIBER_STACK, FIBER_FLOAT_SWITCH, Some(removal_fiber), std::ptr::null()) as usize;
            if ours == 0 {
                return Err("no fiber could be made");
            }
            REMOVAL_FIBER.store(ours, Relaxed);
            tracing::info!(
                thread = windows_sys::Win32::System::Threading::GetCurrentThreadId(),
                "title natives: a fiber of ours made on the script update thread for removing (no ViceHook)"
            );
        }
        BACK_FIBER.store(back, Relaxed);
        SwitchToFiber(ours as *const _);
    }
    Ok(())
}

/// Our own way's removal, from the tick: begun when asked, gone on with at each later frame.
fn own_removal() {
    if BUSY.swap(true, Relaxed) {
        return;
    }
    own_removal_alone();
    BUSY.store(false, Relaxed);
}

fn own_removal_alone() {
    // SAFETY: a plain query.
    let thread = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    let (now, running) = (now_us(), RUNNING.load(Relaxed));
    let owner = OWNER.load(Relaxed);
    if owner != thread {
        // Another thread's: only its own drives it, unless it has gone quiet with nothing
        // under way.
        if owner != 0 && (running || now.saturating_sub(OWNER_SEEN_US.load(Relaxed)) < OWNER_QUIET_US) {
            return;
        }
        OWNER.store(thread, Relaxed);
        tracing::info!(thread, before = owner, "title natives: the thread the game's scripts call natives on, which drives removing (no ViceHook)");
    }
    OWNER_SEEN_US.store(now, Relaxed);
    if running {
        // Once a frame of the title.
        if darner_gpu::frames_begun() == PAUSED_FRAME.load(Relaxed) && now.saturating_sub(PAUSED_US.load(Relaxed)) < FRAME_WAIT_US {
            return;
        }
        let _ = own_switch();
        return;
    }
    let what = feed::native_take_clear();
    if what == 0 {
        return;
    }
    let lacks = REMOVE_LACKS.get().map_or(0, Vec::len);
    let refused = if lacks != 0 {
        Some(format!("Remove: this build of the game lacks {lacks} of the commands it needs"))
    } else {
        REMOVAL_WHAT.store(what, Relaxed);
        RUNNING.store(true, Relaxed);
        own_switch().err().map(|why| {
            RUNNING.store(false, Relaxed);
            format!("Remove: {why}")
        })
    };
    if let Some(said) = refused {
        tracing::info!(said, what, "title natives: removing asked on the F1 cheat page (our own way, no ViceHook) and not begun");
        feed::native_say(said);
    }
}

/// The rows' work on our own way, in the tick: the densities, then the removal.
fn own_tick() {
    densities(call_own);
    own_removal();
}

/// What the title's `PLAYER_PED_ID` handler calls first (`darner_loader::native_hook`), on
/// the script update thread. Must not unwind. An atomic load or two unless one of the rows
/// is used.
pub extern "system" fn tick_hook(context: *const Context) {
    if context.is_null() || !(feed::native_active() || RUNNING.load(Relaxed)) {
        return;
    }
    // (A negative count asks the handler for its id: not a call of the game's scripts.)
    // SAFETY: the context the title passes its handler.
    if unsafe { (*context).argc } < 0 || INSIDE.with(|i| i.replace(true)) {
        return;
    }
    let _ = std::panic::catch_unwind(own_tick);
    INSIDE.with(|i| i.set(false));
}

/// Says to the cheat page whether these rows can be used, and (with ViceHook) registers the
/// script the first time one is.
pub(crate) fn start() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Relaxed) {
        return;
    }
    let _ = std::thread::Builder::new().name("darner-title-natives".into()).spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(1));
        if !darner_loader::queue_hook::asked() {
            feed::set_natives(Err("cheats are off (DARNER_CHEATS=0)".to_owned()));
            return;
        }
        if vice_module().is_some() {
            let Some(v) = vice() else {
                feed::set_natives(Err("ViceHook is loaded but lacks the exports expected".to_owned()));
                return;
            };
            feed::set_natives(Ok(()));
            tracing::info!("title natives: ViceHook is loaded; the cheat page's density and clear-area rows go through its exports");
            // Nothing of ViceHook's is called before one of the rows is used.
            while !feed::native_active() {
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            // SAFETY: a plain query for this program's own module.
            let own = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as usize;
            (v.register)(own, vice_script);
            tracing::info!("title natives: a script registered with ViceHook for the cheat page's rows");
            return;
        }
        let state = match darner_loader::native_hook::state() {
            None => Err("the game's natives were not looked for".to_owned()),
            Some(s) => match s.tick {
                Err(why) => Err(why.to_owned()),
                Ok(()) => {
                    let there = |id: u64| s.natives.iter().any(|(n, _)| *n == id);
                    let missing: Vec<String> = DENSITY_NEEDS.iter().filter(|id| !there(**id)).map(|id| format!("{id:016X}")).collect();
                    let remove_lacks: Vec<&'static str> = REMOVE_NEEDS.iter().filter(|(id, _)| !there(*id)).map(|(_, name)| *name).collect();
                    if missing.is_empty() {
                        tracing::info!(
                            found = s.natives.len(),
                            wanted = WANTED.len(),
                            remove_lacks = ?remove_lacks,
                            "title natives: the cheat page's density and remove rows are offered on our own way (no ViceHook): PLAYER_PED_ID calls ours first; densities are set in that call, removing runs on a fiber of ours on that thread unless `remove_lacks` names natives this build does not state"
                        );
                        let _ = REMOVE_LACKS.set(remove_lacks);
                        Ok(())
                    } else {
                        tracing::info!(missing = ?missing, "title natives: natives the density rows need are not stated by this build's code (ids)");
                        Err(format!("{} of the game's natives are not in this build", missing.len()))
                    }
                }
            },
        };
        if let Err(why) = &state {
            tracing::info!(why, "title natives: the cheat page's density and remove rows are not offered");
        }
        feed::set_natives(state);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_native_a_row_calls_is_looked_for_once() {
        for id in DENSITY_NEEDS.iter().chain(REMOVE_NEEDS.iter().map(|(id, _)| id)) {
            assert_eq!(WANTED.iter().filter(|w| *w == id).count(), 1, "{id:016X}");
        }
        assert_eq!(WANTED.len(), DENSITY_NEEDS.len() + REMOVE_NEEDS.len() + 1);
    }

    /// The two fibers as the tick drives them, with something harmless in the removal's
    /// place: a thread made a fiber, ours switched to and back from, twice.
    #[test]
    fn a_thread_goes_to_a_fiber_of_ours_and_comes_back() {
        use windows_sys::Win32::System::Threading::{ConvertThreadToFiberEx, CreateFiberEx, DeleteFiber, IsThreadAFiber, SwitchToFiber};
        static STEPS: AtomicU32 = AtomicU32::new(0);
        static BACK: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "system" fn other(_: *mut std::ffi::c_void) {
            loop {
                STEPS.fetch_add(1, Relaxed);
                // SAFETY: the fiber that switched here waits in its own switch.
                unsafe { SwitchToFiber(BACK.load(Relaxed) as *const _) };
            }
        }
        std::thread::spawn(|| {
            // SAFETY: this thread's own fibers, switched between on it alone.
            unsafe {
                assert_eq!(IsThreadAFiber(), 0);
                let back = ConvertThreadToFiberEx(std::ptr::null(), FIBER_FLOAT_SWITCH) as usize;
                assert!(back != 0 && IsThreadAFiber() != 0);
                assert_eq!(current_fiber(), back);
                let ours = CreateFiberEx(0, FIBER_STACK, FIBER_FLOAT_SWITCH, Some(other), std::ptr::null());
                assert!(!ours.is_null());
                BACK.store(back, Relaxed);
                SwitchToFiber(ours);
                assert_eq!(STEPS.load(Relaxed), 1);
                SwitchToFiber(ours);
                assert_eq!(STEPS.load(Relaxed), 2);
                assert_eq!(current_fiber(), back);
                DeleteFiber(ours);
            }
        })
        .join()
        .unwrap();
    }
}
