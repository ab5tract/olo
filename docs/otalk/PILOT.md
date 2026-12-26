# Running the otalk pilot

Use the `otalk` binary from a pilot bundle or build it with
`jato build -p olo-otalk`. Use `cargo build -p olo-otalk` on a computer
without Jato. In a source build the executable is `target/debug/otalk`,
or `$CARGO_TARGET_DIR/debug/otalk` when a separate target directory is set.

Olo’s regular release script takes executables whose names start with
`olo-`. The pilot has its own executable and data directory. Extract a
pilot archive into a directory of your choice. Enter the extracted
`otalk` directory and run `bin/otalk version` there. The archive includes
the source of each example under `share/olo/otalk/apps` and sample layers
under `share/olo/otalk/layers`. The host embeds the same source.
It does not start at login or change your default apps.

## Try Hours with sample entries

Choose a new directory. The following commands assume the pilot’s `bin`
directory is on your PATH and an Olo desktop is running.

```sh
profile="$HOME/.local/share/olo/otalk-demo"
otalk --profile "$profile" init atlas
otalk --profile "$profile" list
otalk --profile "$profile" open hours
```

`init` builds the sample in a temporary directory beside the named path
and refuses to replace an existing directory. Atlas has four time entries.
Rae has a different set of projects and entries. Blank has no shared
records. All three samples use noon on December 24, 2026 in Seattle.
The host grants the bundled examples access to the fictional data.
Use these profiles only for examples. Give personal records a separate
profile. The `large` sample adds 40,000 entries for performance tests.

Open Billing in the same profile to see the same time entries through
its Charge lens. Billing gets the project, start time and billable minutes.
It can ask Hours to open the matching entry. The note stays in Hours.
Notebook uses the native file panel. Planner and Availability can run
separately with `otalk provider-demo planner` and
`otalk provider-demo availability`. Those commands use disposable sources.

Run `otalk --profile "$profile" open hours --new-window` to open a second
window. Both windows take part in changes. Use the same display for both.
To opt into a Deskbar entry, run `otalk --profile "$profile" register hours`.
`unregister hours` removes that profile's entry. Neither command changes
the default file handler. Keep the binary in place while registered.

## Change grouping while a window stays open

Keep the Hours window open. Start typing a note. In another terminal,
use the same value of `profile` as above. Pick a new folder for `samples`.

```sh
otalk samples "$HOME/otalk-source"
layer="$HOME/otalk-source/layers/weekly-totals.otalk"
otalk --profile "$profile" preview hours "$layer"
otalk --profile "$profile" layer hours add "$layer"
otalk --profile "$profile" setting hours grouping '"Day"'
otalk --profile "$profile" rollback hours
```

The preview runs against sample inputs. Applying the layer adds a
grouping choice and two subtotals. Atlas has 3 h 30. Ferry has 3 h 15.
Changing the setting back to Day leaves the week total at 6 h 45.
The last command undoes that setting change. It does not undo the note.

You can edit `$profile/hours/layers/weekly-totals.otalk` directly.
`otalk --profile "$profile" watch hours` saves drafts and prints check
results after editor saves. Add `--apply` to request activation after
passing checks. Incomplete source stays on disk.

Use the fourth pilot build (r4) for direct editing. If you've used an
earlier pilot, stop the old watcher and close all pilot windows first.
Back up the whole profile directory. The `backup` command only exports
shared records. Reopen the windows and start the watcher with r4.

After the rollback, keep Hours open. In another terminal, set
`profile` to the same directory and run
`otalk --profile "$profile" open hours --private`. Return to the
terminal where you ran the rollback. With both windows open, run
`otalk --profile "$profile" setting hours grouping '"Day"'` again.
Thursday should show 2 h 00 in both windows. Run
`otalk --profile "$profile" setting hours grouping null` to restore
the layer's Project default. A private window omits the agent tree
and saved draft. Its contents remain visible in screen captures.

Builds before r2 could put an unwanted edit back on disk if you undid
a save while a window waited for you to finish a gesture. Starting
with r2, the host checks the files again before publishing and leaves those
files alone during recovery.

When your editor renames a completed layer into place, otalk can start
checking it immediately. For writes in place, the watcher gathers
changes for 25 ms. If the watcher reports that it cannot watch the
directory, check whether you can read that folder and whether the
system has run out of file watches. Restart the watcher after you fix
the problem. It checks the current files on startup.

