# Edit an otalk app

The editing protocol and host API are both at version 1. Run
`otalk --profile /absolute/path client` with an experimental profile you
control. Send one JSON object per line. The reply includes the request
`id`, `ok`, the active `revision` and either a `result` or an `error`.
`otalk guide api` prints the request, response and progress event schemas.
An unsupported version returns `unsupported_version` and the host's version.

## Build a native window

Run `otalk guide layout` before creating a screen or changing its arrangement.
Use `Panel` for a utility and `Workspace` for a list with its details or
a document with its inspector. Use `DataTable` for in-memory records
that need sorting, filtering and selection. Put a field, explanation
and validation inside one `Labeled` group. Give inputs stable IDs.
Let the host decide when to stack a form, fold tabs or switch panes.
For the full catalog run `otalk guide views`. The `complete` request
returns argument types and the allowed `choices` for enum arguments.

A preview of `Rows` contains one slice of the list. Use `press` steps
to reach the list with Tab. End moves the cursor to the last available
item, even outside that slice. Space activates it.

For games, run `otalk guide games`. It includes a playable example
and a checked layer for Sam with a new course and a different jump.

## Trace a feature

Send `discover` without an app to list installed apps and their public
kinds and offers. Give it an app ID to list source files, rules, checks,
settings and layer history. Use `locate` with a control ID and optional
numbered window to find its source. Without a window, the client looks
in an empty preview. Use `rule` for the shortest example, `definition`
for the published and effective source, and `complete` for an API prefix.
Use `read` to get the file you can edit. A layer can shift later positions
in an app module. For source positions, send `read_effective` with the
current `base` and `at.file` as `path`. App modules and `spec.md` include
the enabled layers' edits. A path under `layers/` gives the original layer file.
UTF-8 byte offsets start at zero. Line and column numbers start at one.

If a control appears only after a preview step, `locate` may miss it.
Find the control in the active app’s preview tree. For each ID in its
`rules`, the `discover` reply lists source ranges in `result.implementations`.

If a diagnostic's `at.revision` matches the draft ID, include that ID
as `draft` in `read_effective`. Keep the active revision in `base`.
You can read the composed module even if it fails to compile.

For code in the active app, send `inspect_source` with the same `base` and
`path`. Pass `at.start.byte` as `byte`. The reply gives the expression's
`type`, its `definition` and any `definition.references`. Add a `prefix`
to narrow `completions` to the names in scope. Local IDs last one revision.

Start with a new counter in a disposable profile. The template includes
a view, an action, two checks, a spec, English labels and an empty fixture.
Use the returned `result.id` for `$app`. Each copy gets its own ID.

```jsonl
{"version":1,"id":"make","op":"create","name":"Tally","publisher":"local"}
{"version":1,"id":"find","op":"discover","app":"$app"}
{"version":1,"id":"example","op":"rule","app":"$app","rule":"countUp"}
{"version":1,"id":"source","op":"definition","app":"$app","definition":"increment"}
```

## Write the rules

Start `spec.md` with `# App name` and a sentence about the app's purpose.
Choose the sections you need and keep them in this order.

1. `## What you see`
2. `## How it works`
3. `## How it plays`
4. `## Controls`
5. `## Sound`

For a topic of your own, put a group such as `### Printing` under a
section such as `## How it works`. Each bullet ends with a unique ID.
Keep that ID when rewording the rule. Use the same ID in `for line`
and `check`. Run `otalk guide settings` for an example with an editable
value.

If an older app uses `## Printing`, you can still open it. Use `read`
to get `spec.md` and replace that heading with `## How it works`
followed by `### Printing` on the next line. If you already have that
section, move the group and its bullets there. Include the correction
in the same `batch` as your other changes.

## Add a layer

Keep the most recent active `revision` as `$base`. Every write to an
installed app needs that revision and a fresh request ID. If a reply
gets lost, retry the same request with the same ID. The client returns
the saved response or recovers the committed revision. A
`committed_conflict` means the write succeeded and someone changed
the app again. An `interrupted` reply means the client could not
confirm the result. Check the current revision and history before
sending a new write. After a `conflict`, read the new source before
making another draft.

