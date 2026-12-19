# Repeatable test route: design

## Why

Manual and scripted test runs do not repeat. The player starts wherever
the last autosave left them, and `LARP_INPUT_SCRIPT` counts from process
start, so the same presses land at a different moment each run (shader
compile and loading time vary). A walk that cleared a street last run
walks into a wall or a tree the next. Two runs cannot be compared.

Goal: every run of a scene starts at the same spot and time of day, walks
the same path, drives the same route, shoots the same target, takes the
same screenshots, and reports frame times per segment, so runs (and
builds) can be compared directly. Scenes together cover day, night,
shadows, weather and driving.

## Goals

- Same start state every run: position, heading, time of day, weather,
  inventory, nearby vehicle.
- Same inputs at the same moments relative to the player having control,
  not to process start.
- One command runs one scene or all of them and leaves a result folder:
  frame times per segment, screenshots at fixed moments, log, crash log.
- Routes are easy to make: play the route once with a controller while it
  records; replays use the recording.

## Non-goals

- Calling the game's own script functions (teleport, set clock, spawn
  vehicle, force weather). That needs reverse engineering of this build's
  native table, which cannot be checked without the game. Saves give the
  same result for start state.
- Bit-exact determinism. The simulation is not lock-stepped to the input
  poll; small drift over long drives is accepted.
- Automatic image diffing. Screenshots are kept side by side; comparing
  them is by eye for now.

## Anti-goals

- No game data in the repository: saves stay on the user's machine.
- Nothing changes for players: every new behaviour is behind an
  environment variable the runner sets.

## Approaches considered

1. **Frozen saves + input timed from "in world" + recording (picked).**
   Loading a save puts the player at the save spot (confirmed by the
   user, 2026-12-19). Each run gets a fresh copy of a frozen data folder
   through `LARP_DATA_DIR`, so autosaves never move the start. Works
   today, no reverse engineering.
2. **Call the game's script functions (teleport, clock, weather, spawn).**
   Most flexible, but needs this build's native handlers found and
   checked in the game; not possible from here.
3. **Hand-written routes from process start (what exists).** Breaks on
   every change of load time and every different spawn.

## Design

### Scene pack (on the user's machine, not in the repo)

```
<pack>\<scene>\data\        frozen copy of the data folder, saved at the start spot
<pack>\<scene>\route.txt    input script (recorded or hand-written)
<pack>\<scene>\scene.ini    optional: env overrides, one NAME=value a line
```

Suggested scenes: `day-street` (car parked beside the player, a gun
equipped), `night-street` (same spot at night), `rain`, `golden-hour`
(long shadows), `countryside-drive`.

### Input script additions (`crates/larp-hle/src/modules/gameinput/script.rs`)

- New time form `w<seconds>`: seconds since the first in-game tick (the
  title's `frame_game_state_ingame_tick_q`, which loading screens do not
  run). Steps with `w` times never happen before the world is up.
- New step `until-world <button> <every-ms>`: from its time on, presses
  the button repeatedly until the first in-game tick. Gets past the start
  screen ("press A") however long compiling takes.
- New step `shot <name>`: saves the next presented frame as
  `<LARP_INPUT_SCRIPT_OUT>\<name>.png` (`larp_gpu::capture::shoot`).
- New step `mark <label>`: writes `# <label>` into the `LARP_FRAMETIMES`
  file, so frame times split into segments (walk, drive, shoot...).
- New step `done`: writes `<LARP_INPUT_SCRIPT_OUT>\done`; the runner then
  closes the game.

### Recording (`LARP_INPUT_RECORD=<file>`)

While set, host pad slot 0 is written to the file as a script: from the
first in-game tick on, each change of buttons as `down`/`up`, sticks and
triggers (rounded to 0.05) as `stick`/`trigger`, all with `w` times. The
user then adds `mark`/`shot` lines where they want them. Only a
controller is recorded; keyboard and mouse are not (mouse look does not
go through the pad).

### Runner (`scripts/test-route.ps1`)

```
.\scripts\test-route.ps1 -Pack D:\vr-tests -Scene all [-Runs 3]
.\scripts\test-route.ps1 -Pack D:\vr-tests -Scene day-street -Record
.\scripts\test-route.ps1 -Pack D:\vr-tests -Scene day-street -Freeze
```

Each run of a scene:

1. Copy `<scene>\data` to a fresh temp folder; `LARP_DATA_DIR` points
   there (the frozen copy is never written).
2. Set `LARP_CROWD_DENSITY=0` and `LARP_TRAFFIC_DENSITY=0` (no random
   peds or cars in the way), `LARP_FRAMETIMES`, `LARP_INPUT_SCRIPT`,
   `LARP_INPUT_SCRIPT_OUT`, then `scene.ini` overrides (a scene that needs
   a parked ambient car sets `LARP_TRAFFIC_DENSITY=1`).
3. Start the game through `play.ps1` (same game folder, caches,
   runtimes).
4. Wait for `done`, the process ending, or a time limit; then close it.
5. Keep in `<pack>\results\<timestamp>\<scene>-<run>\`: `frametimes.txt`,
   the screenshots, the log, `crashes.log` if any, and `summary.txt`.

`summary.txt`, and one table for the whole batch: per segment average fps,
1% low, 0.1% low, longest frame; plus the previous batch's table beside it.

`-Record` runs the scene with `LARP_INPUT_RECORD=<scene>\route.txt`
(keeping an old route as `route.txt.bak`) and a start press, with no time
limit; the user quits the game when the route is done. `-Freeze` copies
the current data folder into `<scene>\data` (after the user saved at the
start spot).

## Left to the builder

- Exact log wording.
- How the runner finds the game exe and log (reuse `play.ps1`).
- Rounding and de-duplication rules for recorded stick values.
