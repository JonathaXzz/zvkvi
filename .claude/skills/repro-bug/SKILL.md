---
name: repro-bug
description: Use when asked to reproduce, retest or narrow down a vodka-rdna bug report or GitHub issue (crash, device removed 0x887A0005/0x887A0006, hang, stall, black screen, flicker, missing objects, stutter, memory growth), when a player asks whether something "can be turned off", or when a reply would otherwise only suggest F10 or launcher settings.
---

# Reproducing a vodka-rdna bug

## Core principle

The F10 menu and the launcher's settings are a few of the layer's switches. The
source reads close to 400 `LARP_*` switches, and most of them are in no menu.
Ray tracing, for example, has no F10 toggle but `LARP_RT=off` turns it off. A
repro's result is a **switch or a code location** that makes the bug come and go,
not a list of menu settings. Never say "it can't be turned off" or "there is no
setting for that" before you have run `switches.sh` for it.

Every run goes to a folder of its own, with its own log, so a run can be compared
with the report and with the other runs.

## Where this runs

- **Running the game** needs Windows, an AMD card, the maintainer's copy of the
  game and a vodka build. Claude Code on that PC runs `repro.ps1` with
  `powershell -ExecutionPolicy Bypass -File ...` (its Bash tool is Git Bash).
- **Anywhere else** (Linux, a cloud session): do steps 1 to 3 and write the plan
  (step 6) with "not run" as the result, to `issue-<n>-plan.md` in the scratchpad
  or the folder you were given, with the `repro.ps1` command lines for the PC.
  Don't make up a run.

## Steps

### 1. Read the report

```bash
gh api repos/VGLALALA/vodka-rdna/issues/<n> --jq '.title, .body'
gh api "repos/VGLALALA/vodka-rdna/issues/<n>/comments?per_page=100" --jq '.[] | "--- \(.user.login)\n\(.body)"'
```

Download the attached `launcher.log`, `crashes.log` and save zips into
`%LOCALAPPDATA%\vodka-rdna-repro\issue-<n>-report\`, **never inside the
repository**: `.larp-root` forbids game-derived files below it.

### 2. Fill in the report's facts

From the issue form, and from the reporter's `launcher.log` (its info lines list
the settings and switches in effect, and the build):

| Fact | Where | `repro.ps1` |
| --- | --- | --- |
| build / version | `vodka build` line, issue form | `-Vodka` that release's folder |
| card, driver | issue form, `specs.txt` in their zip | note it if it differs from the PC |
| console profile | issue form | `-Console series-x` / `series-s` |
| resolution, frame rate | issue form, log | `-Resolution 2560x1440`, `-FrameRate` |
| upscaler, frame generation, RT | issue form, `settings.ini`, log | `-Env` with the switch, or the run's `settings.ini` |
| the reporter's own `LARP_*` | log, "Custom Environment Variables" in comments | `-Env` / `-EnvFile` |
| save and steps | issue form, attachments | `-Save` |
| **signature** | exit code, exception, `+0x` offset, faulting module, the last `command N (op M)` breadcrumb, shader/pipeline hashes, the stalled thread | compared with `signature.txt` |

The signature is what decides later whether a run reproduced the bug.

- **No breadcrumbs in the report** (their log says no GPU diagnostics, or
  `0x887A0004`: DRED was off): the signature is only the exit code for now. Your
  baseline run has DRED on, so **its** breadcrumb becomes the signature the
  isolation runs are compared with. Also ask the reporter for a log with
  Diagnostic Mode on.
- **No save** and the bug needs a place in the story: ask for the save. A run
  without it may never reach the scene; if you run anyway, write "no save" in the
  plan, and a clean run then proves nothing.

### 3. Find the switches for this bug (required)

Turn the symptom into words and search the source:

```bash
bash .claude/skills/repro-bug/scripts/switches.sh <words>       # name, file:line, comment
bash .claude/skills/repro-bug/scripts/switches.sh -v LARP_NAME  # every mention, the comments above its reads
```

| Symptom | Words to try |
| --- | --- |
| device removed, breadcrumb on an op | `guard indirect mesh dispatch skip pipeline` and the op's kind |
| ray tracing, reflections, lighting | `ray bvh tlas blas rayregen LARP_RT` |
| crash while compiling shaders | `pipeline compile compiler shader dxil` |
| hang, stall watchdog | `stall wait fence queue` |
| flicker, wrong pixels, foliage | `kill quad coherent lane barrier` |
| stutter, fps | `pacing upload arena cache frame` |
| memory growth | `trim mips pool budget heap` |

A word matches the start of a word in the switch's name, file or comment, so
`rt` finds `LARP_RT_*` but not "start". Read `-v` for each candidate before you
use it: its default, its values, and what the other value does. A switch a
maintainer named in the issue's comments is a candidate too, but check it with
`-v` like the others. Then pick:

- **isolating switches**: each one turns off or bypasses one part of the layer (RT off,
  a guard on, a pipeline skipped, a workaround off);
- **reporter's switches**: what they had set, kept in the baseline.

### 4. The baseline run

Run the reporter's settings, unchanged, with `-Label baseline`:

```powershell
powershell -ExecutionPolicy Bypass -File .claude\skills\repro-bug\scripts\repro.ps1 `
  -Issue 331 -Vodka D:\vodka-rdna -Resolution 2560x1440 `
  -Env 'LARP_GUARD_MESH_INDIRECT=1' -Save "$env:LOCALAPPDATA\vodka-rdna-repro\issue-331-report\default.zip" `
  -Label baseline
```