The `base` in a layer header gives the range of app versions the layer
supports. Send `discover` with the app ID. Its `result.manifest.version`
is the installed app version. Its `result.version` is the client protocol
version. For a layer tested only with version 2 of the app, use
`"base":[2,2]` in the header. Keep the active revision in the request’s
`base`.

This layer adds a hint at the counter's `buttons` anchor. Its new example
must fail at the stated assertion on the old app and pass on the new
one. Without `expect`, the same examples must pass on both versions.
The layer includes the following text.

```otalk
// @layer {"id":"hint","name":"Hint","app":"$app","origin":"local","version":1,"host":[1,1],"base":[1,1]}
// @after buttons
Text("Each press adds one.", id: "counter-hint") for line countHint
// @spec
- Show a hint below the button. {countHint}
// @checks
check countHint "Read the hint" {
    expect screen.has("Each press adds one.")
}
```

Encode the layer as a JSON string in place of `"$layer"`. Read
`result.valid`, the diagnostics and the changes in `result.summary`
before applying. A successful request with `valid: false` has saved
the draft for repair. Use `result.draft` for `$draft`.

```jsonl
{"version":1,"id":"edit","op":"batch","app":"$app","base":"$base","edits":[{"edit":"write","path":"layers/hint.otalk","text":"$layer"}],"expect":[{"rule":"countHint","name":"Read the hint","assertion":"screen.has(\"Each press adds one.\")"}]}
{"version":1,"id":"try","op":"preview","app":"$app","base":"$base","draft":"$draft","steps":[],"draft_steps":[{"op":"expect","key":"counter-hint","text":"Each press adds one."}]}
{"version":1,"id":"keep","op":"apply","app":"$app","base":"$base","draft":"$draft"}
```

The preview runs `steps` on the active app and the draft. To try a new
control, put its steps in `draft_steps`. They run on the draft after
the shared steps. Here the draft alone has the `counter-hint` label.
Both lists together can contain up to 1024 steps.

For a `DatePicker`, use an ISO date in a preview step such as
`{"op":"fill","key":"day","text":"2028-02-29"}`. Try an invalid
date too. For `2028-02-30`, the preview keeps the typed date in the
field’s `props.reading` and sets `props.value` to `null`. If the date is
required, check that the Save button’s `props.disabled` is `true`.

The preview shows both view trees at the same size. The `effects` lists
include proposed record edits and file saves. They omit changes to
`keep` values. To check a new Fieldbook outing, reopen it in a later
step of the same preview. A separate preview starts over.

Code changes cannot grant access. If a change needs more access, the
person who owns the profile must review it. A passing assertion says
nothing about the appearance of the window. Review that separately on
an isolated Olo screen.

In the Shifts example from `otalk guide layout`, use the matrix’s literal
ID with `locate` to find its source in `app.otalk`. Use a cell ID with
`click` and `expect` to check Jo’s Monday box in a preview.

    {"version":1,"id":"locate-shifts","op":"locate","app":"$app","control":"shifts"}
    {"version":1,"id":"monday","op":"preview","app":"$app","base":"$base","steps":[{"op":"click","key":"shifts/cell/jo/mon"},{"op":"expect","key":"shifts/cell/jo/mon","text":"true"}]}

Each `ToggleMatrix` in a preview has all its cells in `props.values`.
After `cell/`, give the row key and then the column key. Without keys,
use `@0` for the first entry. Escape `%`, `/` and `@` in a supplied key
as `%25`, `%2F` and `%40`. Keep the full ID within 2,048 UTF-8 bytes.
Use `"true"` as the expected text for a checked cell. In a saved
check, `screen.checked("Monday")` tests whether `current` highlights
the Monday column.

Include multiple edits in one batch. A `replace` needs one exact match.
Use `setting` with a legal value or `null` for the default. To remove a
change, use `undo` with the current revision or disable the layer with
a `toggle` edit. `redo` follows an undo. Neither action rewinds records.

Use `plan_layer` with the active `base` and one `edit` to preview a
`toggle`, `remove`, `reorder`, `rename` or `duplicate`. For example,
`"edit":{"edit":"toggle","layer":"hint","enabled":false}` asks what
would happen if you disabled Hint. The reply lists dependent layers,
conflicts, changes to access and the order before and after the edit.
It creates no draft. To check the change, send the same edit in a
`batch` and inspect `summary.layers_plan`. A duplicate starts disabled.

