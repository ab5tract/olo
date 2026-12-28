# Olo Rex Client in OTalk

The alternate client runs as an installed OTalk app. Preferences ▸
Experimental controls whether OTalk is available. The desktop checks the
complete shipped package before it prepares a terminal profile. A new
package with the same ID, a preview, a private window and a safe launch
get no terminal access.

Start in `data/otalk/apps/rex/app.otalk`. The app chooses a layout,
remembers the last list across focus changes and decides which setup
or host page to show. Its other files have distinct responsibilities.

| OTalk source | Choices you can change |
| --- | --- |
| `navigation.otalk` | Session and Activity order, captions, marks and footer actions |
| `panes.otalk` | Tab strip orientation, search and breadcrumb order, pane buttons, taskbar, cursor and empty action |
| `status.otalk` | Location details, transfer status and service indicators |
| `menus.otalk` | Menu and item order, sections, contextual groups and live tab list |
| `keys.otalk` | Default keys, sequences, command arguments and keyboard profile mappings |
| `commands.otalk` | Command pages, session and tab choices, shortcut recorder, filters and toolbar operations |
| `diagnostics.otalk` | Pages, labels and fields in the selected host’s private report |
| `preferences.otalk` | Page groups, search terms, help and editors for 88 settings |
| `themes.otalk` | Palette source, RGB ramps, hue and saturation wheel, lightness, swatches, preview, undo and discard |
| `quick-terminal.otalk` | Display, edge, size, controls, colors, the desktop shortcut and whether to hide an inactive terminal |
| `hosts.otalk` | Available tools, guidance and recovery steps for each connection state |

The Rust provider keeps a live terminal surface across edits. It shares
the protocol, rendering, input and command handlers with the native
client. It binds a menu item to a known operation and checks its current
target when invoked. The app receives coarse host state, setup and
navigation events. Credentials, terminal contents and raw connections
stay outside the VM.

`client.visibility.toggle` hides this client’s workspaces and tools
together. Showing them again returns focus to the last window in use.
If a confirmation needs an answer, the command leaves the windows alone.
The Diagnostics window stays private. A Quick Terminal pinned to a screen
edge has its own shortcut.

## Quick Terminal

**Olo Rex Client ▸ Show or Hide Quick Terminal** opens the same tab
each time. Hiding it leaves its programs running. **View ▸ Quick Terminal
Settings** lets you choose the display, position and size. Apply saves
those choices. If another window saves a change first, choose Revert
to read the new settings.

The desktop shortcut starts `olo-otalk open rex --quick-terminal`.
It uses the default profile (`$XDG_DATA_HOME/olo/otalk`, normally
`~/.local/share/olo/otalk`). To add Rex there, first export the examples
to a new folder. Run `install` only if that profile has no Rex yet.

```sh
olo-otalk samples "$HOME/otalk-examples"
olo-otalk install "$HOME/otalk-examples/apps/rex"
olo-otalk open rex
```

