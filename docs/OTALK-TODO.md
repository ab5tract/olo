# Building otalk in Olo

[Vision and architecture deck](otalk.html) · Implementation checklist · All work is open

Build new native Olo apps whose shipped behavior a person or an agent can change while the app is running. Start with **Hours**. While someone types a note, an agent adds weekly totals by project. The note, caret, entries and undo history survive applying and removing the change. The person can keep the feature, update Hours and send the feature to someone else.

Existing Olo apps stay on their current path. The experiment has its own app IDs, processes, packages and data. Converting existing apps is a later decision for each app.

**Ply3 is a one-time source of code.** Copy the selected source and tests into this repository, then develop them here as Olo code. Ply3 has its own active development. Leave its checkout and agents alone. This is the implementation decision for slide 6 of the deck.

## How to use this list

Each letter identifies a work area. Each numbered checkbox names a deliverable, with steps underneath. Check off a deliverable when its steps pass. Record the test, result and relevant revision beside each acceptance check. Carry the same Hours example through the build. Build related changes together and run the applicable checks in R for each bundle.

The table gives the dependency order. A row describes work that can start once its inputs exist. It does not require a separate release. Names for new crates, paths and API calls below are proposals.

| Work area | Needs | Result |
| --- | --- | --- |
| [A. Scope and contracts](#a-scope-and-contracts) | None | A reproducible example and explicit boundaries |
| [B. Independent source copy](#b-independent-source-copy) | A | Olo owns everything it takes from Ply3 |
| [C. Packages and identity](#c-packages-and-identity) | A | Installable source, stable names and isolated paths |
| [D. Language and compiler](#d-language-and-compiler) | B, C | Checked bytecode and a map from rules to code |
| [E. Execution and permissions](#e-execution-and-permissions) | D | A bounded runtime with a trusted Rust host |
| [F. Native Olo views](#f-native-olo-views) | E | Real kit controls, input and accessible commands |
| [G. Local records](#g-local-records) | D, E | A versioned store, snapshots and live queries |
| [H. Personal layers](#h-personal-layers) | C, D | A deterministic, reversible change over a shipped app |
| [I. Checks and previews](#i-checks-and-previews) | F, G, H | A candidate that can be tried away from the live app |
| [J. Live activation](#j-live-activation) | I | A checked revision switches in without losing work |
| [K. Authoring and agents](#k-authoring-and-agents) | J | The same edit works from source, a window and Armada |
| [L. Hours](#l-hours) | K | The first complete app and live-edit acceptance run |
| [M. Lenses and app offers](#m-lenses-and-app-offers) | G, I | Different schemas and app operations work together |
| [N. Billing](#n-billing) | L, M | Two apps use one log and can undo changes selectively |
| [O. Sharing and updates](#o-sharing-and-updates) | N | A second person installs a layer on their own data |
| [P. Research notebook](#p-research-notebook) | L | A demanding editor tests the host and tools |
| [Q. Native data providers](#q-native-data-providers) | M, N | Optional bridges to existing formats and services |
| [R. Verification](#r-verification) | Start with A | Evidence for every completed bundle and the whole pilot |
| [S. Delivery and recovery](#s-delivery-and-recovery) | L through P, R and any included Q providers | A tested opt-in distribution with an exit path |
| [T. Expansion decision](#t-expansion-decision) | S | A decision on successors to existing apps |

Work through A to L for the first live demonstration, with R running alongside. M through O test whether another app and another person can use the change. P tests a large document under active editing. Q checks interoperability with existing Olo data.

## A. Scope and contracts

- [ ] **A1. Define the first live edit.**
  - [ ] Write the Hours story as a runnable scenario with an initial state, actions and observable outcomes. Use the example week below.
  - [ ] Make the shipped weekly view editable in otalk. The agent must be able to change an existing rule as well as add one.
  - [ ] Include direct source editing, asking an agent, adjusting an exposed setting and reverting the result. The app must work with the agent offline.
  - [ ] Keep the existing Olo desktop, agents service and Rust applications independent of the experiment. Exclude any automatic conversion of installed apps or personal data.

| Day | Project | Start | End | Duration |
| --- | --- | --- | --- | --- |
| Monday | Atlas | 09:00 | 11:00 | 2 h |
| Tuesday | Ferry | 09:00 | 10:15 | 1 h 15 |
| Wednesday | Atlas | 09:00 | 10:30 | 1 h 30 |
| Thursday | Ferry | 09:00 | 11:00 | 2 h |
| **Week** | **Atlas 3 h 30, Ferry 3 h 15** | | | **6 h 45** |

- [ ] **A2. Record the component boundaries.**
  - [ ] Read the [Olo Book](OLO-BOOK.md), [Hacking guide](HACKING.md), [BeOS scripting suites](../vendor/bebook/TheApplicationKit_Scripting.md) and [live queries](../vendor/bebook/BQuery_Overview.md). Map the proposed behavior to existing kit facilities.
  - [ ] Draw the process and message paths for two windows in Hours, Billing in a second process, the data service, an agent and an isolated preview.
  - [ ] Assign one owner for each resource. Rust owns rendering, native handles, authorization, scheduling and storage integrity. App source owns workflows, commands, layout and business rules.
  - [ ] Specify which operations can run synchronously. Keep disk, compiler work, provider calls, migrations and checks off the window looper.
  - [ ] Define the app API, provider API, revision format, agent protocol and package format as separately versioned contracts. Document compatibility and unsupported-version replies.
  - [ ] Distinguish a code change, a setting change, a record edit and an external action in the event model. Give each an origin and a clear undo policy.

- [ ] **A3. Prepare a repeatable development environment.**
  - [ ] Reserve independent IDs for Hours, Billing and the notebook. Plan a fresh experimental profile that can be discarded without touching regular Olo settings.
  - [ ] Add a fixture builder with a fixed week, time zone, entry IDs, blank profile and a second profile for Rae. Keep the two profiles separate.
  - [ ] Add one command for preparing the profile, starting the host, opening a package and collecting diagnostics in a headless Olo session.
  - [ ] Set up reproducible clocks, a seeded random source, simulated contacts and provider stand-ins. Never use the person's accounts or working documents in tests.
  - [ ] Capture an initial acceptance script for the Hours story. Give each later demo an expected result before implementing its feature.

## B. Independent source copy

- [ ] **B1. Freeze one read-only snapshot.**
  - [ ] Use `/home/ben/src/ply3` only to read Git objects during this import. The candidate at planning time was `44f113d2d5f41a76bd4e0f88e95b8c889780f796`. Record the exact commit selected before extracting anything.
  - [ ] List the selected paths in that commit. Export them with `git archive` at the full commit ID into a private directory under `/var/tmp`. Read the source only from that snapshot.
  - [ ] Ignore uncommitted files and later branch movements. Do not switch branches, stage, stash, clean, generate files, build or run tests in Ply3. Do not ask its agents to pause or maintain compatibility.
  - [ ] Record the source commit, source paths, destination paths, notices and intentional omissions in an Olo provenance file. Retain the applicable MIT copyright and permission notice with the copied code.
  - [ ] Check the origin of any included fixture or asset separately. Leave all user data, recordings, account settings, built binaries, downloaded engines and unrelated artwork out of the copy.

- [ ] **B2. Select the code at module level.**
  - [ ] Trace the imports of each candidate in the table. List the types, tables, generated inputs, examples and tests needed for the behavior we want.
  - [ ] Mark each module for copying, replacement by an existing Olo facility or omission. Where one module mixes these roles, identify the specific functions to keep.
  - [ ] Copy the selected code and tests together. Replace any test that relies on a complete Ply desktop with an Olo fixture for the same observable behavior.

| Source inside the frozen snapshot | Candidate Olo home | Copy and adapt here |
| --- | --- | --- |
| `crates/ply-lang/src` | `crates/otalk-lang` | Lexer, parser, syntax trees, types, checker, intermediate form, emitter, diagnostics, dependency analysis, lens grammar and guide generation |
| `crates/ply-spec/src` | `crates/otalk-spec` | Stable line IDs, editable values, comparisons and three-way conflict handling |
| `crates/ply-run/src` | `crates/otalk-runtime` | Interpreter, values, resource accounting, state transfer, deterministic clock and task machinery |
| `crates/ply-store/src` | `crates/otalk-store` and `crates/otalk-data` | Versioned rows, copies, migrations, validation, permissions, selective undo, lens execution and source tracking |
| `crates/ply-run/src/lab.rs`, `crates/ply3/src/copy.rs` | `crates/otalk-check` | Replay and preview logic adapted to kit windows and simulated providers |
| `crates/ply-agent/src` | `crates/otalk-tools` | Batching, check handling, matching, patches and conflict previews behind a model-independent interface |
| `crates/ply3/src/own.rs`, `quarrels.rs` and `proving.rs` | Olo package, event and check modules | Selected update, cause tracking and check invalidation logic |
| `crates/ply-share/src` | Olo sharing module, if needed | Only the package and delivery behavior selected in O. Keep transport separate from application activation. |
| Tests and examples beside those modules | Owning Olo crate's test folder | Small fixtures for language behavior, upgrades, lens laws, undo, denied access and agent replay |

- [ ] **B3. Make the imported code native to this tree.**
  - [ ] Register Olo-owned packages and dependencies in [Cargo.toml](../Cargo.toml). Use the existing workspace edition, lint settings and compatible dependency versions. Keep the compiler independent of the UI.
  - [ ] Rename packages, modules and source suffixes. Replace input paths, generated documentation, test fixtures and environment settings with Olo equivalents. Keep the attribution accurate.
  - [ ] Remove assumptions about Ply's single desktop process, own renderer, bundled app catalog, Claude connector, data directories, permission defaults and file formats.
  - [ ] Keep only code reachable by a real feature or a meaningful test. Rebuild the UI bindings on the Olo kit. Do not copy the desktop, its apps or `ply-draw`.
  - [ ] Give the interpreter and the store narrow Rust interfaces. Replace direct drawing, service and application references with those interfaces. Maintain them here from the first change.
  - [ ] Drop the scratch extraction after the reviewed copy. No submodule, symlink, outside path dependency, Git dependency on Ply3, shared build output, synchronization script or compatibility agreement.

- [ ] **B4. Prove the projects are independent.**
  - [ ] Inspect Cargo metadata, the lockfile, build scripts, examples, assets, generated guides and fixtures for links back to the donor project. Allow historical references in documentation and notices.
  - [ ] Build and run the imported units and their tests from a clean Olo checkout on a runner with no Ply checkout, binary, settings or data present. Run the same check as each remaining module becomes usable.
  - [ ] Regenerate every required table and guide using Olo tools alone. Make a local language change and confirm compilation, diagnostics and docs agree.
  - [ ] Keep the clean-checkout test in Olo CI. Future fixes belong to Olo and require no action in Ply3.

## C. Packages and identity

- [ ] **C1. Specify the installable unit.**
  - [ ] Give a package a durable ID, publisher identity, version, compatible host range, entry module, dependencies, accessible name, icon and declared operations.
  - [ ] Separate the host executable (proposed `apps/otalk`), the kit bridge (`crates/otalk-kit`) and the source packages (`data/otalk/apps`). Specify which files the host loads at startup and what it opens on demand.
  - [ ] Define a directory containing the manifest, readable `.otalk` modules, `spec.md`, checks, catalogs and assets. Make a packed copy installable without a development checkout.
  - [ ] Separate app, component, definition, rule, setting, layer, record and revision IDs. Keep display names, translations, filenames and screen positions out of persisted references.
  - [ ] Document how a rename preserves identity, how a copy receives a new identity and how a removed ID stays reserved. Check duplicate IDs and missing dependencies before launch.
  - [ ] Specify package limits for expanded bytes, item count, nesting and asset sizes. Reject paths outside the package, conflicting names, unknown required features and incomplete manifests.

- [ ] **C2. Lay out the installation and user files.**
  - [ ] Put versioned shipped source under the installed Olo data tree. Treat each published base as immutable. Keep the previous working base until its successor opens successfully.
  - [ ] Resolve user directories through [olo-xdg](../crates/xdg/src/lib.rs). Put personal source under `$XDG_DATA_HOME/olo/otalk/<app-id>/layers/`. For Hours the default example is `~/.local/share/olo/otalk/hours/layers/weekly-totals.otalk`.
  - [ ] Separate durable shared records and private data from preferences, histories and reconstructible bytecode caches. Document what a backup must include. Keep content out of extended attributes.
  - [ ] Keep permissions outside editable packages. Record the active base and layer revisions in a manifest that changes atomically. Keep unfinished edits in a separate draft.
  - [ ] Write files through temporary siblings and replace them atomically. Recover after a partial write, a full disk, a read-only directory or a missing cache.

- [ ] **C3. Build the package manager and launcher.**
  - [ ] Create a registry for installed apps, available versions, layer order, trust state and disabled items. Allow inspection without running package code.
  - [ ] Implement create, check, pack, inspect, install, launch, update, disable, rollback, export and remove. Give each operation structured results and an actionable failure message.
  - [ ] Launch each app in its own host process with its own app ID and windows. Route repeated opens and document requests to the right instance. Handle two profiles on the same machine.
  - [ ] Register experimental apps only when enabled. Integrate with Olo’s normal app discovery, window grouping, icons, Open With and command palette where applicable. Restore earlier file associations on removal.
  - [ ] On uninstall, distinguish the app, personal layers, private settings and shared records. Keep shared records and offer export before deleting the person's work.
  - [ ] **Accept** when the launcher resolves two packages with identical display names by ID, reinstalling one leaves the other alone and disabling the experiment leaves normal Olo startup unchanged. Exercise both running processes once F is ready.

## D. Language and compiler

- [ ] **D1. Write the otalk language reference and its examples together.**
  - [ ] Define module names, imports, visibility, stable declarations, source locations and cross-file error reporting. Keep the first Hours package small enough to read in one sitting.
  - [ ] Specify typed records, enums, option values, lists, maps, IDs, functions, closures, pattern matching and inference. Give dates, instants, local times, durations and money explicit types or library definitions.
  - [ ] Specify pure `fn` and `view` definitions, message handlers, state-changing actions and cancellable asynchronous tasks. Reject mutation or external effects during view construction.
  - [ ] Distinguish window `state`, app-private `keep`, bounded `setting` values and shared `kind` records. Specify defaults and what survives relaunch, activation and upgrade.
  - [ ] Specify `needs` declarations with a reason, typed `offer` operations, `lens` declarations, data rules, layer edits, spec annotations and executable `check` blocks.
  - [ ] Define error propagation, overflow, missing values, comparison and stable iteration. Add examples that cover empty lists, invalid dates, failed requests and cancellation.

- [ ] **D2. Adapt the compiler and standard library.**
  - [ ] Build a source manager that maps each byte span to a package, layer, file, line and column. Preserve the original locations through imports and generated instructions.
  - [ ] Parse the package and its checks together. Resolve references, detect cycles, check types and collect effects. Reject undeclared host operations and incompatible component signatures.
  - [ ] Generate kit, provider and test bindings from a single registry of names, argument types, return types, allowed contexts, version availability and permissions.
  - [ ] Lower checked definitions to bytecode with typed entry points, source maps and a table of stable IDs. Validate the output before handing it to the interpreter.
  - [ ] Build a dependency graph for functions, components, settings, records, offers and checks. Include indirect calls and imported modules. Fall back to wider invalidation when dependencies are uncertain.
  - [ ] Cache compiled units by source, dependencies, compiler version, target and host API. Recompile affected units only. Compare incremental output with a clean compilation after a sequence of edits.
  - [ ] Compile, load and validate candidates on workers. Cancel superseded work, coalesce repeated saves and discard results that refer to an older draft.

- [ ] **D3. Connect the app’s description to its implementation.**
  - [ ] Give each behavior in `spec.md` a stable rule ID such as `hours.week.totals`. Preserve it through rewrites and translations. Support several functions per rule and several rules per function.
  - [ ] Index the transitive code, settings, accesses, source spans and checks behind each rule. Record why a previous verification is no longer current.
  - [ ] Generate storage descriptions and requested access from the checked program. Keep the author's reason separate from the operations the host observed.
  - [ ] Expose a setting’s type, legal values, current value and predicted effect. Treat a value edit as a small change that still runs affected checks.
  - [ ] Diagnose missing rules, duplicate IDs, unused access, orphaned checks and references to removed definitions. Locate the relevant source and suggest a precise correction.

- [ ] **D4. Give authors fast feedback.**
  - [ ] Return structured diagnostics with severity, file range, actual and expected types, suggested replacement and the source revision to which it applies.
  - [ ] Add formatting, symbol lookup, go to definition, references, type inspection, completion and a way to list legal host operations without loading the whole guide.
  - [ ] Generate short topic guides and examples from the registry. Compile the examples during tests and package the matching reference with the runtime.
  - [ ] **Accept** when the shipped Hours view, a replacement grouping rule and their checks compile offline. Changing the grouping rule must leave unrelated modules cached and update the rule index.

## E. Execution and permissions

- [ ] **E1. Build an Olo-owned interpreter.**
  - [ ] Define the runtime value representation, call frames, closures, immutable compiled modules and per-app state. Keep native handles opaque and reject handles from a different process or revision.
  - [ ] Make each event run against a consistent state. Stage changes and requested effects. Commit a valid action once or discard it on failure before dispatching outside work.
  - [ ] Route asynchronous work through cancellable jobs with deadlines, progress, a bounded result queue and revision IDs. Return results by message. Never wait for a worker on the looper.
  - [ ] Limit work per turn, recursion, memory, collection growth, pending jobs and output. Account for work requested from Rust too. Move expensive operations off the UI thread.
  - [ ] Return a useful source location and preserve the last usable view when an action fails. Stop a runaway layer without taking down other windows or apps.

- [ ] **E2. Define what code can reach.**
  - [ ] Inventory privileged operations, including file access, data providers, app offers, network, clipboard, notifications and background work. Expose only explicit typed operations.
  - [ ] Model grants by app, layer, caller, operation, field set, resource scope and lifetime. Resolve aliases to the underlying fields. A new layer starts without the base app’s grants.
  - [ ] Keep prompts, private-window policy, grant storage and revocation in trusted Rust code. A script or agent cannot approve itself. Distinguish authority to edit code from authority to use personal data.
  - [ ] Implement allow once, bounded grants, denial, renewal and revocation. Recheck at dispatch and delivery. Close subscriptions and clear derived data when access expires.
  - [ ] Track the origin of a request through nested offers and callbacks. Require fresh authorization when a revision asks for more access or the recipient changes.
  - [ ] Define what the inspection API may reveal in private windows. Redact protected values from trees, diagnostics, snapshots, pictures, logs and agent context.

- [ ] **E3. Contain failures and third-party code.**
  - [ ] Define trust boundaries for shipped source, locally edited layers and received packages. Keep untrusted code in a restricted process behind a broker for approved operations.
  - [ ] Limit that process to the package and explicit inputs it needs. Keep approval UI and privileged handles in the host. Validate message sizes, types and version numbers on both sides.
  - [ ] Provide a safe start that disables personal layers before evaluating them. Detect repeated startup failures, show the affected revision and let the person recover or export it.
  - [ ] **Accept** when a looping handler, an oversized result, a revoked grant, a failed job and a stopped child each leave the host responsive. A second app and the desktop must continue normally.

## F. Native Olo views

- [ ] **F1. Bridge otalk to the kit.**
  - [ ] Implement a Rust [View](../crates/interface/src/view.rs) that owns the active module and native children on its window looper. Route commands and messages through the same handlers people and agents use.
  - [ ] Turn a checked view description into existing Olo elements. Use [tree reconciliation](../crates/interface/src/tree.rs) and stable keys for lists and child views. Rebuild only invalidated parts.
  - [ ] Bind layout, text, buttons, fields, menus, lists, tables, sidebars, split panes, tabs, dialogs and alerts as the examples require them. Keep reusable behavior in the kit.
  - [ ] Support virtualized rows and stable selection by record ID. Keep pointer feedback, scrolling, text input and painting in native code without a script callback per frame.
  - [ ] Bind theme roles, metrics, typography, native icons, localization, plurals, date and number formats. Recompute scale-dependent measurements on a live scale change.
  - [ ] Give the host a source map from each editable control to its definition, layer, rule and command. Keep the transient node ID in the [agent tree](../crates/kit/src/agent.rs) separate from the durable ID.

- [ ] **F2. Complete desktop behavior.**
  - [ ] Connect window creation, focus, close requests, menus, shortcuts and the palette. Derive menu enabled and checked state at the time of invocation.
  - [ ] Support keyboard traversal, selection, context menus, drag and drop, clipboard operations and native file panels. Keep a live field’s selection, input composition and local undo history.
  - [ ] Expose each actionable control and custom drawing through the documented tree with role, name, bounds, state, value where appropriate and supported actions.
  - [ ] Map progress, cancellation and errors to native controls. Preserve unsaved input on close, worker failure, app update and service loss.
  - [ ] Implement `View::save_state`, multi-window `on_upgrade` and `restored_state` for process replacement. Separate session restoration from changing otalk code inside a running process.
  - [ ] **Accept** when two Hours windows can display different weeks, a keyboard or an agent can operate either window and updating one row leaves the focused note editor alive.

## G. Local records

- [ ] **G1. Define the Olo Data Kit boundary.**
  - [ ] Specify a provider interface for describing a kind, reading fields, filtering, paging, observing changes, validating edits, applying a batch and reporting conflicts.
  - [ ] Use stable record IDs scoped to the provider and collection. Include a revision on every read and the expected revision on writes. Keep record identity independent of file paths and row numbers.
  - [ ] Give the service one owner for writes across app processes. Define connection setup, version negotiation, cancellation, bounded queues, restart and reconnect behavior. Idle clients must sleep.
  - [ ] Publish provider capabilities for preview, transactions, change notifications, offline use, export and undo. Expose the actual guarantees to people and agents.

- [ ] **G2. Implement the experimental SQLite store.**
  - [ ] Define tables and indexes for kinds, fields, records, versions, deletions, reasons, actors, request IDs and change sequences. Keep grant decisions separate from application data.
  - [ ] Add namespaces and compatible defaults for extensions. Keep incompatible same-named kinds separate until an explicit mapping joins them.
  - [ ] Check types, required fields, references, uniqueness and declared rules on every write, including writes through lenses and manual data edits. Reject a stricter schema that breaks existing records.
  - [ ] Append versions in a transaction. Attribute every change to the app, layer and initiating person or agent. Reject stale writes or merge demonstrably independent field edits. Show conflicting values for a decision.
  - [ ] Include a stable operation ID for retried requests. A lost acknowledgement followed by a retry must create one entry.
  - [ ] Give each preview a snapshot sequence and private changes layered over it. Pending writes must remain invisible to other apps until approved. Discard the copy on cancellation or crash.
  - [ ] Define retention, compaction, backups and restoration. Keep versions needed by active snapshots and undo. Test recovery on a fresh profile with the old database and no cache.

- [ ] **G3. Deliver live results without polling.**
  - [ ] Return an initial result with a sequence number, then ordered additions, updates and removals. Account for edits that happen while initial rows are streaming.
  - [ ] Push supported filters, sort order, projections and limits to the provider. Recheck the final predicate after translation. Avoid fetching whole records for a count.
  - [ ] Coalesce bursts, bound pending changes and resubscribe from a known revision after reconnect. Request a fresh snapshot on a gap or expired cursor.
  - [ ] Schedule only meaningful time boundaries for queries such as “this week”. Recompute after a clock or time-zone change. Drop timers and subscriptions when the last consumer closes.
  - [ ] **Accept** when the four entries in A appear once in each of two processes. An edit during subscription startup arrives exactly once, recovery repairs a missed update and the copy cannot change live records.

- [ ] **G4. Give the person access to their records.**
  - [ ] Build a native data inspector listing kinds, owners, fields, validation rules, counts, readers, writers and app-private storage separately.
  - [ ] Support search, sorting, field selection, history, before-and-after previews, export, restore, reversible deletion and reviewed permanent removal.
  - [ ] Show where data lives and what happens to it when a package goes away. Keep orphaned shared records inspectable without launching the removed app.
  - [ ] Test reset, export and reimport, including namespaced fields and attachments. Report what is excluded and what a remote provider retains.

## H. Personal layers

- [ ] **H1. Define how changes compose.**
  - [ ] Model each layer as source, ID, origin, compatible base and API ranges, required layers, operations, settings, access requests and checks.
  - [ ] Support adding a command or component, inserting a view beside a named anchor, changing a setting, extending a definition and explicitly replacing a function or view.
  - [ ] Define the base implementation a replacement may call. Detect recursive overrides, dependency cycles, missing anchors, invalid type changes and collisions before running anything.
  - [ ] Set a stable order for independent additions and a dependency order for extensions. Require a visible decision for conflicting replacements. Never let filesystem enumeration decide.
  - [ ] Compute the effective source and a per-definition history showing the shipped version, the active layers and which change supplied each property.

- [ ] **H2. Support manual and agent edits.**
  - [ ] Give each edit a draft ID and expected base revision. Allow a single request to change source, rules, settings, assets and tests across several files.
  - [ ] Observe the relevant paths through [olo-watch](../crates/watch/src/lib.rs). Handle editor renames, incomplete saves and rapid edits. Keep changes in a draft until a complete candidate passes.
  - [ ] Let a person preview, apply, reorder, disable, re-enable, duplicate, rename, export and remove a layer. Show dependent layers before disabling a prerequisite.
  - [ ] Preserve draft source when validation fails. Track the current live revision, the last working revision and the latest attempted revision separately.

- [ ] **H3. Carry personal changes forward.**
  - [ ] Keep the old base, new base and local operations available for comparison. Apply compatible local edits to the new base. Retain upstream bug fixes outside changed definitions.
  - [ ] Recheck changed interfaces, migrations, permissions, renamed IDs and dependent layers against the actual installed target, including a jump over releases.
  - [ ] Preview both alternatives and a proposed merge in isolation. Keep the previous working combination available. Preserve disabled or incompatible source for repair.
  - [ ] Record the resolution as a new reversible change. Only ask again if the conflicting definitions or rules change.
  - [ ] **Accept** with three release fixtures. Install version 1, add grouping and another independent change, skip version 2 and open version 3. Verify a time calculation fix survives, a renamed target resolves by ID and one incompatible layer can be isolated.

## I. Checks and previews

- [ ] **I1. Build a deterministic check runner.**
  - [ ] Let authors create fixtures, set the clock, advance simulated time, deliver events, use the keyboard and pointer, invoke commands, edit fields and assert observable results.
  - [ ] Run the same compiled app, kit controls and provider contracts as the live host. Keep test setup separate from operations an ordinary user or agent can invoke.
  - [ ] Start saved regression checks on clean fixtures. For an in-context preview, use only approved state in an isolated copy. Keep private windows and denied fields out.
  - [ ] Route mail, notifications, network writes, clipboard changes and external file operations to recorders or stand-ins. Report what would happen without performing the real action.
  - [ ] Provide a cancellable worker pool with bounded concurrency, progress by rule, deadlines and reliable cleanup of jobs, snapshots and temporary files.

- [ ] **I2. Check that the change does what was requested.**
  - [ ] Compute affected rules from the dependency graph. Include changed settings, imported offers, provider schemas and kit API versions. Rerun the full affected app suite when the graph cannot establish coverage.
  - [ ] For a new behavior, run the new assertion against the previous and proposed versions. Require a failure for the expected reason on the previous version and a pass on the proposal. Treat a broken setup as an inconclusive test.
  - [ ] For a wording change or an existing behavior, use a preservation check. For a new app with no predecessor, run its positive and negative examples.
  - [ ] Record the source revision, dependencies, seed, input sequence, expected outcome and actual result. Distinguish a replayed assertion, a visual review and a person's judgment.
  - [ ] Cache results only while the inputs match. Keep a way to rerun a rule and report a failure even if the last automated check passed.

- [ ] **I3. Connect previews to Agent Screens.**
  - [ ] Open the candidate on a separate Agent Screen with a private profile, clipboard and simulated services. Render both versions with the same example data and window bounds.
  - [ ] Expose the screen tree, available commands, layout findings, pictures and proposed data effects. Let the person watch, inspect a difference, cancel or take control.
  - [ ] **Accept** when the new project-subtotal assertion fails on the base, passes on the draft and both versions still show 6 h 45. Interrupt the preview and confirm live windows, records and grants remain unchanged.

## J. Live activation

- [ ] **J1. Prepare one complete revision.**
  - [ ] Use a single activation operation for app install, layer changes, settings, upstream upgrades and undo. Identify each candidate by the base, ordered layers, API, schema, permissions and compiled output.
  - [ ] Track draft, checking, ready, waiting, active, rejected and reverted states. Allow cancellation before commit. Keep a history of what happened and who requested it.
  - [ ] Before switching, compare the expected live revision, affected data versions and current grants with the candidate. Revalidate any changed inputs. Resolve two concurrent agent edits without silently overwriting either.
  - [ ] Prepare private state migrations on a copy. Match compatible values by stable ID and type. Supply defaults for additions and explicit conversions for incompatible changes. Preserve unmapped data until recovery is possible.

- [ ] **J2. Switch safely while people work.**
  - [ ] Ask each affected looper to prepare at a message boundary. Defer disruptive edits during a drag, menu choice or text composition. Explain what is waiting and let the person cancel.
  - [ ] Use the latest window state at activation, including input entered after preview began. Reconcile any later state changes before committing a migration.
  - [ ] Keep the old view visible while a new revision is prepared. Stage the replacement, validate state and collect readiness without blocking another window or the display thread.
  - [ ] Commit a durable revision decision once all affected participants are ready. Route each event to exactly one revision. Avoid publishing a mixed set of handlers, settings and definitions.
  - [ ] Invalidate only affected views. Preserve child editors, cursor, focus, text selection, scroll offsets, chosen records, open documents and undo history when their identities remain compatible.
  - [ ] Tag tasks, callbacks, timers and subscriptions with their owning revision. Transfer compatible work explicitly. Cancel the rest and ignore stale replies. Do not repeat a completed effect.
  - [ ] Handle a window opening, closing or becoming unreachable during preparation. Recover from an interruption before or after the durable decision using the recorded revision.

- [ ] **J3. Recover and explain.**
  - [ ] On compile, validation or preparation failure, keep the old app active and present the offending rule with a repair path. Retain edits for the agent to fix.
  - [ ] On a failed first render, restore a compatible working revision and suspend new effects. Report any irreversible action that already completed.
  - [ ] Provide immediate undo, history, a safe start without layers and a way to re-enable changes one at a time. Never overwrite newer records merely to restore old code.
  - [ ] **Accept** with a running counter. Click twice while the agent changes the increment from one to five. The next click gives seven. Undo the code change. The next click gives eight.
  - [ ] **Accept** with two active windows, delayed worker replies, an incompatible state change and an interrupted commit. Verify exactly one active revision on restart and no lost draft or repeated operation.

## K. Authoring and agents

- [ ] **K1. Publish a model-independent editing API.**
  - [ ] Keep ordinary [kit inspection and menu invocation](../crates/kit-base/src/commands.rs) working unchanged. Add an opt-in otalk endpoint for reading definitions, editing drafts and requesting activation.
  - [ ] Specify request and response schemas, version negotiation, app and window selectors, request IDs, revision preconditions, cancellation, diagnostics and subscriptions to progress.
  - [ ] Support discovery, locating a control, reading its rule, tracing dependencies, inspecting the effective definition and comparing it with the shipped version. Include the shortest relevant example and API descriptions.
  - [ ] Support batch edits to several files, settings and checks. Return the compiled change summary, affected rules, new access, migration requirements and test results in one response.
  - [ ] Support preview, apply, undo, redo, repair and discard. Make retries idempotent. Return a conflict if the app changed while the agent was working.
  - [ ] Expose the same operations through a local Rust client, a documented command line with structured output and an Armada integration. Keep the host independent of any particular agent or model.

- [ ] **K2. Build the native editing experience.**
  - [ ] Get a design review for choosing a control, reading the rule behind it, editing a setting, asking for a change and following progress without taking focus away from the original work.
  - [ ] Give the app a readable behavior list with source, status and last verified revision per rule. Link both directions between the running view, its spec, its definition and its checks.
  - [ ] Let people reveal source, edit directly, open documentation and navigate diagnostics. Use the kit editor and syntax facilities. Preserve incomplete drafts across close and reload.
  - [ ] Present the proposed behavior, before-and-after example, data access and affected apps. Provide retry, cancel, apply, defer and undo in the relevant states.
  - [ ] Add a layer manager with origin, ordering, conflicts, version history, permissions, disable, restore, export and safe start. Support keyboard and agent operation for every ordinary action.
  - [ ] Keep approval and private state under user control. Offer a trusted way to cancel or revoke access even if the edited app stops responding.

- [ ] **K3. Let an agent build a new app as well as edit one.**
  - [ ] Generate a package from a minimal working template with a spec, one view, an action, a test, a catalog and example data. Generate an independent ID for each copy.
  - [ ] Let the agent discover installed kinds and offers, add a typed dependency, declare access and open a preview without reading the repository.
  - [ ] Provide an installed guide for tracing a feature, writing a layer, creating a kind, matching an unfamiliar schema and debugging a failed check. Keep guide examples tied to the installed API version.
  - [ ] Record representative protocol conversations with synthetic records. Test them offline with a scripted client and validate a real agent path independently in an isolated session.
  - [ ] **Accept** when an author and an agent can each create an app, change its behavior, recover from invalid source and reopen the result without modifying Rust or requiring a running agent.

## L. Hours

- [ ] **L1. Finish the first everyday app.**
  - [ ] Define `Project` and `Entry` with IDs, project reference, start, end and private note access. Specify time zones, week start, entries crossing midnight and what to do with an unfinished entry.
  - [ ] Calculate durations from start and end. Validate ordering and references. Decide how to split entries across a week boundary and test the clock changes in both directions.
  - [ ] Build create, edit, delete, restore, project selection, week navigation, keyboard commands, totals and draft recovery. Cover an empty week, long names and inaccessible records.
  - [ ] Ship the source for grouping by day with a named extension point for the grouping rule. Keep all project-specific policy in otalk. The host supplies generic controls and operations.
  - [ ] Write checks for adding an entry, changing its project, preserving a draft and calculating daily and weekly totals. Exercise real provider writes in a disposable profile.

- [ ] **L2. Reproduce the deck’s live change.**
  - [ ] Load A’s four entries. Start typing a Thursday note. Select some text and preserve the selection while asking, “Group this week by project and show me the totals.”
  - [ ] Have the agent locate the shipped view, create `weekly-totals.otalk`, add the spec line and check, and expose Day and Project as bounded choices.
  - [ ] Keep typing after the agent takes its snapshot. Inspect the preview and apply without restarting the app, rebuilding Rust or replaying preview edits.
  - [ ] Verify Atlas at 3 h 30, Ferry at 3 h 15 and the week at 6 h 45. Verify the latest note, caret, scroll position and text undo stack.
  - [ ] Change grouping directly with the agent disconnected. Undo the layer independently of text undo. Reapply, close, reopen, reload the session and run the skipped-release case from H.
  - [ ] Ask for a second change to the shipped behavior that the first layer did not anticipate. Record any point that requires app-specific Rust, a full app replacement or help from a developer.
  - [ ] **Accept** when the story works from the installed package, an invalid follow-up leaves the first change usable and the stock app opens with both layers disabled.

## M. Lenses and app offers

- [ ] **M1. Implement a restricted mapping language.**
  - [ ] Define a lens as the mapping from a provider’s record to another app’s record type. Give the mapping a stable ID and the versions of both schemas.
  - [ ] Support field renames, projections, explicit defaults, enum mappings, unit conversions, derived durations, split and joined fields, filters, hidden fields and namespaced app-only values.
  - [ ] Declare which source fields each edit may change. Require an unambiguous inverse for writable values. Mark summaries, ambiguous conversions and unsupported operations read-only.
  - [ ] Preserve identity, precision, time zones, unknown fields, attachments and recurrence metadata. Write only the intended field differences against the latest compatible source revision.
  - [ ] Translate filters and ordering conservatively. Check the projected results against a direct evaluation. Resolve fields used for filtering, derived values and sorting before checking permission.
  - [ ] Show a side-by-side example with the fields the person authorized. Explain which underlying value changes and which operations the app cannot represent.

- [ ] **M2. Verify mappings and schema changes.**
  - [ ] Test that reading and saving without changes preserves the source. Test that an accepted edit reads back as entered, within any stated unit precision. Verify unmapped fields survive.
  - [ ] Generate valid records and single-field and multi-field edits with fixed seeds. Include missing values, boundary dates, unusual text and unsupported edits. Run the same checks on approved existing records in isolation.
  - [ ] Apply checks and provider rules to every write at runtime. If a record cannot round-trip, explain why and preserve the original.
  - [ ] Let an agent propose a mapping for a newly received kind using schema descriptions. Accept only a lens in this operation. Offer to keep the kinds separate when no mapping fits.
  - [ ] Store accepted mappings locally by app identity and schema versions. Recheck them on update. A compatible update should need no model call.
  - [ ] Add compatibility lenses for older clients. Test an integer minutes field becoming a duration, an old app adding a record and a rollback preserving that new record.
  - [ ] Reject cycles and ambiguous chains. Test a direct upgrade from every shipped schema, including one that skips intermediate versions. Preview the effect before committing a migration.

- [ ] **M3. Publish typed operations between apps.**
  - [ ] Define discoverable `offer fn` reads and `offer action` commands with typed inputs, outputs, version, reason and access requirements. Document missing, declined and unavailable responses.
  - [ ] Resolve an app by stable ID and start it on demand when appropriate. Use asynchronous messages across processes. Bound waits, support cancellation and return errors when an app closes.
  - [ ] Check caller and recipient permissions. Preserve the originating request through each call. Restrict any file or record handle to its granted scope.
  - [ ] Subscribe to offered results that affect an open view. Stop observing when the consumer closes. Prevent a reload from registering duplicate listeners.
  - [ ] Before removing or changing an offer, find its consumers. Keep a compatible version, update the affected packages together or explain the conflict.
  - [ ] **Accept** when a caller handles all of success, denial, provider restart, removal, cancellation and an incompatible update without blocking input or repeating a change.

## N. Billing

- [ ] **N1. Build Billing independently.**
  - [ ] Create a separate app and schema with `Charge(job, begins, minutes)`. Connect it to `Entry(project, start, end)` through a lens. Do not copy entries into a second time log.
  - [ ] Map job to project and begins to start. Derive minutes from start and end. Make a duration edit move the end and a start-time edit preserve duration.
  - [ ] Subscribe to unbilled entries by project. Store invoice membership separately using stable entry references. Keep rates and invoice details out of the shared entry unless explicitly shared.
  - [ ] Build an invoice preview, mark and unmark entries as billed, and open the original entry through `Hours.openEntry(id)`. Handle unavailable Hours without losing the invoice draft.
  - [ ] Test a draft invoice during edits, project renames and removals. Define what becomes fixed when an invoice is finalized.

- [ ] **N2. Complete selective undo and conflict handling.**
  - [ ] Group writes across local apps under the initiating action. Show which fields changed, who changed them and which later versions depend on them.
  - [ ] Compute a proposed inverse by removing the chosen edit and replaying compatible later changes. Check the current revisions and record rules again before committing it.
  - [ ] Keep later unrelated edits. Show both values when another actor touched the same field. Make undo a new version with a safe redo path.
  - [ ] Detect repeated writes that alternate between layers and cycles of mutually triggered actions. Suspend the loop, identify the rules involved and let the person choose a resolution.
  - [ ] Distinguish reversing a local write from requesting a compensating change from another provider. Show partial results honestly. Never claim to undo a sent message.

- [ ] **N3. Run the two-app acceptance tests.**
  - [ ] With Monday’s Atlas entry at 09:00 to 11:00, confirm Billing reads 120 minutes. Add 15 minutes in Billing. Hours must show 11:15, Atlas 3 h 45 and the week 7 h 00.
  - [ ] Edit the note in Hours. Undo only the agent’s 15-minute change. Confirm 11:00, 120 minutes, 6 h 45 for the week and the newer note.
  - [ ] Deny Billing access to the note. Confirm it stays absent from results, filters, exports, offers, agent trees and diagnostics. Repeat through a renamed field.
  - [ ] **Accept** when removing Billing leaves all four source records intact, the remaining app keeps receiving updates and reinstalling Billing reconnects without duplicates.

## O. Sharing and updates

- [ ] **O1. Create a portable package.**
  - [ ] Support exporting an app, a single layer and a selected rule with its backing definitions, required checks and assets. List any required app, provider, offer or dependency that must be present at the destination.
  - [ ] Compute the dependency closure. Review shared helpers used by unrelated rules and identify any code the person needs to include or replace.
  - [ ] Build a send preview with sample data. Show exactly which source, asset files, settings and permissions travel. Exclude records, drafts, credentials, grant decisions, personal paths, real screenshots and previous check verdicts.
  - [ ] Inspect user-authored source, examples and fixtures for embedded private values before distribution. Make private setting values opt-in and show their contents before inclusion.
  - [ ] Give each published revision a stable origin, version and integrity information. Use established verification libraries and reject a damaged or unsupported package before execution.

- [ ] **O2. Deliver and receive independently of the sender.**
  - [ ] Make the exported file work offline through Olo’s normal open, save and transfer facilities. Keep opening a package separate from installing or activating it.
  - [ ] For direct sharing, implement peer selection, pairing, a visible manifest, explicit send, progress, cancellation, retry and receipt. Make the waiting state clear when the recipient is offline. Avoid duplicate installs after retries.
  - [ ] Show the recipient an inert preview, source, origin, requested access and version requirements. Offer installation beside an existing app or adoption of an individual feature.
  - [ ] Match local kinds using M. Run the recipient’s own checks and permission flow. Keep the existing app working while the person tries the candidate.
  - [ ] Save the accepted revision, selected rules, local adaptations and previously skipped changes. Track a later update against the version actually accepted. Support taking, skipping, merging or undoing one change.
  - [ ] Keep delivery independent of synchronization. Sharing a layer creates no subscription to another person’s records.

- [ ] **O3. Verify the exchange with two isolated profiles.**
  - [ ] Give Rae projects named Juniper and North Pier with totals of 5 h 15 and 3 h 15. Send only the weekly grouping layer from the Atlas and Ferry profile.
  - [ ] **Accept** when Rae sees 8 h 30 from her own log, receives no sender records or permissions, and can disable the layer offline.
  - [ ] Have Rae edit one rule, then offer an update containing one compatible fix and one clash. Confirm she can keep her edit, accept the fix, restart and undo the adoption.
  - [ ] Test withdrawn access, unavailable dependencies, interrupted transfers, duplicate deliveries, changed origin, missing assets and a newer host API.

## P. Research notebook

- [ ] **P1. Build a demanding third app.**
  - [ ] Define a notebook document format for text, styles, links and attachment references. Support lossless open, save, recovery, export and direct upgrades from older formats.
  - [ ] Bind the native [kit editor](../crates/kit/src/editor), selection, clipboard, search, drag and drop, document tabs, undo and file panels. Write the notebook’s panes, commands and workflows in otalk.
  - [ ] Add incremental indexing, cancellable background search, streamed results, attachment previews and failure states. Update only changed paragraphs and visible results.
  - [ ] Keep saved content portable without xattrs. Verify a backup restored under another profile includes attachments and preserves styles. Separate disposable indexes from documents.

- [ ] **P2. Modify the notebook under load.**
  - [ ] Open a long document, two windows and an unsaved draft. Start a search. Ask the agent to add section word counts and links from the results to the source headings.
  - [ ] Switch versions while typing, composing text, scrolling and receiving results. Cancel a job and deliver a delayed reply from the previous revision.
  - [ ] Test a failed save, externally changed document, missing attachment, worker exit, host restart and app upgrade while the draft is open.
  - [ ] **Accept** when the change and its reversal keep document content, selection, scroll, undo and search state intact. Record time spent in otalk, text layout, rendering and indexing separately.

## Q. Native data providers

These are optional bridges for new otalk apps. Start with stand-ins and disposable files. Existing Olo apps continue to work if every bridge is absent. No bridge needs to add an otalk runtime to those apps.

- [ ] **Q1. Define the common provider test suite.**
  - [ ] Identify the authoritative copy, durable ID, version token, supported filters, readable and writable fields, external notifications and recovery behavior for each provider.
  - [ ] Preserve source semantics behind typed Rust adapters. Keep indexes reconstructible. Do not create a second authoritative database for externally owned records.
  - [ ] Offer read-only access first where writes lack an unambiguous inverse. Reject unsupported operations before changing anything. Explain how to open the original record.
  - [ ] Check grant scope, identity after a move, lossless read and write, stale data, reconnect, cancellation, timeout, rate limits and any duplicate effects after retry.
  - [ ] Make a copy for preview using authorized data and simulated writes. Confirm no test or preview contacts a live account or writes to a real folder.

- [ ] **Q2. Connect tasks and files.**
  - [ ] Use the Olo [To-Do engine](../crates/todo/src/store.rs) to expose lists, tasks, dates, reminders, attachments, section and order from disposable vdirs.
  - [ ] Preserve unknown VTODO properties and attached files. Detect conflicting field edits, deletion, replacement and movement between lists. Test a change made by a second program.
  - [ ] Use scoped file handles, [file indexing](../crates/file-index/src/lib.rs) and file watches for folder queries. Cover rename, replace-on-save, unavailable mounts, lost permissions and missing watch events.
  - [ ] Link experimental project data to external records by stable reference. Show a missing or moved target without losing the project or silently attaching a different record.

- [ ] **Q3. Connect Calendar and Mail.**
  - [ ] Build an experimental week planner using the [Calendar engine](../crates/calendar/src/lib.rs). Represent dates, floating times and zoned times distinctly. Preserve recurring series, overrides, attendees and unknown fields.
  - [ ] Support a narrower “when I’m free” view that reads only authorized time intervals. Verify that titles, people and notes remain unavailable through filters, aliases and diagnostics.
  - [ ] Exercise moving a single occurrence, daylight saving changes, invalid end times, a read-only calendar and a conflicting server revision using the [CalDAV stand-in](../crates/calendar/src/standin.rs).
  - [ ] Expose scoped mailbox, conversation and message views through Olo’s [Mail store](../crates/mail/src/store.rs). Respect account boundaries, mailbox identity, partial caches and offline status. Keep credentials in the existing native service.
  - [ ] Treat opening a draft, saving it and sending it as distinct operations. Test against the [Mail stand-in](../crates/mail/src/standin.rs). If delivery is uncertain, report it without sending twice.
  - [ ] **Accept** when an experimental app combines a task, a meeting and a message without importing any of them. Revoke one grant, confirm only its contribution disappears and remove the app without touching its sources.

## R. Verification

Apply the relevant checks to each completed bundle. Use the repository’s current [working rules](../AGENTS.md) and [test guide](HACKING.md). Keep the results with the affected work. Repeat only the failing checks after a focused fix unless the fix changed a wider boundary.

- [ ] **R1. Integrate with Olo’s build and test tools.**
  - [ ] Add package discovery and affected-test selection for `.otalk`, spec, catalog, fixture and API changes. Confirm [test-changed](../tools/dev/test-changed) selects the right crates even when no Rust file changed.
  - [ ] Use the dev profile for iteration. Use Jato where available, including `jato diag` for small edits. At bundle completion run formatting, targeted compiler checks, Clippy and the relevant tests together. Document the normal Cargo fallback when Jato is absent.
  - [ ] Cover parser errors, type checking, incremental builds, VM limits, layer ordering, data invariants, permissions, migrations, agent protocol and crash recovery with focused tests.
  - [ ] Exercise one installation end to end from a clean Olo checkout with no Ply3 checkout. Repeat with no agent running. Keep stand-ins for remote systems and use isolated, disposable profiles under `/var/tmp`.
  - [ ] Verify a normal Rust app builds and runs without an otalk package or service. Check the desktop’s startup path when the experiment is disabled.

- [ ] **R2. Check every window visually and through the agent API.**
  - [ ] Register the apps in [ui-lint](../tools/dev/ui-lint). Prepare coherent empty, filled, long-text, translated, loading, cancelled, denied, stale, conflicted, recovery and offline cases.
  - [ ] Build the needed dev tools and apps. Use `/usr/bin/python3 tools/dev/tsession` for kit sessions. Use isolated Agent Screens for the interactive agent scenarios. Never test on the person's display.
  - [ ] Run `tsession review` and inspect pictures at 1×, 1.5× and 2× in light, dark and night modes. Change scale while running. Include 1.25× and 1.75× for scale-dependent drawing.
  - [ ] Check 1280 × 800 points and the user's screen dimensions. Run live lint with `--dev`, `--tiles` and the required screen and theme options. Review zoomed, both halves, a quarter and both thirds.
  - [ ] Inspect spacing, tab placement, baselines, focus, clipping, menus, contrast, disabled actions and every error state. Check keyboard-only operation and compare the agent tree to what the window shows.
  - [ ] Test moving between displays and session reload using a disposable `tsession start NAME --session` and `tsession reload NAME`. Verify uncommitted notes, application state and the active layer revision.
  - [ ] Check catalogs and user-facing prose. Journal visible changes with `/usr/bin/python3 tools/journal.py` and preserve the relevant review pictures.

- [ ] **R3. Exercise failure and recovery across boundaries.**
  - [ ] Interrupt compilation, migration, activation, package transfer, provider writes and session replacement at each durable step. Verify the old or new revision is complete on restart.
  - [ ] Test two agents editing the same base, one agent and a person editing different layers, and a user typing while the candidate switches. Keep newer work in all three cases.
  - [ ] Confirm a received package cannot see unrelated records, inherited permissions, private windows, host credentials or another app’s draft. Check the same restrictions in previews and logs.
  - [ ] Test under memory pressure, a full disk, a read-only profile, an unavailable provider, suspended windows and a lost display. Keep errors recoverable and cancel long operations promptly.
  - [ ] Restore an exported app and its records on a clean installation with xattrs dropped. Rebuild caches from source and data. Confirm access must be granted on the new installation.

- [ ] **R4. Measure the performance claims on release builds.**
  - [ ] Instrument source receipt, compile, validation, activation, layout and the first presented frame separately. Track time waiting for a safe point. Measure the complete request from the person separately.
  - [ ] Aim for **under 100 ms at the 95th percentile** from a small valid local edit to the first frame showing it during active use. This is a proposed Olo target. Include real behavior edits, warm and cold caches, multiple windows and a note being typed.
  - [ ] Check typing, scrolling and resizing against 8.3 ms per frame at 120 Hz. Measure startup, steady memory, memory after repeated edits, idle CPU, wakeups, query cost and cancellation latency.
  - [ ] Check a large time log, a long notebook, a burst of provider changes and many enabled layers. Verify that the cost follows the changed records or views. Verify no repeating idle frames or polling.
  - [ ] On a fixed set of new-app and edit requests, measure first and second attempt compilation, agent turns, bytes of context, time to a checked result and how often a developer had to add Rust.
  - [ ] Publish method, hardware, fixture size, sample count, percentiles and failures. Keep the local-edit target distinct from agent response time and the separate Ply3 measurements in the deck. Run this suite for performance work and pilot evaluation only.

## S. Delivery and recovery

- [ ] **S1. Package the optional experiment.**
  - [ ] Choose an explicit opt-in installation route. Ship a matching host, Data Kit, tooling, schemas, built-in source, catalogs, icons, examples, documentation and notices. Keep personal source out of the release archive.
  - [ ] Audit [release packaging](../tools/release.sh), which collects `olo-*` executables. Verify an ordinary Olo release cannot pick up experimental binaries by accident.
  - [ ] Test the pilot artifact on supported architectures and an unmodified installation. Confirm there is no source checkout, external compiler, Ply3 project or active agent required to run the apps.
  - [ ] Test first launch, second launch, an additional profile, disable, re-enable, uninstall and reinstall. Keep private and shared data choices explicit. Verify the original applications still launch and own their usual files.
  - [ ] Document opening a layer, tracing a rule, granting access, sharing a feature, exporting records and starting with personal layers disabled. Include examples for people and agent clients.

- [ ] **S2. Prove upgrades and repair.**
  - [ ] Version the host, language, wire protocol, package, state and database formats. Keep representative historical packages, user layers and records as fixtures.
  - [ ] Test direct upgrades from the earliest and every affected format, the latest release and a skipped-release version. Include a running app with unsaved work and a pending preview.
  - [ ] Simulate new client with older service, older client with new service and interrupted replacement. Negotiate capabilities before use. Preserve the last working combination until the new one is usable.
  - [ ] Test restore after a failed migration with newer records already present. Never drop data to make older code load. Explain what can be restored, set aside or exported.
  - [ ] Verify support diagnostics report revisions, enabled layers and failure locations without private text. Give people a way to open, repair or export a broken package without evaluating it.

- [ ] **S3. Review the candidate.**
  - [ ] Update the Olo Book, Hacking guide, developer examples, word catalogs, test instructions and draft release notes for the parts actually shipped.
  - [ ] Assemble the review package with scope, base, patch identity, tests, measurements, pictures and unresolved decisions. Follow the repository’s lead-first review order before commit approval.
  - [ ] Have independent QA exercise the exact candidate, including the no-Ply3 installation, agent flow, data restore, denied access, safe start and direct upgrade. Record the evidence and remaining issues.
  - [ ] For an Olo publication, run the existing release checks including [release-upgrade](../tools/dev/release-upgrade) through the normal release process. A pilot build does not authorize a release or a change to anyone’s session.

## T. Expansion decision

- [ ] **T1. Decide whether the experiment merits a successor app.**
  - [ ] Use the pilot apps for real work with opt-in participants. Record where someone switched back to their usual app, why, and what they lost or had to repeat.
  - [ ] Review evidence for native quality, agent reliability, edit latency, idle cost, compatibility, permission clarity, data portability, failed change recovery and maintenance cost.
  - [ ] Repeat the Hours change with a different agent and with a person editing source directly. Verify the same checks and permissions apply and an ordinary installation still works offline.
  - [ ] Identify any features that required application-specific host code. Decide which should become general kit primitives, which properly belong in a Rust engine and which expose gaps in the language.
  - [ ] Record one decision with the evidence behind it. Continue experimenting, retain only the useful parts, or authorize a named successor app. No existing app changes as a side effect of completing the checklist.

- [ ] **T2. If approved, repeat this checklist for each successor.**
  - [ ] Inventory the existing app’s workflows, file formats, performance, API, permissions, integrations, upgrade history, tests and recovery behavior. Define what must remain compatible before rewriting anything.
  - [ ] Build the successor under a separate ID. Keep the original available. Share its Olo-native engine where appropriate and write the new app’s behavior in otalk.
  - [ ] Compare both apps on the same representative work. Verify edits through the successor preserve data the original understands, including fields the successor does not display.
  - [ ] Test coexistence, explicit switching, backup, direct upgrade, return to the original and recovery of work created since switching. Avoid duplicate background work and double delivery of reminders.
  - [ ] Offer migration only when users prefer the replacement and the agreed compatibility, performance and reliability checks pass. Preserve the person's choice of app and defaults.
  - [ ] Review the outcome before selecting the next app. Keep low-level systems, the kits, trusted services and performance-sensitive engines in Rust wherever that remains the right design.