## Answer a local request

Send `requests` with the app ID to read pending changes someone requested
in the editor. Prepare a draft with `batch` and check the result. Send
`reply` with the app ID, current `base`, request ID in `request` and the
checked draft ID in `draft`. The reply stays in this profile. The person
who requested the change can review and apply that exact draft later.

## Create a kind or match one

Run `otalk guide data` for checked examples of a kind, an offer and a
lens. For a new kind, declare its fields and any `must` rules in source.
Declare each operation with `needs` and a reason. Include an `access`
edit for the manifest. To use another app's offer, add a `dependency`
edit with its package ID and minimum version. Use the language name
from the discovered schema in source, as in `needs Hours.openEntry`.

Before mapping unfamiliar records, inspect their types and units.
Billing reads `Entry` through a `Charge` lens. It maps `project` to
`job`, derives minutes from the start and end, writes a duration change
to the end time and hides the note. Try a synthetic record whose
duration is known. Check the original end time after each edit.

When you edit an offer, read `summary.offer_changes` and
`summary.affected_apps` in the batch result. If another app relies on
the old signature, publish a second offer or update the caller first.

Use `discover` to compare `schema.kinds`, `imported_schemas` and
`provider_schemas`. Each provider lists field types, their meaning
and which fields it can change. This list includes no records.
The host still checks grants for each read and write.

For example, suppose Jobs declares `kind Job { label: Text }` and
depends on Hours. It could display each Project's name as a job label.
Supply one lens in `propose_mapping`.

```json
{"version":1,"id":"mapping","op":"propose_mapping","app":"jobs","base":"$base","lens":"lens Job from Project { label = name }"}
```

The reply gives the new module's path in `result.mapping.path`. Preview
it with synthetic examples. The proposal cannot change permissions or
other modules. The person who owns the profile can inspect and accept the proposal
with `otalk --profile "$profile" review-mapping jobs "$draft"`.
To revise a proposal, send another `propose_mapping` request. To keep
the two kinds separate, discard the draft.

## Repair a check

In the `batch` or `repair` reply, compare `result.before.evidence` for
the previous revision with `result.report.evidence` for the draft.
To see the check itself, send `read` with the draft ID and a path
such as `checks.otalk`. The reply gives the source in `result.text`.

If a new check starts by filling a field you added, the previous
revision cannot find it. The check stops before its first assertion.
For example, put `expect screen.has("Day")` before
`fill("Day", with: "2028-02-29")`. Include that assertion in the
`expect` list for `batch` or `repair`, with the check’s rule and name.

    {"rule":"duty.day","name":"Show the saved date and count","assertion":"screen.has(\"Day\")"}

For a field that should exist on both revisions, check the fixture
and target. Send `repair` with the draft ID, active base and corrected edits.
If a layer name or order was rejected, send a corrected `rename` for the
same layer or a corrected `reorder`. The correction replaces that action
in the batch. List the layers present at that point in the edits.
The reply names a new draft. Use `discard` to remove a saved draft.

While an earlier edit blocks a layer, `read` shows its raw text. A
pending rename can change that text when the earlier edit is fixed.
If a `replace` then fails, the diagnostic names the file and the saved
operation. Read the file again and send a corrected `replace` or `write`
for that path in `repair`.

If another editor saves the same draft, `read` returns the latest text.
`preview` and `repair` report a conflict if the recorded edits would
produce different source. `discard` keeps the other editor’s save, even
if it restores the original text. Start a new `batch` with the changes
you want to keep.

Use `check` with a list of `rules` to force a fresh run on the active app.
Send `report` with a `rule`, a short `note`, the current `base` and a
`kind` of `visual` or `observation` to record a problem. The rule reply
keeps these reports separate from the last automated replay. If an
imported app or provider schema changes, `replay` returns `null` until
the rule runs again. Your reports stay with the original revision.

Send `progress` or `cancel` with the same app and the running request's ID
in `request`. Use a separate ID for the progress or cancellation request.
Rust clients can subscribe to progress with `Client::subscribe()`.
