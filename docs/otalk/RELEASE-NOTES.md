# otalk pilot notes, December 26, 2026

This is a draft for a separate Linux x86_64 pilot. It makes no change
to Olo releases, startup, default handlers or existing applications.
Extract the archive on an Olo computer and follow [Running the pilot](PILOT.md).

## What to try

- Open Hours, begin a note, and group the week by project. Change the
  grouping back with a setting. Undo the layer independently of your
  text edits. The published base and personal changes have separate
  histories.
- Open Billing in the same sample profile. Extend Monday by 15 minutes.
  Hours should show the new end time and the week should total 7 h 00.
  The invoice uses the underlying time entry. Its note stays in Hours.
- Search a long document in Research Notebook and add section counts
  during the search. Stop a query, undo the layer and reopen the document.
- Trace a visible control to its description, source and checks. Use a
  local editor or a versioned JSON client to propose a change. The client
  can attach a checked reply to a request. You decide when to apply it.
- Try an exported feature on a separate profile. Open the viewer, check
  the source and permissions, then compare the proposed change with
  your installed app. Keep access decisions local to the recipient.

## Before using real data

Keep a closed-profile backup. Ordinary windows can persist drafts and
unsaved text under the profile. Private mode hides inspection and recovery
data. A screenshot or recording can still show the window. An edit that
needs permissions must go through the protected confirmation window.
A source rollback cannot undo a record change or recall a message.

The pilot uses synthetic provider accounts for its examples. No mail
or calendar account needs connecting. The package contains no model,
background agent or dependencies on the checkout that supplied the
original language sources.

The live edit target of 100 ms is still open. On this pilot binary,
the 95th percentile was 168 ms for a new edit in one window and
185 ms until both windows showed it. Each run used 25 changes with
typing. Some frames also exceeded the 8.3 ms budget at 120 Hz. These
measurements used software rendering and a shared development machine.
No existing app has been selected for conversion.
