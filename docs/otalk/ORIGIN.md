# Source copied into otalk

Olo took a one-time snapshot of selected source at Ply3 commit
`44f113d2d5f41a76bd4e0f88e95b8c889780f796`. The snapshot came from Git
objects, with no files from the working directory. It lives outside this
repository during the import. Olo builds, tests and maintains its own
copies. There is no tracking branch, synchronization step, external checkout
or runtime dependency on Ply3.

The [MIT notice](../../data/otalk/LICENSE-Ply3) accompanies the code and
must accompany packages containing it.

| Original path | Olo destination | What we keep |
| --- | --- | --- |
| `crates/ply-lang/src` | `crates/otalk-lang/src` | Parser, types, access analysis, diagnostics, source locations and bytecode |
| `crates/ply-spec/src` | `crates/otalk-spec/src` | Rules, editable values, comparisons and line identity |
| `crates/ply-store/src` | `crates/otalk-store/src` | Versioned data, record validation, snapshots, undo, lenses and permissions |

The local manifests depend on Olo packages and ordinary Rust libraries.
The source suffix is `.otalk`. Where a test needs a program, keep the
fixture beside the test, with artificial records. The original desktop,
renderer, agent connector, user profiles, session recordings, downloaded
engines, typefaces, binaries and applications stay out of the import.
Record additional copied units here as they land. Review destinations
and their tests together.
