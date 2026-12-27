# The otalk experiment

[Pilot guide](PILOT.md) · [Source and license](ORIGIN.md)

In an Olo checkout, see the [checklist](../OTALK-TODO.md),
[slides](../otalk.html), [verification runs](EVIDENCE.md),
[measurements](MEASUREMENTS.md) and [pilot decision](DECISION.md).
The standalone archive includes the pilot guide and origin notes.
Links to source files and developer tools refer to the checkout.

The [layout guide](../../crates/otalk-lang/src/guide/layout.md) covers
the native controls. The [interface references](../../vendor/classic-mac/README.md)
explain the group spacing and label alignment.

## First acceptance run

Use a disposable profile. Open the week beginning 21 December 2026 in
Hours. The four entries in [the fixture](../OTALK-TODO.md#a-scope-and-contracts)
total 6 h 45. Select Thursday and begin a note. Ask for “Group this week by
project and show me the totals.” While the preview runs, add “pier 3” to
the note. The new assertion about the Atlas subtotal must fail on the
original view and pass on the revised one.

After applying the layer, expect Atlas 3 h 30 and Ferry 3 h 15. The total
must remain 6 h 45. Check the note, selection, scroll and text undo.
Change the grouping directly. Undo the layer, leaving the note alone.
Apply again, close, reopen and skip a base release. Check that the
personal rule and the new release’s time calculation both take effect.

## Process boundaries

The names below describe the target implementation. The checklist records
which behaviors have been exercised.

```text
Person or agent ── edit request ──> draft and checks ──> isolated copy
                                           │
                                 checked revision
                                           │
                        per-profile package registry
                           │                    │
                  Hours process          Billing process
                  ├─ window 1             └─ window 1
                  └─ window 2                    │
                           └───── grants ────────┘
                                     │
                        data service for the profile
                        ├─ versioned local records
                        └─ explicitly connected providers
```

A native window owns its controls. Its looper takes one message at a time.
A worker owns the interpreter. It handles events, calls the data service,
produces a view description and sends the changes to that window. The
looper never waits for a check, compilation, store operation or provider.
The display keeps the last good frame. [Olo’s kit](../OLO-BOOK.md#views)
retains compatible controls and draws the changed parts.

[BeOS scripting suites](../../vendor/bebook/TheApplicationKit_Scripting.md)
describe the messages an object understands. The otalk equivalent also
needs a rule ID, a source location and the active revision. An accessibility
node number can change with the next frame. Save a definition ID when an
edit needs a durable target.

A [live query](../../vendor/bebook/BQuery_Overview.md#live-queries) starts
with rows and then reports changes. The first batch needs a sequence
number so a subscriber can detect a gap during the handoff. Only the
data owner commits shared edits. A preview has its own changes over a
snapshot and records outside effects without sending them.

## What can change independently

| Boundary | Identity and compatibility check | Recovery |
| --- | --- | --- |
| Shipped app | Package ID, publisher, version and host range | Open the last working version |
| Personal source | Layer ID, required layers, base range and definition ID | Save the draft and disable the conflicting edit |
| Running window | Compiled revision, window ID and typed state keys | Preserve compatible controls and reject a lossy switch |
| Agent request | Protocol version, request ID and expected revision | Report a conflict and recheck against current source |
| Data | Provider, kind, record ID and version | Merge independent edits or show the conflict |
| External action | Operation ID, initiating request and delivery outcome | Report what happened before offering another attempt |

A change to the grouping rule goes through activation history. A change
to an entry goes through record history. Changing a setting rechecks
affected rules. An outside action may be impossible to reverse. Undoing
the code that initiated it never repeats that action.

The experiment runs separately from existing Olo applications. It must
leave normal startup, default handlers and the person’s data alone.

## Developer commands

[Run the pilot](PILOT.md) for examples of the command line and editing API.

- `/usr/bin/python3 tools/dev/otalk --build --story --reload` starts a private headless desktop, exercises the Hours change, collects window trees, reviews and pictures and ends that desktop. The command prints the directory containing the evidence.
- `/usr/bin/python3 -IB tools/dev/otalk --controls --reload` reads the saved correction check, repeats it through native fields and compares the data service's records before and after a fresh suite.
- `/usr/bin/python3 -IB tools/dev/otalk-upgrade` checks cold, running and skipped versions, including a pending preview.
- `/usr/bin/python3 -IB tools/dev/otalk-embedded --stale-review` runs the embedded terminal, live preview and approval checks with five local stand-ins. Add `--pictures --fractional` for every theme and scale. Use `--rex-client PATH` separately to test handing the selected tab to Olo Rex Client.
- `/usr/bin/python3 -IB tools/dev/otalk-faults` runs disposable interruption tests. It needs Linux user and mount namespaces and local loopback. An overshoot of the intended write is inconclusive and stops the run.
- `/usr/bin/python3 -IB tools/dev/otalk-faults --case editor` saves and reverts a layer while the watcher waits to publish it. It checks the file, the active revision, the next save and all six records.
- `/usr/bin/python3 -IB tools/dev/otalk-cost --windows 2 --typing --watch` times editor saves on a private release desktop. It checks the typed note in the focused window and the project order, subtotals and calculation in both windows. Add `--profiles 25 --edits 1` to measure first edits across 25 new profiles.
- `/usr/bin/python3 tools/dev/otalk billing` and `/usr/bin/python3 tools/dev/otalk notebook` use the same visual checks. Use `--sample blank` for the empty profiles.
- `/usr/bin/python3 tools/dev/ui-lint --dev --tiles --all-themes otalk` checks the pilot windows at the standard tile sizes.
- `/usr/bin/python3 tools/dev/otalk-pilot` checks the manifests, dependency paths, release inputs and embedded example files. Add `--binary PATH` to check all thirteen packages in an empty home. The pre-push hook runs this check on the release binary from the commit it tests.
- `/usr/bin/python3 -IB tools/dev/otalk-game --tiles --menus --scenes` plays Sam on a private desktop with a test speaker. It switches to DeskCalc with Super+Tab, adds Kite Hollow, checks jump height and visits the dedication. A test edit adds shortcuts to the animals, pizza, water and flagpole in the disposable profile. Build the matching Palette beside app_server for the menu check.
- `/usr/bin/python3 -IB tools/dev/otalk-layouts --matrix --tiles --small --all-sizes` resizes running apps, checks the controls and saves pictures. Add `--language de` for the German Hours and Billing layouts. Use `tools/dev/otalk-embedded --desktop-menus` with the same build of Deskbar and Command Palette to check the title tab, both Deskbar menus and search.
- `/usr/bin/python3 tools/dev/otalk-pilot --archive /var/tmp/otalk-pilot.tar.gz` tests a release binary and writes a separate archive. The host supplies the app source. The archive stays local.

For the game, run `otalk guide games`. Build `olo-activity` and `olo-screenshot` alongside the host. Pass `--desktop-dir target/release` to `tools/dev/otalk-pilot --archive PATH` to include both helpers. If you set `CARGO_TARGET_DIR`, use its `release` directory instead.

Use `jato dev build -p olo-otalk` and `jato dev test -p otalk-kit`
while editing. For the headless scripts, use `jato cargo build -p olo-otalk`
to put the binary in the project's target directory. Run
`jato cargo test -p olo-otalk -p otalk-kit -p otalk-examples` to check
the examples and controls afresh. Use `cargo fmt -p olo-otalk -- --check`,
`jato dev check -p olo-otalk --all-targets` and
`jato dev clippy -p olo-otalk --all-targets --no-deps -- -D warnings`.
Add each affected package with `-p`. On a machine without Jato, use
`cargo build`, `cargo test`, `cargo fmt`, `cargo check` and `cargo clippy`.
Run `/usr/bin/python3 -IB tools/tests/test_otalk.py` for the Python
scripts and package selection.
