# Repeatable Test Route Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every run of a test scene starts from the same save, plays the same inputs timed from "player has control", takes the same screenshots and reports frame times per segment.

**Architecture:** The input script (`LARP_INPUT_SCRIPT`) gains a world clock (first in-game tick), a start-screen press loop, and `shot`/`mark`/`done` steps; a recorder (`LARP_INPUT_RECORD`) writes the controller's inputs as such a script. A PowerShell runner copies a frozen data folder per run, sets the env, starts `vodka.exe`, waits for `done` and summarises frame times.

**Tech Stack:** Rust (larp-hle, larp-gpu, apps/larp), PowerShell 5.1+.

**Spec:** `docs/superpowers/specs/2026-12-19-repeatable-test-route-design.md`

## Global Constraints

- New behaviour only when `LARP_INPUT_SCRIPT` / `LARP_INPUT_RECORD` is set; nothing changes for players.
- No game data in the repository.
- New script parsing and recording logic depends on `std` only (unit-testable off Windows: this container cannot build the Windows crates; CI clippy on `windows-latest` checks the rest).
- Clippy-clean new code (`cargo clippy --workspace --all-targets -- -D clippy::correctness`).

## Review Focus

- A `w` step in a script when the build has no in-game tick hook: the step never fires; log one warning at load naming why.
- `until-world` when the world never comes (crash at start screen): presses keep going; the runner's time limit ends the run.
- `shot`/`done` with `LARP_INPUT_SCRIPT_OUT` unset: warn once, skip; never panic.
- `mark` with `LARP_FRAMETIMES` unset: no-op.
- Recording a stick resting at small drift: rounds to 0, no line written (rounding 0.05, dead zone 0.1).

---

### Task 1: World clock

**Files:**
- Create: `crates/larp-hle/src/world.rs`
- Modify: `crates/larp-hle/src/lib.rs` (`pub mod world;`), `apps/larp/src/hooks.rs` (`ingame_ticking` calls `larp_hle::world::ticked()` before the original; `reflex` calls `set_hooked()` when the tick detour is placed)

**Interfaces:**
- Produces: `pub fn ticked()`; `pub fn since() -> Option<std::time::Duration>` (None before the first tick); `pub fn hooked() -> bool`; `pub fn set_hooked()`.

- [ ] Test `since_is_none_until_the_first_tick_then_grows`.
- [ ] Implement with a `OnceLock<Instant>`; `hooked` an `AtomicBool`.
- [ ] Commit.

### Task 2: Script grammar

**Files:**
- Create: `crates/larp-hle/src/modules/gameinput/script/steps.rs` (std-only: `When`, `What`, `Step`, `parse`)
- Modify: `crates/larp-hle/src/modules/gameinput/script.rs` (use `steps`)

**Interfaces:**
- Produces: `enum When { Seconds(Duration), Frame(u64), World(Duration) }`; `What` adds `UntilWorld(u32, Duration)`, `Shot(String)`, `Mark(String)`, `Done`; `pub fn parse(text: &str, buttons: &[(&str, u32)]) -> Result<Vec<Step>, (usize, String)>`.

- [ ] Tests: `w12.5 press a` → `World(12.5 s)`; `0s until-world a 1500` → `UntilWorld(A, 1500 ms)`; `w3 shot street-day` / `w3 mark walk` / `w90 done`; `shot` with no name, `until-world a 0`, `wx` refused with line number; existing forms unchanged.
- [ ] Implement; `What` and `When` stay `Clone, Debug, PartialEq`.
- [ ] Commit.

### Task 3: Script runtime and frame-time marks

**Files:**
- Modify: `crates/larp-hle/src/modules/gameinput/script.rs`, `crates/larp-gpu/src/frametimes.rs`

**Interfaces:**
- Consumes: Task 1 `world::since`, Task 2 steps.
- Produces: `larp_gpu::frametimes::mark(label: &str)` writes `# <label>` and flushes (no-op when off).

- [ ] Due rule: `World(t)` due when `world::since() >= t`. `UntilWorld` presses its button for 150 ms every interval until `world::since()` is Some, then ends.
- [ ] `Shot(name)` → `larp_gpu::capture::shoot(<out>/<name>.png)`; `Done` → write `<out>/done`; `<out>` = `LARP_INPUT_SCRIPT_OUT`; missing → warn once.
- [ ] Log every step at info so runs line up in logs.
- [ ] Commit.

### Task 4: Recorder

**Files:**
- Create: `crates/larp-hle/src/modules/gameinput/record.rs` (pure `Recorder` + `Source` wrapper)
- Modify: `crates/larp-hle/src/modules/gameinput.rs` (`script::wrap(record::wrap(host()))`)

**Interfaces:**
- Produces: `Recorder::new(buttons: &'static [(&'static str, u32)])`; `fn observe(&mut self, at: Duration, buttons: u32, axes: [f32; 6]) -> Vec<String>` (axes: lt, rt, lx, ly, rx, ry); `Recorder::HEADER`.

- [ ] Tests: button set → `w1.000 down A`; cleared → `up A`; stick 0.52,0.0 → `stick l 0.50 0.00`; drift 0.04 → nothing; back to rest → `stick l 0 0`; trigger 1.0 → `trigger r 1.00`.
- [ ] Wrapper records slot 0 only once `world::since()` is Some; flushes each poll that wrote.
- [ ] Commit.

### Task 5: Runner, example route, docs

**Files:**
- Create: `scripts/test-route.ps1`, `scripts/test-route-example.txt`
- Modify: `scripts/build-release.ps1` (ship both beside `play.ps1`), `README.md` ("Repeatable test runs" section)

- [ ] `-Pack`, `-Scene` (`all` or names), `-Runs`, `-Record`, `-Freeze`, `-TimeLimit` (default 1800 s), `-Game` (default `play.txt`).
- [ ] Per run as in the spec; stderr to `log.txt`; `crashes.log` copied from the temp data dir; `summary.csv` per scene/run/segment (avg fps, 1% low, 0.1% low, longest ms), previous batch beside.
- [ ] Commit, push, draft PR.