If you save again while a check is running, the watcher reads the latest
files on its next pass. Several quick saves can lead to one check.

Keep the editor open if Hours rejects a change. The last working
version stays on screen. Fix the source and save again. Stop the
watcher with Ctrl+C when you're done. To remove a layer use
`layer hours remove weekly-totals`. Deleting its working file cannot
silently remove it from a running program.

## Ask an agent

Open Source in an ordinary app window. Use the behavior list to find
the rule for a control, its definition and its checks. In the source
window choose Change, then Ask for a Change. The host saves the request
in this profile. An agent you run separately can retrieve it with the
`requests` operation and attach a checked draft with `reply`. Use
Check for Reply to review it, compare the windows and apply the change
when you're ready. Defer keeps the request for later. No model account
or resident agent is required.

Run `otalk --profile "$profile" client`. Each line is a JSON request.
Use distinct request IDs and copy the revision from discovery into
`base` on changes. A retry with the same ID must repeat the whole request.

```json
{"version":1,"id":"see","op":"discover","app":"hours"}
{"version":1,"id":"why","op":"rule","app":"hours","rule":"hours.week"}
{"version":1,"id":"how","op":"definition","app":"hours","definition":"week"}
```

Use `otalk guide api` for the protocol schema. The batch response identifies
a draft even when the check fails. Use `repair` to amend it, `preview` to
compare it with the active revision, then `apply` to activate it or
`discard` to drop it. `undo` and `redo` refer to source revisions.
The editor cannot decide permission requests.

For an interactive comparison use `compare hours DRAFT` with the draft
ID from the client. This opens two sample windows on an Agent Screen.
Use `effects SCREEN` to read simulated writes, then `stop-preview SCREEN`
with the returned screen name. Run `migration hours DRAFT` to try schema
changes against a copy. These commands share the same `--profile`.

### Preview a selected record

Saved checks always start with fixtures. A separate command can copy
approved fields from a small selection into an isolated private window.
For example, save this selection as `selected.json` in the Atlas example.

```json
{"records":[{"kind":"Entry","ids":["thursday"],"fields":["project","start","end"]},{"kind":"Project","ids":["ferry"],"fields":[]}]}
```

Run `otalk --profile "$profile" preview-selected hours DRAFT selected.json`.
Check the field names and draft in the confirmation window. Cancel
leaves the selection untouched. This preview requires existing read
access, locally owned public kinds with matching schemas and direct
fields. It accepts dates, times, durations, flags and links between the
selected records. It assigns new IDs, substitutes example text and
rejects private or deleted rows. It excludes windows, lenses and apps
with dependencies. No writes or new grants leave the preview.

## Access and privacy

`otalk --profile "$profile" access billing` lists the operations and fields
requested by Billing. To review the first request for one hour, run
`otalk --profile "$profile" review billing 1 1h`. A protected window asks
you to confirm. Return, Escape and Cancel keep the current decision.
Other periods are `once`, `15m`, `day` and `always`. The last has no
time limit. Compatible edits to settings or layers can retain access.
Changing the published base, the affected layer or the caller can
require another review. Use `deny` or `revoke` to block the operation.
For a layer, append its ID. To review access on behalf of another app,
append the layer ID or `-`, then the caller’s app ID. Repeat both scope
arguments to revoke that decision. A new lens has its own protected
review through `review-mapping APP DRAFT`.

`open hours --private` omits the window's state and controls from the
agent API and session snapshots. It disables real file panels and
opening writes. **Screenshots, screen sharing and recordings can still
show the contents of a visible window.** Use a display you trust.
The trusted host, permissions
database and files belong to the local OS account. Keep other programs
running as that account in mind when choosing who can edit your profile.

## Sharing, repair and backups

Use `open-package` to pick a file in Olo or `open-package FILE` to
inspect one. Opening the viewer leaves the installed app alone.
For a command-line review use `send-preview FILE`. Compare the digest
before using `try-package FILE SHA256`. A successful trial prints an
open command for a separate profile. It uses synthetic inputs and takes
no grants from the sender. To consider a feature in the current app,
use `adopt-feature APP FILE SHA256`, review the preview and checks,
then use `apply-feature APP DRAFT BASE` with the returned IDs.

