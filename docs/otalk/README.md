# The otalk experiment

[Implementation checklist](../OTALK-TODO.md) · [Slides](../otalk.html) · [Source and license](ORIGIN.md)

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
