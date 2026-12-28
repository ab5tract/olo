# Rex for OTalk

The alternate client runs as an installed OTalk app. Preferences ▸
Experimental controls whether OTalk is available. The desktop checks the
complete shipped package before it prepares a terminal profile. A new
package with the same ID, a preview, a private window and a safe launch
get no terminal access.

The editable files in `data/otalk/apps/rex` select the workspace layout,
focus mode, tabs, status line and setup pages. The window keeps the same
terminal view across edits. The Rust host owns the connection, terminal
input, clipboard permissions, device invitations and the target of each
operation. It only tells the program which navigation mode or setup
page to show. Window replies use a handle for the embedded child, which
expires when that view is removed.

## What the checks cover

`actions.jsonl` records the 239 command contracts from Mac Rex 1.0.2,
build 2522, including the 88 settings. `olo-ids.json` records 79 existing
Olo command spellings and 26 bridge IDs from Olo commit `65415b981`.
`checks.jsonl` tracks nine bundle decisions, integration cases, the
server matrix, release checks and ten separate Mac comparison scenarios.
Each line is a JSON object. Keep its ID and argument contract unchanged.
Fill in the location, entry points, check and observed outcome as evidence
arrives. Clear `remaining` only after every part of the row passes.

```sh
tools/dev/otalk-rex-coverage --inventory
```

The inventory verifies the reference fingerprint. To compare the compiled
registry, use a temporary test profile and pass the actual negotiated API
number to the example. The full check also needs the client's live action
list and effective keymap on the same private server.

```sh
jato dev run -j 3 --locked -p olo-rex --example command_report -- 75 > "$scratch/registry.json"
rex -C "$client" actions --json > "$scratch/actions.json"
tools/dev/otalk-rex-coverage --report "$scratch/registry.json" \
  --actions "$scratch/actions.json" --keymap "$scratch/keymap.json"
```

Use the `client.keymap` response payload for `keymap.json`. Compare the
same profile, revision, server configuration and enabled features. Keep
host names, commands, tokens and paths out of committed evidence. The
full check fails while a provider, argument contract or observation is
missing. Registration and key bindings alone cannot verify a command.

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
The server tests do not exercise the window's automatic tab cleanup.
A detached audio probe on snapshot 3930 saw both devices starting.
It opened no media stream.

## Open verification

Process replacement, real update and recovery exercises, device consent,
desktop interactions and direct observations on a clean Mac profile remain
separate obligations. Olo's release service currently has no preview and
snapshot feeds for the desktop. The Rex server channels do not supply
desktop releases. Update requests requiring installation must go through
the desktop's confirmation.