Use `export hours hours.pack` for the published base,
`export-layer hours weekly-totals totals.pack` for a layer and
`export-rule hours hours.week.totals totals.pack` for a rule with its
dependencies. Choose a new path for each export. Inspect source and assets
with `inspect` or `inspect-layer`. Read every included file for names, paths
and personal examples before sending. The automatic review cannot
recognize every private value. On another profile use `install` for a
base or `layer hours add` for a layer. Review updates with `update` for
a base or `layer hours adopt PATH '{}'` for a layer. Resolve reported
conflicts by key with `"take"`, `"skip"` or `{"merge":"replacement text"}`.

Use `compare-update FILE` to inspect a proposed release. You can pass
the same choices to both `compare-update` and `update`, for example
`'{"disable/short-dates":"take"}'` when the comparison reports that
specific conflict. To check dependencies before changing layers, run
`plan-layer hours '{"edit":"toggle","layer":"weekly-totals","enabled":false}'`.

For a direct transfer, each participant creates a public card with
`card NAME FILE`. Exchange the cards and check the fingerprints with
each other. On each side use `pair ALIAS FILE FINGERPRINT` with the
other person's card. Review `peers` and `offer FILE`. Agree on the
digest and a reachable IP address and port. The recipient starts
`receive ALIAS ADDRESS SHA256` and the sender runs
`send ALIAS ADDRESS FILE SHA256`. Each uses their local alias for
the other participant. Progress goes to standard error. A retry of
the same transfer returns the existing receipt. Check `inbox` and
`received SHA256` before opening anything. `forget ALIAS` removes the
pairing. Receipt leaves installation and permissions up to the recipient.

Without `--profile`, otalk uses `$XDG_DATA_HOME/olo/otalk`, normally
`~/.local/share/olo/otalk`. Back up the profile with all windows closed.
Keep the app directories, source objects, revisions, drafts, settings,
personal layers and the records database under `.records`. The `.run`
directory contains temporary locks and sockets. Include any SQLite
journals with the databases in a private backup. Never transfer
`.records/access.sqlite3` or its journals to give another installation
permissions. Use the public record export when sharing data.

`records` describes installed record kinds. `backup FILE` exports shared
records with IDs. This export omits private values, grants and history.
In a separate profile, install the compatible app, use `probe APP` to
bind its schema and then run `restore FILE`. Review access separately.
`undo-record SEQUENCE` asks the store to reverse a record change.
Review conflicts before retrying. A code rollback never restores deleted
records or reverses an outside operation.

If a change prevents startup, close the app and use `open hours --safe`
to start its published base without personal layers or startup writes.
`diagnose hours`
checks compilation and reports revision IDs without printing private
window text. Inspect `history hours` and use `rollback hours REVISION`
to propose an earlier revision. Use `repair hours` to rebuild a revision
from available source. If the base is damaged, `repair hours FILE`
requires the original matching package. Run `probe hours` after repair.

An interrupted launch can leave an action in `unfinished.action`.
Check its result before another launch. A submitted action may already
have changed data or reached another app. A missing submission
confirmation leaves that outcome uncertain. After checking, close all
windows of this app and use the exact `acknowledge-start APP SERIAL`
arguments from `after_checking`. This clears the receipt. It cannot
undo the action.

`disable APP` stops new launches. `plan-removal APP` lists dependants
and exports. `remove APP` unregisters the app and keeps its source
history and data. Reinstall the same package to recover them.

## Recovery limits

On close and session replacement, the host writes an authorized window
draft into the profile. If the profile is full, a normal session
handoff can still carry the current text. If both paths fail, the next
launch can recover only the last complete draft. A draft is separate
from a saved time entry or document.

Before showing its first secret field, a normal window clears its earlier
draft and the list of controls kept for inspection. If Olo can’t
clear those files, it leaves the field closed. Close the window and
check that you can write to the app’s `window-drafts` and `windows`
folders in your profile before reopening the app. If you used
`--safe`, check the `safe-windows` folder instead.

After a window displays a secret field, it stays protected until you
close it, even if the field disappears. It leaves no recovery copy.
Finish the work in that window and close it before applying an update.
If it loses access, reopen explicitly so the host cannot accidentally
repeat an opening action.

For app-to-app reads a view can observe 32 results, and a supplier
can maintain 64 watches in total. An unavailable answer can mean the
supplier is closed, permission is missing or the watch limit is full.
Opening the supplier again can restore the view. The host never retries
an uncertain command on your behalf.
