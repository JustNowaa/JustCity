<p align="center"><img src="docs/justcity-logo.png" alt="JustCity" width="200"></p>

# JustCity

**English** · [Türkçe](README.tr.md)

**JustCity is built on the Darner engine.**

JustCity is a modified version of the [Darner](https://git.gtahub.st/TrustNo1/Darner) engine and is
distributed under the same licence (GPL-3.0-or-later). All of Darner's copyright and credit lines
are kept: [LICENSE](LICENSE), [CREDITS.md](CREDITS.md).

> **This repository holds no game files and never will.** JustCity is only a compatibility layer;
> to run it you need the Xbox Series folder of **your own legal copy** of the game (the folder with
> `game_scarlett_master.exe`). Do not ask for or share game files, keys, or links to them.

- **Fluxer:** <https://fluxer.gg/i57fqQoA>
- **Discord:** <https://discord.gg/qUA6ZFEKzE>
- **Support the project:** <https://buymeacoffee.com/justnowaaac>
- **Releases:** <https://github.com/JustNowaa/JustCity/releases>

## What it does

- **Launcher:** a double click on `JustCity.exe` opens the launcher first. The main graphics
  settings are changed there, and it shows a rough FPS estimate for your settings and hardware.
- **Game preparation:** one button translates the game's shaders and compiles its pipelines. It is
  done once and takes away most of the stutter. **PLAY** on a game that is not prepared does not
  start it: it tells you what to do and prepares it with one click.
- **Tested settings:** it starts with one set of settings tested on an RTX 4050 6 GB (below).
- **English and Turkish:** the launcher and the in-game **F1** settings menu are in both languages.
  The launcher follows Windows' language; the **TR / EN** switch at its top right changes it.

## Requirements

- Windows 10 or 11 (64-bit), a CPU with AVX2
- 32 GB of RAM recommended, the game on an SSD, and a page file of 16 GB or more
- An NVIDIA GeForce RTX card with a recent driver (RTX 20 or later; RTX 40 or later for frame
  generation). AMD and Intel cards may start but are untested.
- The folder of your own copy of the game

## Installing

1. Download the newest zip from [Releases](https://github.com/JustNowaa/JustCity/releases/latest)
   and take `JustCity.exe` out of it (or build it from source, below).
2. Put the file into the game's folder, beside `game_scarlett_master.exe`.
   To keep it in another folder, make a file named `oyun-yolu.txt` beside it and write the full path
   of `game_scarlett_master.exe` on its first line.
3. Double-click `JustCity.exe`. If Windows says the publisher is unknown: "More info" → "Run anyway"
   (the file is not signed).
4. Press **PLAY** and follow the steps it shows. On a PC where the game has never run, the first
   preparation is short; after the game has been started and closed once, PLAY asks for the full
   preparation (it can take long, and is done once).

The first start asks once whether to download NVIDIA's DLSS and frame generation files (about
70 MB) from NVIDIA's own GitHub. They are NVIDIA's and not part of this program; say no and the
game still runs.

## Settings

Starting settings (change them in the launcher, or in the game with F1): the Fast profile (the
Series S picture), a 1280x720 scene, DLSS Quality to 2560x1440, medium textures, frame generation 2x
where the card has it, sharpening 0.5, mouse and keyboard on, and the game's own detail settings at
their lightest.

Settings, saves, caches and logs are in `%LOCALAPPDATA%\JustCity`. For another folder, make a file
named `ev-klasoru.txt` beside `JustCity.exe` with the folder's path on its first line (or set
`DARNER_HOME`). The settings file is `justcity-settings.txt`; the play logs are
`logs\justcity-play-<date>-<time>-<number>.log`.

### The F1 menu

In the game, **F1** opens every setting; each row says under it what it does. Its pages:

| Page | What is in it |
|---|---|
| PICTURE | Graphics profile, resolution, DLSS, sharpening, FPS limit |
| LIGHTING | Ray tracing and ambient light |
| MEMORY | Texture quality and the video memory limit |
| FRAME GENERATION | Frame generation and its type |
| DISPLAY AND INFO | Display options, what limits the FPS (F2) |
| STATS PANEL | What the panel opened with F3 shows |
| CONTROLS | Keyboard, mouse and gamepad |
| TOOLS | Preparing shaders, clearing the cache, saves, resetting the settings |
| ADVANCED | Switches for tests; leave them alone unless you know what they do |

Most settings apply after a restart of the game, which the menu does itself. If the game does not
start with a setting you chose, start `JustCity.exe` with **Shift** held: for that start the
resolution, ray tracing, frame generation and texture quality are the defaults, and you can put it
right in F1.

Inside the code the engine keeps its own names (the `darner-*` crates, the `DARNER_*` switches).

## FPS estimates

In the open world, frame generation **off**, the Fast profile and medium textures. The left end of
each range is a busy place (in the city, heavy traffic), the right end a quiet one. With frame
generation 2x on, the FPS shown on screen is about 1.7 times this.

| Graphics card | 1280x720 scene, DLSS Quality | 960x540 scene, DLSS Performance |
|---|---|---|
| RTX 3050 | 16–25 | 19–32 |
| RTX 2060 | 17–27 | 20–34 |
| **RTX 4050 Laptop 6 GB (measured)** | **18–27** | **20–35** |
| RTX 3060 | 19–31 | 22–38 |
| RTX 4060 | 22–36 | 25–44 |
| RTX 4070 | 25–42 | 27–49 |
| RTX 4080 | 27–47 | 29–54 |

**Only the RTX 4050 Laptop row is a real measurement** (i5-13500H, 32 GB of RAM, a 2560x1440
display). The other rows are the launcher's rough guess: it reads a score from the card's name and
scales the measured PC by it, taking the processor to be of the same class and the card's memory to
be enough. The processor limits the speed most of the time, so stronger cards gain little. The
launcher shows the same guess for your own hardware and settings. Tell us what you measure and we
will correct the table.

## Building from source

You need [Rust](https://rustup.rs) (the toolchain is pinned in the repository) and the Visual Studio
Build Tools with "Desktop development with C++".

```powershell
git clone https://github.com/JustNowaa/JustCity.git
cd JustCity
cargo build --locked --release -p darner
```

The result is `target\release\darner.exe`; rename it to `JustCity.exe` and put it into the game's
folder.

## Reporting a problem

Say which graphics card and Windows version you have, and attach the newest play log
(`justcity-play-...log` in the `logs` folder). The log can hold folder names of your PC; look
through it before you share it.

**Gray or low-quality textures that come right after a while:** make the Windows page file larger
(16 to 24 GB). The game takes a lot of memory, and with a small page file textures arrive late.

## Thanks and licence

JustCity stands on the **Darner** engine by TrustNo1 and its contributors; the real work is theirs.
Every contribution and project used: [CREDITS.md](CREDITS.md).

GPL-3.0-or-later: [LICENSE](LICENSE). What JustCity changes against Darner is in this repository's
commit history.