Opening Rex can connect to your server. To keep the example separate,
use a [new profile](../PILOT.md#try-olo-rex-client-in-otalk) instead.

In the default profile, choose **Shortcut** in
Quick Terminal Settings and open **Keyboard Shortcuts**. Select **Show
or Hide Quick Terminal**, press Return and type the keys. The shortcut
starts unassigned. Turning off OTalk in **Preferences ▸ Experimental**
keeps the assignment and releases the keys.

A separate `--profile` has its own terminal. Use its app menu or
`olo-otalk --profile "$profile" open rex --quick-terminal` to reach it.
The standalone pilot uses `bin/otalk`. Use the executable that opened
your workspace for the `otalk` commands in the examples below.

## Setup and shortcut migration

The [walkthrough](../PILOT.md#try-olo-rex-client-in-otalk) explains
the two import choices. The OTalk guide shows the selected light and
dark palettes and the effective shortcuts. A shared setup pane follows
the server's step and generation. An ordinary workspace can also show
the guide above its terminal.

`TerminalTool("migration")` opens the appearance preview.
`TerminalTool("migration-agent")` opens a separate prompt editor. A
source change saves the previous draft for the life of that editor.
The chooser lists supported local programs. It never searches running
panes for a destination. A manual click on **Open Split** creates one
terminal to the right of the original pane. The program starts in the
profile's private `rex/terminal/migration-review` folder. A lost reply
doesn't trigger a second launch.

The editor checks the window, session, pane, connection and foreground
process before offering placement. **Place in Pane** sends a single
bracketed paste into an empty editor. The user submits it in the
terminal. OpenCode always uses **Copy Prompt**.

The guide receives `migration:` events for the original split. It can
offer **Reload Settings**, **Return to Setup** and **Dismiss**. Reload
can execute the user's Rex configuration. It requires an explicit
click. A successful reply alone cannot establish that the shortcuts
changed. The client checks the configuration identity, generation,
hash, published keymap and diagnostics. Dismiss closes the review
without touching the terminal or its program.

## What the checks cover

`actions.jsonl` records the 239 command contracts from Mac Rex 1.0.2,
build 2522, including the 88 settings. `olo-ids.json` records 79 existing
Olo command spellings and 26 bridge IDs from Olo commit `65415b981`.
`checks.jsonl` tracks nine bundle decisions, integration cases, the
server matrix, release checks and ten separate Mac comparison scenarios.
Each line is a JSON object. Keep its ID and argument contract unchanged.
Fill in the location, entry points, check and observed outcome as evidence
arrives. Clear `remaining` only after every part of the row passes.

`details.jsonl` records 1,143 comparisons from the 53 numbered sections
of the Mac client deep dive. Some describe the same action in different
contexts. Keep them separate from the 239 command outcomes. Each comparison
names the source lines, the behavior and the check. An `inferred` item
still needs confirmation against the Mac client. A test of part of a case
can add an observation while the rest stays open.

On December 28, the 239 IDs and 164 shortcut entries in the
[Mac Actions table](https://www.superlogical.com/rex/docs/reference/mac-actions)
matched the build 2522 reference. The table gives the order of the default
chords. See [Mac settings](https://www.superlogical.com/rex/docs/reference/mac-settings)
for when an option appears. The [Mac changelog](https://www.superlogical.com/rex/changelog?platform=mac)
also describes outcomes outside the table. [Desktop checks](mac-2522.md)
keeps those separate from command registration.

Save the Mac Actions page as HTML to compare it again. The check accepts
a local file and never needs network access or the Mac project at build time.

```sh
tools/dev/otalk-rex-coverage --inventory
tools/dev/otalk-rex-coverage --inventory --mac-actions "$scratch/mac-actions.html"
tools/dev/otalk-rex-coverage --inventory --deep-dive "$reference/MAC-REX-CLIENT-DEEP-DIVE.md"
```

The desktop fixture starts a private session in Bubblewrap. It gets the
compiled registry and the effective shortcuts from the running OTalk
process, then asks the server for that same client's action list.
Set `CARGO_TARGET_DIR` and `TSESSION_PROFILE` to the dev programs being
tested. Choose an empty output directory and a pinned Rex executable.

```sh
/usr/bin/python3 -IB tools/dev/otalk-rex --client --server-bin "$server" --out "$scratch/client"
tools/dev/otalk-rex-coverage --report "$scratch/client/registry.json" \
  --actions "$scratch/client/actions.json" --keymap "$scratch/client/keymap.json"
```

For a private test profile, `otalk --profile "$profile" rex commands`
reports the negotiated revision and `otalk --profile "$profile" rex keymap`
reports bindings and diagnostics from the running window. It includes
user-defined arguments. Keep host names, commands, tokens and paths out
of committed evidence. The
full check fails while a provider, argument contract or observation is
missing. Registration and key bindings alone cannot verify a command.

Pass `--client-case` to isolate a workflow. Give each run a fresh
directory. For example, the close fixture checks a new server's empty
Undo history and runs on its own.

```sh
/usr/bin/python3 -IB tools/dev/otalk-rex --client --server-bin "$server" \
  --client-case close --out "$scratch/close"
/usr/bin/python3 -IB tools/dev/otalk-rex --client --server-bin "$server" \
  --client-case activity --pictures --fractional --out "$scratch/activity"
```

| Case | What to inspect |
| --- | --- |
| `close` | Seven protected close operations, cancellation before each approval, nine Undo results and the original shell identities |
| `close-input` | Close the selected tab by key and another tab by its close button. Cancel and retry each request. |
| `tab-undo`, `tab-confirm`, `tab-exit`, `tab-status` | Exercise expiry, close confirmation, a foreground program ending normally and each close setting during a job. |
| `tab-controls`, `tab-balance` | Move the pointer through two panes, open a menu, drag the divider, split and close the middle pane. |
| `tab-rename`, `tab-picker` | Change the selected tab while a rename is open, then distinguish repeated names by ID. |
| `tab-shell`, `tab-folders` | Correct an invalid command and check which directory each new shell actually uses after a rename. |
| `tab-vanished`, `tab-missing` | Remove an empty fixture folder under a live shell, then try an unavailable default folder in a fresh run. Check New Tab and both split directions. |
| `tab-burst`, `tab-return` | Open tabs in rapid succession. Detach a tab and return it after closing its old window or reloading the desktop. |
| `tab-idle`, `tab-unread` | Compare an unused shell with one waiting for input. Mark a finished job unread and cancel its close. |
| `tab-floats`, `tab-reveal` | Float, minimize, restore and reveal panes while checking their original processes. |
| `groups` | Move a group of tabs and check the selected child, its original shell and the parent tab |
| `child-exit` | Let a child finish normally while another session has focus. Check that clicking the group returns to its parent. |
| `peers` | Two clients change focus and resize a shared tab. Check the visible grids and the minimized panes. |
| `server-restart` | Cancel a local restart, retry and open a new shell in the same window after Rex reconnects. |
| `server-restart-host` | Keep a second Studio tab selected on a saved host inside the test desktop. Restart only the managed local server. |
| `hosts` | Reject a stale link, rename the saved host, cancel a connection, switch hosts, disconnect and reconnect |
| `update-review` | Open both commands against a local build, cancel each confirmation and verify that the shell and offer are unchanged. |
| `update-accept`, `update-install` | Confirm Install & Reload on separate private desktops. Check the three replaced programs, original tab and shell, app permissions and restart flag. |
| `restart` | Cancel a busy review, open Software Update twice, replace the private executable and check the restart flag |
| `panes` | Resize and balance a split, change direction, zoom a pane, minimize a float and visit the tenth tab |
| `quick` | Launch from the keyboard, remove a virtual display and open a link to a panel over a different workspace. |
| `quick-remote` | Pin a running job on a second server. Refuse a connection, reconnect and remove the saved host. |
| `quick-reload` | Dismiss settings, check focus, reload both windows and compare the frames and original shells. |
| `workspace` | Quick Terminal placement, visibility and size while the attached shell keeps running |
| `activity` | A waiting child, a separate window, returning to the sidebar, the exact pane selected and Deskbar state |
| `notifications` | Compare the banner, activation target and private speaker samples. Change Do Not Disturb, sound levels and desktop permissions. |
| `files` | File and photo selection, stale paths, clipboard contents and receipts from the private viewer |
| `drag` | Pointer drag from a file browser to Tracker, source identity, permissions and the delivered bytes |
| `remote-drag` | Drag from a second private server into Tracker with a different file of the same name on the first server. |
| `relay` | Drag from the second server into the open folder in another Rex window. Check both files and the child folder. |
| `ssh` | Refuse a sign-in, select a private SSH agent, reconnect, disconnect and restore the saved choices. |
| `sessions` | Duplicate labels, stale selections, boundaries, denied actions and the restored sidebar |
| `windows` | Check full screen and a second workspace. Hide both workspaces with Preferences, Shortcuts and Diagnostics open. Keep focus on a pending Close Tab question. |
| `startup` | Background launch with no workspace, followed by an explicit window in the same process |
| `terminal` | Copy Mode, prompt jumps, scroll distances and retained selection when Find shortens the grid |
| `commands` | The keymap recorder, mode and prefix handling, raw terminal bytes and picker destinations |
| `key-owners` | Palette ownership in two workspaces, modes in separate clients and competing shortcut edits |
| `settings` | All 88 settings, reset and revert, a new client process and changes to the rendered terminal |
| `appearance` | Exercise font keys, temporary controls, full screen, gestures and themes across two windows. |
| `appearance-restart` | Check both grids at the maximum font size, eight corner clicks, the sidebar, a saved palette and tinted bars across four launches. |
| `effects` | Measure cursor periods, motion, selection, scrolling, Find and application mouse reports in an isolated terminal. |
| `terminal-input` | Use `--scale 1.75` for Alt, AltGr, composition, pinch gestures and text smoothing in two private profiles. |
| `terminal-resize` | At `--scale 1.5`, drag a divider while the program is silent, then compare line breaks, mouse reports and typed input after it redraws. |
| `split-input`, `split-motion` | Click the edges of a split and its divider. Track both focus outlines through a resize and compare text, images, selection and pane backgrounds. |
| `rendering` | Check palette entries, padding, cursor shape, selection and font changes against the terminal pixels. |
| `agents` | Preview a skill, cancel, install, compare the file with the preview and undo in a disposable home. |
| `setup` | Check all six setup pages. When run alone, follow the shared page in a server pane and resize it. |
| `migration` | Review a conflicting size, cancel, import, then undo. Check that the input file, grants and tabs are unchanged. |
| `migration-agent`, `migration-copy` | Compare every input byte in a private split. Choose a stand-in with `--migration-agent claude`, `codex` or `pi`. The copy case uses OpenCode. |
| `themes` | A private draft, RGB and HSL editing, compact layouts, cancellation, save, restart and delete |
| `theme-panes`, `theme-indexed`, `tab-marks` | Import a palette into two terminals, edit numbered colors, then check crowded tab strips and unread indicators. |
| `layer` | A live edit to the navigator and its reversal with the same surface and shell |

The driver lists the cases that need a fresh desktop in `STANDALONE`.
Run each of those by itself. Include `olo-tracker` for drag and remote-drag,
`olo-preferences` for hosts, quick, setup or restart and `olo-session` for sessions,
tab-return, quick-reload or reload. The remote-files case needs `olo-pbcopy`. The notifications
case needs `olo-notifications` and `olo-fakesound`.
The SSH case uses the OpenSSH test tools in an isolated network
with its own account, socket, home and keys.

The restart case uses a copy of
the executable. It changes the release offer while two shells are busy,
cancels the review and checks the new offer in About Olo Desktop.
It then replaces that copy and checks that the same process still owns
the original tabs. This test has no installation supervisor.

The three `update-` cases also need `olo-preferences`, `olo-session`
and `olo-release`. Each runs a headless session with private copies of
the current dev build. The test gives three copies older timestamps so
the supervisor offers to replace them. Only `update-accept` and
`update-install` click Install & Reload after checking the source and
the confirmation window. The installer reads a local folder. Release
QA still checks the jump from an earlier archive separately.

The `server-restart` cases start a separate local server in the private
desktop. The public `client.server.restart` command always targets this
computer. For a managed SSH host, select that host and open **Host Tools**.
Choose **Recovery**, then **Restart Rex Server**. Host Tools hides that
button for explicit Unix sockets and HTTP addresses.

## Local automation

The following example reads the active session of the client already
running in `$profile`. Send one JSON object on standard input. The CLI
limits the request to 64 KiB. Each `rex perform` request has 150 seconds
for its turn in the queue and the provider’s answer.

```sh
otalk --profile "$profile" rex inventory
printf '%s\n' '{"intent":"GetRexSessionsIntent","onlyCurrent":true}' |
  otalk --profile "$profile" rex perform
```

| Intent | Inputs |
| --- | --- |
| `GetRexSessionsIntent` | Set `onlyCurrent` to restrict the result to the active session. |
| `NewRexSessionIntent` | Optional `name`, `host`, `folder` and `command`. |
| `OpenRexSessionIntent` | `session` accepts one reference or a list. Prefer an object with `host` and `id`. |
| `OpenFoldersInRexIntent` | `folders` is an ordered list of paths. The client checks all paths before opening the first tab. |
| `RunRexActionIntent` | `action` accepts a command ID, an object with `id` and `args`, or a list in execution order. |
| `RunRexCommandIntent` | Supply `command` and optionally `session` and `folder`. Review the exact command before allowing it. |

While an approval is open, `rex inventory`, `rex commands` and `rex keymap`
can read the current state. A report can show the effects of earlier
steps in a batch. Every `rex perform` request, including
`GetRexSessionsIntent`, waits for earlier requests to finish. Rex accepts
up to eight waiting requests per profile and asks later callers to retry.

Inspect the response to a batch before retrying. A rejected operation
can follow completed ones. Quitting the caller cancels pending approval.
Closing the window releases the automation socket even when the process
stays alive to serve copied text.

### Desktop links

Olo reserves `rex://settings`, `rex://settings/server`,
`rex://diagnostics` and `rex://pairing`. Append a known setting ID
without the `client.setting.` prefix to open its editor, for example
`rex://settings/terminal.typography.size`.

**Copy Pane Link** uses `rex://session?` with `instance_id`,
`session_id`, `window_id` and `block_id`. The client checks those
identifiers against one live connection. A second matching connection
makes the destination ambiguous.

For a saved remote connection, Olo accepts
`rex://host?host_id=studio&action=edit` or the same link with
`action=connect`. Replace `studio` with the exact saved ID. The
desktop asks before either action and checks the record again after
approval. Opening the Connection editor makes no status requests to
that host. The link cannot specify an address, account or permission.
Tracker still handles file paths such as `rex://studio/home`.

## Private server results on December 28, 2026

The official Linux amd64 channels were checked against their release
manifests. Snapshot 3930 superseded the 3927 reference, so both are in the
compatibility run. Each archive was checked before extraction.

| Version | Source commit | Archive SHA-256 | Maximum API | Ranges tested |
| --- | --- | --- | ---: | ---: |
| 1.0.1 | fd6318a2a8b1aeb29f554dc25d55aaaa8febbdb0 | 5edbd023e837b88cc376b547ac0c8408091930ba61cb941e5b429da1e22a19ac | 31 | 7 |
| 1.1.0-preview.4 | 7d21151e83b8e4add3ca8c690a676058c9d47a90 | 72d7f048dcc5c49496a45f9fd1399664519442bbaf989ec31283f5bc3dd54eb6 | 69 | 14 |
| 1.1.0-snapshot.3927 | 0be549e9f9f2537082dd3f0bd0832907e12d4f89 | d26a3b2ea91bdd6189aad22dcc2946e556df8fd0df7300eb44dccec60bdaf3d2 | 75 | 15 |
| 1.1.0-snapshot.3930 | bd39af3f1a26671e1a3581c77360bbeca6900d0e | b5c49f63f61e221d7d14a42249986a3ac5259edabd29bfd241099bae8c6ebc45 | 75 | 15 |

Each build ran at the supported selections from 19, 20, 21, 22, 26,
30, 31, 33, 35, 41, 45, 47, 64, 69 and 75. All 51 combinations passed
`negotiated_server_matrix`. A second connection stayed at 19 while the
first used the selected revision. The tests checked creation, attachment,
resizing, teardown, creator filtering and, where available, ordered
terminal input, split, close and undo. A server can list a method above
the selected revision. The client must decline it before sending a call.

Every selection ran twice with connection loss and process replacement.
Closing the first control connection left the shell running. Reconnecting
to the same instance recovered its tab, pane and shell PID. The test
then stopped its own server and started the same build on the same socket
with restore disabled. The old handle closed. The new instance refused
the previous session ID and created and resized a fresh terminal on the
requested API.

The mixed-host test replaced one private server running 1.0.1 at
revision 19 with snapshot 3930 at 75. The other connection kept its
terminal stream, shell and transfer. The retired connection rejected
keys and replies. Both active connections answered separate prompts.

To reproduce, place each trusted executable at
`$builds/VERSION/rex`. Use an absolute path on disk. Each case creates
its own home, server, socket and network namespace with Bubblewrap.

```sh
jato dev test -j 3 --locked -p olo-rex-client --test live \
  --test-env OLO_REX_TEST_BUILDS="$builds" --test-env OLO_REX_TEST_DIR="$scratch" \
  -- --ignored --exact negotiated_server_matrix --nocapture
jato dev test -j 3 --locked -p olo-rex-client --test mixed_upgrade \
  --test-env OLO_REX_TEST_BUILDS="$builds" --test-env OLO_REX_TEST_DIR="$scratch" \
  -- --ignored --nocapture
```

On stable API 31 and snapshot 3930 API 75, the private process test
preserved the pane's PID while moving it into a new tab. The Unix
forward test checked ownership, half-close, interruption and resumption.
The timed forward test on snapshot 3930 connected a loopback port to a
Unix socket in the server's private directory. A fixed deadline ended an
active connection. An idle deadline left it connected until both sides
finished. Both policies removed the listener and its server block.
The server tests do not exercise the window's automatic tab cleanup.
A detached audio probe on snapshot 3930 saw both devices starting.
It opened no media stream.

The personal upgrade test used the four release archives in separate
homes. It applied snapshot 3930 over stable, preview and snapshot 3927.
In each run the old server kept its PID while the shell read back a
value saved before the upgrade. After the last session and client left,
the old server stopped on its own. The new one selected API 75 and
retained the host identity and configuration. The test uses a local
release feed and simulates the system installation inventory.

```sh
jato dev test -j 3 --locked --offline -p olo-rex-client --test managed_idle \
  --test-env OLO_REX_UPGRADE_PINS="$builds" \
  -- --ignored --exact verified_personal_upgrade_activates_after_idle --nocapture
```

### Replay a private terminal

Use Linux with Bubblewrap and Python 3. Run as a normal user. Choose a
trusted server from the private builds above. Export the library tests
and the helper into fresh directories on disk.

```sh
scratch=$(mktemp -d /var/tmp/rex-check.XXXXXXXX)
server="$builds/1.1.0-snapshot.3930/rex"
jato dev test -j 3 --locked -p olo-rex --lib --no-run \
  --export-executables "$scratch/tests"
jato dev build -j 3 --locked -p olo-rex-link \
  --export-executables "$scratch/programs"
```

Use the absolute `path` from each JSON report. Set `test_bin` to the library
test executable and `helper` to `olo-rex-link`. Keep the export directories
until you finish. Run the same case with each helper build.

```sh
tools/dev/otalk-rex-replay --test-bin "$test_bin" --server-bin "$server"
tools/dev/otalk-rex-replay --test-bin "$test_bin" --server-bin "$server" --helper "$helper"
tools/dev/otalk-rex-replay --test-bin "$test_bin" --server-bin "$server" --existing input_during_disconnect
```

Each invocation creates a private home under `/var/tmp` and isolates
processes, sockets and network access. It removes the home on exit.
One reader uses the app’s connection loop. A second feeds each terminal
record to the decoder one byte at a time. The test compares their screens
after a resize, a split accent, an alternate screen with a Kitty image
and separate interruptions to data and control. It also checks the
program’s input order and PID, rejects a partial download and verifies
a fresh download through its final status. The runner fails if the
selected test did not run. Use `--help` for the other reconnect cases.

## Open verification

Shared service updates and recovery exercises, device consent,
desktop interactions and direct observations on a clean Mac profile remain
separate obligations. Olo's release service currently has no preview and
snapshot feeds for the desktop. The Rex server channels do not supply
desktop releases. Update requests requiring installation must go through
the desktop's confirmation.
