# Pilot decision, December 26, 2026

**Continue the opt-in experiment.** Keep Hours, Billing and Research
Notebook under the experimental host. Leave all existing Olo apps and
file associations in place. The results justify another pilot. They do
not establish that someone would choose a replacement for a daily app.

## Evidence for the decision

| Question | What we observed | What remains |
| --- | --- | --- |
| Can someone keep working during an edit? | The [Hours run](EVIDENCE.md#h-i-and-j-live-changes) preserved a selected entry and an unsaved note across two windows. The [Notebook run](EVIDENCE.md#p-research-notebook) kept selection, scrolling and undo through a running search. | Try real documents and input methods with volunteers. Include at least one failed edit. |
| Can an agent work from the installed material? | Two agents created programs, repaired failed checks and reopened them from separate profiles. An independently written grouping rule produced 3 h 30 for Atlas and 3 h 15 for Ferry with no new grants. | Both agents knew parts of the implementation. Check the guide with a new author and measure the time spent finding the right definition. |
| Does it feel immediate? | In the [pilot run](MEASUREMENTS.md#pilot-binary), the p95 was 177 ms for one window and 154 ms for two. A repeat took 205 ms and 243 ms. At rest there were no repeating frames or CPU ticks after the caret settled. | The proposed 100 ms target is unmet. Measure publication writes and worker startup on a quiet machine with the desktop's usual renderer. Keep the same durability and validation checks. |
| Can two apps edit the same records safely? | Billing changed Monday's end time. Selective undo kept a newer note. Denied note fields stayed out of the projected results, including a renamed field. | Ask people to predict the fields an edit affects and which app can see them before confirming access. Check whether the prompt explains the consequences. |
| Can people leave the pilot? | Separate profiles reopened a portable document, six exported records and a package without xattrs. Disabling or removing a registration preserved the records. | A records export omits private settings, drafts, history and grants. Test whether someone can find the right backup without help. |
| What happens on failure? | The [recovery suite](EVIDENCE.md#recovery-boundaries) retained complete source and rows through disk exhaustion and interruptions. An ambiguous startup action blocks automatic repetition. | Screen capture still shows visible private content. Approval boundaries need an independent design review before wider distribution. |
| What costs maintenance? | A single checked definition can change live behavior. The host also owns worker compatibility, cancellation, migrations, access, package history and recovery. | Track bugs by component and the number of Rust patches required by each new task. Revisit this choice if another app needs a special path through the host. |

## What belongs where

- The [Hours package](../../data/otalk/apps/hours) owns the week boundary,
  grouping, edit form and checks. The [Billing package](../../data/otalk/apps/billing)
  owns its invoice rules, charge projection and inverse. Project totals
  and the correction that changes an end time need no special Rust command.
- The [Notebook package](../../data/otalk/apps/notebook) owns the page
  format, tabs, search task, incremental paragraph reuse and section
  counts. Native editors own text input, shaping, selection and undo.
  Keep bulk decoding, file handles and any future production full-text
  index in a Rust engine behind a cancellable interface.
- The host knows the sample names in its fixture setup, the synthetic
  clock and grants, and the local Planner and Availability demos.
  [Example code](../../crates/otalk-examples/src/lib.rs) also generates
  two historical Hours versions for tests. These are the right places
  to look when adding another fixture. Ordinary package startup needs
  none of those app names.
- Date, number and plural formatting, virtualized tables, keyboard moves,
  document positions and menu handling belong in reusable kit code.
  Computed captions still require careful binding to the producing
  expression. A typed, translatable message in the language would let
  authors express that intent directly and avoid matching compiled
  date helpers. Preserve the distinction between a calendar label and
  a project called “Monday”.
- Keep credentials, scoped operations, transfer receipts, SQLite,
  task and calendar file handling, and uncertain mail delivery in Rust.
  The stand-ins establish protocol behavior locally. They do not grant
  an experimental program access to anyone's accounts.

## Volunteer run still needed

Obtain explicit opt-in before collecting any account data, text,
pictures or telemetry. Start with an empty profile. The participant can
decline logging, use sample entries or quit at any point. Do not include
a personal document or email in the report.

1. Ask someone to track one real work session and correct it in Billing.
   Record how they verified the time, what they expected to share and
   whether they could undo only the correction.
2. Give a different person the grouping request and installed guide.
   Have them write a personal layer, save an invalid edit, repair it,
   reopen the app and remove the layer without help from a running agent.
   Compare the same checks and permission list to the agent run.
3. Ask them to export one feature and try a later update with a conflict.
   Record whether they could tell what would change before applying it.
4. Let them return to their usual software at any time. With consent,
   record the task, trigger, time, lost or repeated steps, and the
   outcome of restoring the backup. Remove identifying content.
5. Review the results and unresolved design questions with the owner.
   A successor needs a separate decision naming that application and
   its compatibility requirements. Until then section T2 stays deferred.
