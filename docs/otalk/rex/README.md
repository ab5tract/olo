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
| `preferences.otalk` | Page groups, search terms, help and editors for 88 settings |
| `themes.otalk` | Palette source, RGB and HSL controls, swatches, preview, undo and discard |
| `hosts.otalk` | Available tools, guidance and recovery steps for each connection state |

The Rust provider keeps a live terminal surface across edits. It shares
the protocol, rendering, input and command handlers with the native
client. It binds a menu item to a known operation and checks its current
target when invoked. The app receives coarse host state, setup and
navigation events. Credentials, terminal contents and raw connections
stay outside the VM.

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
user-defined arguments. Keep
host names, commands, tokens and paths out of committed evidence. The
full check fails while a provider, argument contract or observation is
missing. Registration and key bindings alone cannot verify a command.

## Local automation

The following example reads the active session of the client already
running in `$profile`. Send one JSON object on standard input. The CLI
limits the request to 64 KiB and waits up to 150 seconds for the provider.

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

Inspect the response to a batch before retrying. A rejected operation
can follow completed ones. Quitting the caller cancels pending approval.
Closing the window releases the automation socket even when the process
stays alive to serve copied text.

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

To reproduce, place each trusted executable at
`$builds/VERSION/rex`. Use an absolute path on disk. Each case creates
its own home, server, socket and network namespace with Bubblewrap.

```sh
jato dev test -j 3 --locked -p olo-rex-client --test live \
  --test-env OLO_REX_TEST_BUILDS="$builds" --test-env OLO_REX_TEST_DIR="$scratch" \
  -- --ignored --exact negotiated_server_matrix --nocapture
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

## Open verification

Shared service updates and recovery exercises, device consent,
desktop interactions and direct observations on a clean Mac profile remain
separate obligations. Olo's release service currently has no preview and
snapshot feeds for the desktop. The Rex server channels do not supply
desktop releases. Update requests requiring installation must go through
the desktop's confirmation.