- With steps in the game (load a save, walk somewhere): tell the person at the
  PC the steps, numbered, and let the script wait for the game to end.
- With a crash at start or while compiling: `-Seconds 900`, no person needed.
- `-Vodka` is the build to test: the reporter's release to reproduce the bug
  (`gh release download <tag> -R VGLALALA/vodka-rdna -p vodka-rdna-win64.zip`,
  extracted outside the repository), `target\release` to test a fix.
- A setting the report doesn't give (frame rate, say): `repro.ps1`'s default,
  written in the plan as assumed.

Compare `signature.txt` with the report's signature:

- **reproduced**: same exit code and the same breadcrumb op, offset or hashes;
- **another failure**: it failed differently. Write that down, don't count it;
- **not reproduced**: it ran through the steps without failing. Say how long.

### 5. Isolation runs (only after a reproduced baseline)

Change **one** switch per run, with the same steps and save, and
`-Label LARP_NAME=value`. Start with the switches for the part of the layer the
breadcrumb's op names (an indirect mesh draw: the mesh guard and skipping its
pipelines; a ray dispatch: the RT guard, then `LARP_RT=off`). Without an op, start
with the widest ones (`LARP_RT=off`, then the guards).
A switch that makes the signature go away points at the
part of the layer the bug is in; one that changes the signature (another op,
another hash) is a lead too. Two switches at once tell you nothing.

### 6. Write repro.md in the run folder

```markdown
# Issue #<n>: <title>
Build tested: <vodka build line>. PC: <gpu, driver>.
Report signature: <exit code, breadcrumb, hashes, or "exit code only: no DRED">
Reporter's switches: <LARP_* they had set>. Save: <attached / none>.

Candidate switches:
- LARP_NAME=value (file:line): what it turns off, its default, why it fits

| Run (label) | Switches changed | Result | Signature |
| --- | --- | --- | --- |
| baseline | none | reproduced / another failure / not reproduced / not run | 0x887A0006, command 49 (op 5) |
| LARP_RT=off | LARP_RT | ... | ... |

Points at: <switch and its file:line, or "not found">
Workaround for the reporter: <switches that avoid it, and what they cost>
Logs: <zip paths>
```

Post to the issue only when asked, with the zip attached and the table.

## Common mistakes

| Mistake | Instead |
| --- | --- |
| "There is no setting for that" or "it can't be turned off in the game" | `switches.sh <words>` first; answer with the switch |
| Suggesting F10 or launcher settings as the fix | Settings choose a code path; find the switch for that path |
| Changing several switches in one run | One per run, labelled |
| Calling a different crash a repro | Compare the signature, not just "it crashed" |
| Logs or saves under the repository | `%LOCALAPPDATA%\vodka-rdna-repro\` |
| Reusing the maintainer's data folder | `repro.ps1` gives each run its own; `-Save` copies the save in |
| A LARP_* already set in the shell leaking into the run | `repro.ps1` removes inherited ones and lists them in `run.txt` |
