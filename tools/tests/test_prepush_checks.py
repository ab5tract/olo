"""Check pre-push selection, dev builds and checkout locking without compiling."""

from contextlib import chdir, contextmanager
from unittest.mock import patch
import json
import os
import runpy
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
import unittest


HOOKS = Path(__file__).resolve().parents[1] / "hooks"
WAIT = 15
CHECK = """\
import os
from pathlib import Path
import subprocess
import sys

control = Path(os.environ["CHECK_CONTROL"])
action = os.environ["CHECK_ACTION"]
if action == "hold":
    (control / "entered").touch()
    sys.exit(0 if sys.stdin.read(1) == "!" else 1)
if action == "fail":
    sys.exit(42)
if action == "child":
    subprocess.Popen(
        [sys.executable, "-c", '''
from pathlib import Path
import sys
import time

control = Path(sys.argv[1])
(control / "child-started").touch()
deadline = time.monotonic() + 30
while not (control / "child-stop").exists() and time.monotonic() < deadline:
    time.sleep(0.01)
(control / "child-done").touch()
''', str(control)],
        stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        close_fds=False,
    )
"""
LEGACY = """\
#!/bin/bash
set -euo pipefail
prepush_tree=$OLO_PREPUSH_TREE
in_use="$prepush_tree.in-use"
exec 9>> "$in_use"
flock 9
holder=$(cat "$in_use")
if [ -n "$holder" ] && [ "$holder" != "$$" ] && grep -qs prepush-checks "/proc/$holder/cmdline"; then
    exit 1
fi
echo "$$" > "$in_use"
flock -u 9
exec 9>&-
trap '[ "$(cat "$in_use" 2> /dev/null)" = "$$" ] && rm -f "$in_use"' EXIT
tree=$(tools/hooks/checkout-at "$1" "$prepush_tree")
cd "$tree"
/usr/bin/python3 tools/dev/carried-build-check
"""


class SelectionTests(unittest.TestCase):
    def test_preferences_checks_every_pane_that_uses_the_changed_module(self):
        push = runpy.run_path(HOOKS.parent / "dev/prepush")
        specs = push["LINT"]["apps"]("")
        panes = {s[0] for s in specs if s[0].startswith("prefs:")}

        def selected(file):
            return push["windows"](["apps/preferences/src/" + file], specs, {})

        for file in ("panel.rs", "form.rs", "main.rs", "lib.rs", "unmapped.rs"):
            with self.subTest(file=file):
                self.assertEqual(selected(file), panes)
        for file, expected in [
            ("security_keys.rs", {"prefs:security"}),
            ("ai.rs", {"prefs:ai", "prefs:mail:assistant", "prefs:calendar:assistant", "prefs:weather", "prefs:pool", "prefs:screens"}),
            ("default_apps.rs", {"prefs:tracker:default-apps", "prefs:styled-edit:default-apps", "prefs:viewer", "prefs:chrome:default-apps"}),
            ("power.rs", {"prefs:power", "prefs:gpus", "prefs:doctor:power"}),
            ("workspaces.rs", {"prefs:workspaces", "prefs:backgrounds"}),
            ("integrations/buttons.rs", {"prefs:mail", "prefs:calendar", "prefs:security", "prefs:terminal:github"}),
            ("screensaver.rs", {"prefs:screensaver"}),
        ]:
            with self.subTest(file=file):
                self.assertLessEqual(expected, selected(file))
                self.assertLess(selected(file), panes)

    def test_a_changed_helper_invalidates_only_entries_that_run_it(self):
        lint = runpy.run_path(HOOKS.parent / "dev/ui-lint")
        specs = lint["apps"]("")
        signature = lint["signature"]
        changed = set()
        signature.__globals__["stamp"] = lambda path: "new" if Path(path).name in changed else "old"

        def signed(spec):
            return signature(spec, "1280x800", "1", False)

        deskcalc = next(s for s in specs if s[0] == "DeskCalc")
        unchanged = signed(deskcalc)
        for helper, name in [("dnf-fake", "OS Updates"), ("olo-screen", "Armada's Screens")]:
            spec = next(s for s in specs if s[0] == name)
            self.assertIn(helper, lint["programs_for"](spec))
            old = signed(spec)
            changed.add(helper)
            self.assertNotEqual(old, signed(spec))
            self.assertEqual(unchanged, signed(deskcalc))

    def test_shared_changes_add_the_smoke_set_and_keep_the_changed_apps(self):
        push = runpy.run_path(HOOKS.parent / "dev/prepush")
        specs = push["LINT"]["apps"]("")
        owners = push["BUILD"]["owners"]()
        expected = {"Deskbar", "Terminal", "Tracker", "StyledEdit", "Armada", "prefs:display", "DeskCalc"}
        selected = push["windows"](["crates/kit/src/menu.rs", "apps/weather/src/main.rs"], specs, owners)
        self.assertEqual(selected, expected | {"Weather"})
        for spec in specs:
            for program in push["LINT"]["programs_for"](spec):
                self.assertIn(program, owners)
        self.assertLessEqual(push["REST"], owners.keys())
        armada = next(s for s in specs if s[0] == "Armada")
        self.assertLessEqual({"oa", "olo-armadad"}, set(push["LINT"]["programs_for"](armada)))
        terminal = next(s for s in specs if s[0] == "Terminal")
        self.assertIn("olo-termd", push["LINT"]["programs_for"](terminal))
        self.assertIn("olo-termd", push["REST"])

    def test_the_rest_samples_share_one_short_wait(self):
        wait = runpy.run_path(HOOKS.parent / "dev/rest-check")["wait_for_room"]
        wait.__globals__["processors_short"] = lambda: 100
        with patch("time.sleep") as sleep:
            wait("title")
            wait("widget")
        self.assertLessEqual(sum(c.args[0] for c in sleep.call_args_list), 15)

    def test_cargo_is_the_fallback_when_jato_is_absent(self):
        build = runpy.run_path(HOOKS.parent / "dev/dev-build")
        artifact = dict(reason="compiler-artifact", executable="/build/example")
        result = subprocess.CompletedProcess([], 0, stdout=json.dumps(artifact))
        with patch("shutil.which", return_value=None), patch("subprocess.run", return_value=result) as run:
            self.assertEqual(build["artifacts"](["test", "--no-run"]), [artifact])
        self.assertEqual(run.call_args.args[0], ["cargo", "test", "--no-run", "--message-format=json"])

    def test_passwords_and_preferences_tests_use_optimized_dependencies(self):
        build = runpy.run_path(HOOKS.parent / "dev/dev-build")
        result = subprocess.CompletedProcess([], 0, stdout="")
        for jato, args, needed in [
            ("jato", ["test", "--no-run", "-p", "olo-passwords"], True),
            ("jato", ["test", "--no-run", "-p", "olo-preferences"], True),
            ("jato", ["test", "--no-run", "--workspace"], True),
            ("jato", ["test", "--no-run", "--workspace", "--manifest-path", "Cargo.toml"], True),
            ("jato", ["test", "--no-run", "--workspace", "--manifest-path=tools/helper/Cargo.toml"], False),
            ("jato", ["test", "--no-run", "--package=olo-passwords"], True),
            ("jato", ["test", "--no-run", "--package=olo-preferences"], True),
            ("jato", ["test", "--no-run", "-p", "olo-crash"], False),
            ("jato", ["build", "-p", "olo-passwords"], False),
            (None, ["test", "--no-run", "-p", "olo-passwords"], False),
        ]:
            with patch("shutil.which", return_value=jato), patch("subprocess.run", return_value=result) as run:
                build["artifacts"](args)
            with self.subTest(args=args, jato=jato):
                self.assertEqual("--cargo-profile" in run.call_args.args[0], needed)


class DevBuildTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.target = self.root / "target"
        self.enterContext(patch.dict(os.environ, {"CARGO_TARGET_DIR": str(self.target)}, clear=True))
        self.build = runpy.run_path(HOOKS.parent / "dev/dev-build")

    def compile(self, jato, profile, *args):
        def compiler(cmd, cwd, env, **kwargs):
            self.assertEqual(cmd[:2] if jato else cmd[:1], ["jato", "dev"] if jato else ["cargo"])
            self.assertNotIn("--target-dir", cmd)
            target = Path((env or os.environ)["CARGO_TARGET_DIR"])
            if profile == "release":
                self.assertEqual(target, self.target / "dev-opt-target")
            folder = self.root / "managed" if profile == "jato-dev" else target
            exe = folder / profile / "demo"
            exe.parent.mkdir(parents=True, exist_ok=True)
            exe.write_text(profile)
            exe.chmod(0o755)
            artifact = dict(reason="compiler-artifact", executable=str(exe), target=dict(kind=["bin"]))
            return subprocess.CompletedProcess(cmd, 0, stdout=json.dumps(artifact))

        with patch("shutil.which", return_value=jato), patch("subprocess.run", side_effect=compiler), \
                patch("sys.argv", ["dev-build", "-p", "demo", *args]), patch("builtins.print") as output:
            self.build["main"]()
        return Path(output.call_args.args[0])

    def test_switching_builder_selects_the_last_successful_profile(self):
        for jato, profile in [("jato", "jato-dev"), (None, "debug"), ("jato", "jato-dev"), ("jato", "debug")]:
            with self.subTest(jato=jato, profile=profile):
                self.assertEqual(self.compile(jato, profile), self.target / profile)
                self.assertEqual(self.build["bin_dir"](), self.target / profile)
                self.assertEqual(runpy.run_path(HOOKS.parent / "dev/tsession")["PROFILE"], profile)
                with patch("sys.argv", ["ui-lint", "--dev"]):
                    self.assertEqual(runpy.run_path(HOOKS.parent / "dev/ui-lint")["PROFILE"], profile)
        with patch.dict(os.environ, {"TSESSION_PROFILE": "jato-dev"}):
            self.assertEqual(self.build["bin_dir"](), self.target / "jato-dev")

    def test_armada_runs_the_daemon_from_its_own_build(self):
        live = runpy.run_path(HOOKS.parent / "dev/armada-live")
        new = self.root / "fresh build"
        old = self.target / "jato-dev"
        for folder in (new, old):
            folder.mkdir(parents=True)
            for name in ("oa", "olo-armadad"):
                (folder / name).write_text(folder.name)
        run = live["Run"]("trial", root=self.root)
        stub = self.root / "tools/dev/dev-build"
        stub.parent.mkdir(parents=True)
        stub.write_text('#!/bin/sh\nprintf "%s\\n" "$PWD/fresh build"\n')
        stub.chmod(0o755)
        with patch.dict(run.build.__globals__, REPO=self.root, tree_now=lambda _: ("abc", 0), dev_bin=lambda: old):
            run.build(None, False)
        self.assertEqual((run.bin / "olo-armadad").read_text(), new.name)

    def test_optimized_build_never_writes_the_desktops_release_folder(self):
        for jato, flags in [(None, ("--profile", "release")), ("jato", ("--profile=release",)), (None, ("--release",)),
                            (None, ("-r",)), (None, ("-qr",)), (None, ("--profile", "bench")), ("jato", ("--profile=bench",)),
                            ("jato", ("--target-dir", str(self.target), "--profile", "release"))]:
            with self.subTest(jato=jato, flags=flags):
                self.assertEqual(self.compile(jato, "release", *flags), self.target / "dev-opt")
                self.assertFalse((self.target / "release").exists())
                self.assertEqual((self.target / "dev-opt/demo").read_text(), "release")

    def test_an_unexpected_release_artifact_stays_out_of_the_watched_folder(self):
        program = self.root / "managed/release/demo"
        program.parent.mkdir(parents=True)
        program.write_text("optimized")
        artifact = dict(executable=str(program), target=dict(kind=["bin"]))
        with patch.dict(self.build["main"].__globals__, artifacts=lambda *a, **kw: [artifact]), \
                patch("sys.argv", ["dev-build", "-p", "demo"]), patch("builtins.print") as output:
            self.build["main"]()
        self.assertFalse((self.target / "release").exists())
        self.assertEqual(Path(output.call_args.args[0]), self.target / "dev-opt")

    def test_short_option_values_and_arguments_after_double_dash_are_not_flags(self):
        for args in [("-pserver",), ("-Ftrace",), ("--", "-qr"), ("--", "--profile", "bench")]:
            with self.subTest(args=args):
                self.assertEqual(self.compile(None, "debug", *args), self.target / "debug")

    def test_a_kept_executable_has_its_own_timestamp(self):
        src, dest = self.root / "program", self.target / "program"
        src.touch(mode=0o755)
        before = src.stat().st_mtime_ns
        self.build["keep"](src, dest)
        os.utime(dest, (1, 1))
        self.assertFalse(src.samefile(dest))
        self.assertEqual(src.stat().st_mtime_ns, before)
        self.assertTrue(os.access(dest, os.X_OK))


class StayHomeTests(unittest.TestCase):
    def test_each_program_gets_only_its_own_shared_library(self):
        stay = runpy.run_path(HOOKS.parent / "dev/stay-home")
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        repo = root / "checkout"
        (repo / "tools/dev").mkdir(parents=True)
        shutil.copyfile(HOOKS.parent / "dev/dev-build", repo / "tools/dev/dev-build")
        library = root / "libraries/libmodule.so"
        library.parent.mkdir()
        library.write_text("module")
        # The library is outside both the checkout and the test's target.
        output = root / "target/jato-dev/build/tests/out"
        output.mkdir(parents=True)
        messages = []
        for name in ("module", "other"):
            folder = repo / name
            folder.mkdir()
            exe = output / name
            exe.write_text('''#!/usr/bin/python3 -I
import os
from pathlib import Path
if Path.cwd().name == "module":
    lib = Path(os.environ["OLO_TEST_CDYLIB"])
    assert lib.read_text() == "module"
    if Path("/usr/bin/bwrap").exists():
        assert os.statvfs(lib).f_flag & os.ST_RDONLY
else:
    assert "OLO_TEST_CDYLIB" not in os.environ
''')
            exe.chmod(0o700)
            messages.append(dict(reason="compiler-artifact", manifest_path=str(folder / "Cargo.toml"),
                                 target=dict(kind=["test"], name=name), profile=dict(test=True), executable=str(exe)))
        messages.append(dict(reason="compiler-artifact", manifest_path=str(repo / "module/Cargo.toml"),
                             target=dict(kind=["cdylib", "rlib"]), profile=dict(test=False), executable=None, filenames=[str(library)]))
        result = subprocess.CompletedProcess([], 0, stdout="\n".join(map(json.dumps, messages)))
        with patch.dict(os.environ, OLO_TEST_CDYLIB=str(root / "stale.so")):
            with patch("subprocess.run", return_value=result):
                found = stay["programs"](["module", "other"], repo)
            self.assertEqual(len(found), 2)
            for populated in (False, True):
                with self.subTest(populated=populated):
                    if populated and not Path("/usr/bin/bwrap").exists():
                        self.skipTest("populated homes need bwrap")
                    self.assertEqual(stay["check"](found, repo=repo if populated else None), ({}, [], []))


class PrepushChecksTests(unittest.TestCase):
    def setUp(self):
        scratch = os.environ.get("TMPDIR")
        if not scratch or Path(scratch).resolve().is_relative_to("/tmp"):
            self.skipTest("Set TMPDIR to a scratch directory on disk")
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory(dir=scratch, prefix="prepush-test-"))).resolve()
        self.repo = self.root / "repo"
        self.repo.mkdir()
        self.tree = self.root / "checkout space"
        self.control = self.root / "control"
        self.control.mkdir()
        self.env = {key: value for key, value in os.environ.items() if not key.startswith("GIT_")}
        self.env.update(GIT_CONFIG_GLOBAL="/dev/null", GIT_CONFIG_NOSYSTEM="1", CHECK_CONTROL=str(self.control))
        self.git("init", "-q")
        self.git("config", "user.email", "test@example.invalid")
        self.git("config", "user.name", "Pre-push test")
        hooks = self.repo / "tools/hooks"
        hooks.mkdir(parents=True)
        for script in ("prepush-checks", "checkout-at"):
            shutil.copy2(HOOKS / script, hooks)
        legacy = hooks / "legacy-prepush-checks"
        legacy.write_text(LEGACY, encoding="utf-8")
        legacy.chmod(0o755)
        check = self.repo / "tools/dev/carried-build-check"
        check.parent.mkdir()
        check.write_text(CHECK, encoding="utf-8")
        self.base = self.commit("Base")
        check.write_text(CHECK + "# First check\n", encoding="utf-8")
        self.first = self.commit("First")
        check.write_text(CHECK + "# Second check\n", encoding="utf-8")
        self.second = self.commit("Second")

    def git(self, *args):
        return subprocess.run(
            ("git", *args), cwd=self.repo, env=self.env, timeout=WAIT,
            check=True, capture_output=True, text=True,
        ).stdout.strip()

    def commit(self, title):
        self.git("add", ".")
        self.git("commit", "-qm", title)
        return self.git("rev-parse", "HEAD")

    def run_check(self, path, commit=None, action="pass"):
        return subprocess.run(
            ("tools/hooks/prepush-checks", commit or self.first, self.base),
            cwd=self.repo, env=dict(self.env, OLO_PREPUSH_TREE=str(path), CHECK_ACTION=action),
            stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=WAIT,
        )

    def wait_for(self, marker):
        deadline = time.monotonic() + WAIT
        while not marker.exists():
            if time.monotonic() >= deadline:
                self.fail(f"Timed out waiting for {marker.name}")
            time.sleep(0.01)

    @contextmanager
    def holding(self, path, hook="prepush-checks", **env):
        first = subprocess.Popen(
            (f"tools/hooks/{hook}", self.first, self.base), cwd=self.repo,
            env=dict(self.env, OLO_PREPUSH_TREE=str(path), CHECK_ACTION="hold", **env),
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
        )
        try:
            self.wait_for(self.control / "entered")
            yield
        finally:
            try:
                _, error = first.communicate("!", timeout=WAIT)
            except subprocess.TimeoutExpired:
                first.kill()
                first.communicate(timeout=WAIT)
                raise
        self.assertEqual(first.returncode, 0, error)

    def assert_refused(self, path):
        second = self.run_check(path, self.second)
        self.assertNotEqual(second.returncode, 0, second.stderr)
        self.assertNotIn("checking the host programs", second.stderr)
        return second.stderr

    def flock_wrapper(self, commands):
        binary = self.root / "bin"
        binary.mkdir()
        flock = binary / "flock"
        flock.write_text(
            "#!/bin/bash\nset -eu\n" + commands + '\nexec "$REAL_FLOCK" "$@"\n',
            encoding="utf-8",
        )
        flock.chmod(0o755)
        path = self.env["PATH"]
        return {"PATH": f"{binary}:{path}", "REAL_FLOCK": shutil.which("flock", path=path)}

    def assert_exclusive(self, first_path, second_path):
        initial = self.run_check(self.tree, self.second)
        self.assertEqual(initial.returncode, 0, initial.stderr)
        (self.tree / "discard-me").touch()
        with self.holding(first_path):
            self.assertFalse((self.tree / "discard-me").exists())
            self.assertIn("another run", self.assert_refused(second_path))
            self.assertEqual(self.git("-C", str(self.tree), "rev-parse", "HEAD"), self.first)

    def test_a_single_kit_helper_has_an_app_caller(self):
        path = "crates/kit/src/helper.rs"
        file = self.repo / path
        file.parent.mkdir(parents=True)
        file.write_text("pub fn sample() -> bool {\n    true\n}\n")
        owner = self.repo / "apps/one/src/main.rs"
        owner.parent.mkdir(parents=True)
        owner.write_text("fn main() { sample(); }\n")
        base = self.commit("Helper")
        file.write_text("pub fn sample() -> bool {\n    false\n}\n")
        tip = self.commit("Change only the body")
        helper = runpy.run_path(HOOKS.parent / "dev/prepush")["helper_users"]
        with chdir(self.repo):
            self.assertEqual(helper(base, tip, [path]), {"apps/one/src/main.rs"})
        (file.parent / "other.rs").write_text("fn other() { sample(); }\n")
        shared = self.commit("A shared caller")
        with chdir(self.repo):
            self.assertFalse(helper(base, shared, [path]))

    def test_catalog_escapes_match_rust_literals_and_unknown_keys_get_smoke_coverage(self):
        push = runpy.run_path(HOOKS.parent / "dev/prepush")
        words = self.repo / "data/words/de.txt"
        words.parent.mkdir(parents=True)
        source = self.repo / "apps/preferences/src/screensaver.rs"
        source.parent.mkdir(parents=True)
        source.write_text(r'fn pane() { tr("Fade now when\nmouse is here"); }' + "\n")
        other = source.with_name("keyboard.rs")
        other.write_text(r'fn pane() { tr("The \"key\" is \\"); }' + "\n")
        words.write_text('Fade now when\\nmouse is here\nAlt\n\nThe "key" is \\\nAlt\n')
        base = self.commit("Escapes")
        words.write_text(words.read_text().replace("Alt", "Neu"))
        changed = self.commit("Two new translations")
        with chdir(self.repo):
            paths, missing = push["translated"](base, changed)
            self.assertFalse(missing)
            self.assertIn("apps/preferences/src/screensaver.rs", paths)
            self.assertIn("apps/preferences/src/keyboard.rs", paths)

    def test_the_push_builds_only_changed_windows_and_catalog_users(self):
        dev = self.repo / "tools/dev"
        for name in ("dev-build", "prepush"):
            source = HOOKS.parent / "dev" / name
            shutil.copy2(source, dev)
        (self.repo / "Cargo.toml").write_text('[workspace]\nmembers = ["apps/*", "crates/*"]\n')
        (dev / "ui-lint").write_text("""\
import json, os, sys

def apps(home):
    return [("DeskCalc" if i == 2 else f"App{i}", [f"app{i}"], {}, False) for i in range(106)]

def programs_for(spec):
    return [spec[1][0], "olo-app-server", "olo-fakesound"]

if __name__ == "__main__":
    if "--list" in sys.argv:
        print(*(s[0] for s in apps("")), sep="\\n")
    elif "--person-screens" not in sys.argv:
        assert os.environ["TSESSION_PROFILE"] == "jato-dev"
        assert os.environ["TSESSION_TARGET"].endswith("/private/target")
        assert not os.environ.get("WAYLAND_DISPLAY")
        with open(os.environ["CHECK_CONTROL"] + "/runs", "a") as log:
            print(json.dumps(sys.argv[1:]), file=log)
""")
        for folder, program in [("crates/server", "olo-app-server"), ("crates/sound", "olo-fakesound"),
                                ("crates/bus", "olo-bus"), *((f"apps/app{i}", f"app{i}") for i in range(3))]:
            path = self.repo / folder
            (path / "src").mkdir(parents=True)
            (path / "Cargo.toml").write_text(f'[package]\nname = "{program}"\n')
            (path / "src/main.rs").write_text(f'fn main() {{ tr("Word {program}"); }}\n')
        words = self.repo / "data/words/de.txt"
        words.parent.mkdir(parents=True)
        words.write_text("Word app1\nEins\n\nWord app2\nZwei\n")
        self.base = self.commit("Catalog")
        (self.repo / "apps/app0/src/main.rs").write_text("fn main() {}\n")
        words.write_text("Word app1\nEinmal\n\nWord app2\nZwei\n")
        tip = self.commit("Change an app and a different app's translation")
        stub = self.control / "jato"
        stub.write_text("""\
#!/usr/bin/python3
import json, os, sys
from pathlib import Path
args = sys.argv[1:]
for key in ("OLO_ARMADAD_SKIP", "OLO_DISKBACKUP_HOST_SKIP", "OLO_POOL_HOST_SKIP", "OLO_REX_LINK_SKIP"):
    assert os.environ[key] == "1"
Path(os.environ["CHECK_CONTROL"], "build").write_text(" ".join(args))
for i, arg in enumerate(args):
    if arg == "--bin":
        name = args[i + 1]
        path = Path.cwd() / "private/target/jato-dev" / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.touch(mode=0o755)
        print(json.dumps(dict(reason="compiler-artifact", executable=str(path),
                              profile=dict(test=False), target=dict(name=name, kind=["bin"]))))
""")
        stub.chmod(0o755)
        self.env["PATH"] = str(self.control) + ":" + self.env["PATH"]
        result = self.run_check(self.tree, tip)
        self.assertEqual(result.returncode, 0, result.stderr)
        build = (self.control / "build").read_text()
        runs = [json.loads(line) for line in (self.control / "runs").read_text().splitlines()]
        print(build, runs, flush=True)
        self.assertEqual(len(runs), 4)
        for run in reversed(runs):
            wanted = {"app0", "app1"} if "de" in run else {"app0"}
            picked = {a.lower() for a in run if a.lower().startswith("app")}
            self.assertEqual(picked, wanted, f"{build}, {run} (an empty selection runs all 106)")
            self.assertIn("--dev", run)
            self.assertIn("--jobs", run)
            self.assertIn("--no-room-wait", run)
        self.assertTrue(build.startswith("dev build "), build)
        self.assertNotIn("--workspace", build)
        self.assertNotIn("--release", build)
        self.assertEqual({a for a in build.split() if a.startswith("app")}, {"app0", "app1"})
        self.assertEqual(build.split().count("-p"), 5)
        self.assertEqual(build.split().count("--bin"), 5)

        # A catalog comment beside an app change adds no windows. A change
        # with no caller or app of its own still gets a German smoke run.
        words.write_text("# German\nWord app1\nEins\n\nWord app2\nZwei\n")
        self.assertEqual(self.run_check(self.tree, self.commit("App and catalog comment")).returncode, 0)
        self.assertNotIn("app2", (self.control / "build").read_text())
        self.base = self.git("rev-parse", "HEAD")
        words.write_text(words.read_text() + "\nDynamic\nDynamisch\n")
        (self.control / "runs").write_text("")
        self.assertEqual(self.run_check(self.tree, self.commit("Catalog only")).returncode, 0)
        german, = (self.control / "runs").read_text().splitlines()
        self.assertIn("DeskCalc", json.loads(german))
        self.assertIn("de", json.loads(german))

        self.base = self.git("rev-parse", "HEAD")
        words.write_text(words.read_text().replace("Eins", "Einmal").replace("Dynamisch", "Anders"))
        (self.control / "runs").write_text("")
        self.assertEqual(self.run_check(self.tree, self.commit("Literal and dynamic keys")).returncode, 0)
        german, = (self.control / "runs").read_text().splitlines()
        self.assertIn("App1", json.loads(german))
        self.assertIn("DeskCalc", json.loads(german))

        self.base = self.git("rev-parse", "HEAD")
        words.rename(words.with_name("moved.txt"))
        (self.control / "runs").write_text("")
        self.assertEqual(self.run_check(self.tree, self.commit("Move the catalog")).returncode, 0)
        german, = (self.control / "runs").read_text().splitlines()
        self.assertIn("App1", json.loads(german))

    def test_a_busy_machine_cannot_hold_the_lint_for_minutes(self):
        lint = runpy.run_path(HOOKS.parent / "dev/ui-lint")
        waits = []
        for _ in range(3):
            lint["wait_for_room"]("test", short=lambda: 100, sleep=waits.append)
        self.assertLessEqual(sum(waits), 15)

    def test_checkout_clean_cannot_unlock_a_run_using_trailing_slashes(self):
        path = f"{self.tree}///"
        self.assert_exclusive(path, path)

    def test_symlink_and_relative_paths_share_the_checkout_lock(self):
        alias = self.root / "alias"
        alias.symlink_to(self.tree, target_is_directory=True)
        self.assert_exclusive("../alias", self.tree)

    def test_the_lock_inode_survives_success_and_failure(self):
        self.tree = self.root / "missing parent" / "tree"
        lock = self.tree.with_suffix(".in-use")
        first = self.run_check(self.tree)
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertTrue(lock.is_file(), "The lock disappeared when the check ended")
        inode = lock.stat().st_ino
        unchanged = self.tree / "tools/hooks/checkout-at"
        original = unchanged.stat()
        failed = self.run_check(self.tree, action="fail")
        self.assertEqual(failed.returncode, 42, failed.stderr)
        self.assertEqual(lock.stat().st_ino, inode)
        again = self.run_check(self.tree, self.second)
        self.assertEqual(again.returncode, 0, again.stderr)
        self.assertEqual(lock.stat().st_ino, inode)
        self.assertEqual(self.git("-C", str(self.tree), "rev-parse", "HEAD"), self.second)
        self.assertTrue(os.path.samestat(unchanged.stat(), original))
        self.assertEqual(unchanged.stat().st_mtime_ns, original.st_mtime_ns)

    def test_rejecting_an_attached_checkout_preserves_lock_file_bytes(self):
        for hard_link in (False, True):
            with self.subTest(hard_link=hard_link):
                name = f"attached-{hard_link}"
                attached = self.root / name
                self.git("worktree", "add", "-qb", name, str(attached), self.first)
                lock = attached.with_suffix(".in-use")
                data = b"keep this text\n"
                if hard_link:
                    sentinel = self.root / "sentinel"
                    sentinel.write_bytes(data)
                    lock.hardlink_to(sentinel)
                else:
                    lock.write_bytes(data)
                self.assert_refused(attached)
                self.assertEqual(lock.read_bytes(), data)
                if hard_link:
                    self.assertEqual(sentinel.read_bytes(), data)
                    self.assertTrue(lock.samefile(sentinel))

    def test_unfamiliar_lock_contents_refuse_a_valid_checkout_without_changes(self):
        self.git("worktree", "add", "--detach", "-q", str(self.tree), self.first)
        lock = self.tree.with_suffix(".in-use")
        for data in (b"keep this text\n", b"123", b"123\n456\n", b"123\n\0", b"1" * 24 + b"\n"):
            with self.subTest(data=data):
                lock.write_bytes(data)
                result = self.run_check(self.tree, self.second)
                self.assertEqual(lock.read_bytes(), data, result.stderr)
                self.assertEqual(self.git("-C", str(self.tree), "rev-parse", "HEAD"), self.first)
                self.assertNotEqual(result.returncode, 0, result.stderr)
                self.assertIn("lock", result.stderr)

    def test_a_dead_legacy_pid_survives_a_successful_check(self):
        lock = self.tree.with_suffix(".in-use")
        data = b"2147483647\n"
        lock.write_bytes(data)
        result = self.run_check(self.tree)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(lock.read_bytes(), data)

    def test_a_background_child_cannot_keep_the_checkout_locked(self):
        try:
            first = self.run_check(self.tree, action="child")
            self.assertEqual(first.returncode, 0, first.stderr)
            self.wait_for(self.control / "child-started")
            second = self.run_check(self.tree, self.second)
            self.assertEqual(second.returncode, 0, second.stderr)
            self.assertFalse((self.control / "child-done").exists())
        finally:
            (self.control / "child-stop").touch()
            if (self.control / "child-started").exists():
                self.wait_for(self.control / "child-done")

    def test_refuses_a_checkout_used_by_the_legacy_hook(self):
        with self.holding(self.tree, "legacy-prepush-checks"):
            self.assertIn("another run", self.assert_refused(self.tree))
            self.assertEqual(self.git("-C", str(self.tree), "rev-parse", "HEAD"), self.first)

    def test_legacy_hook_waits_for_the_current_hook_to_exit(self):
        self.tree.with_suffix(".in-use").write_bytes(b"2147483647\n")
        env = self.flock_wrapper("""\
if [ "$*" = 9 ]; then
    if "$REAL_FLOCK" -n "$@"; then
        : > "$CHECK_CONTROL/legacy-lock-was-free"
    fi
    : > "$CHECK_CONTROL/legacy-tried"
fi
""")
        legacy = None
        try:
            with self.holding(self.tree):
                legacy = subprocess.Popen(
                    ("tools/hooks/legacy-prepush-checks", self.second, self.base), cwd=self.repo,
                    env=self.env | env | {"OLO_PREPUSH_TREE": str(self.tree), "CHECK_ACTION": "pass"},
                    stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                )
                self.wait_for(self.control / "legacy-tried")
                self.assertFalse((self.control / "legacy-lock-was-free").exists())
                self.assertEqual(self.git("-C", str(self.tree), "rev-parse", "HEAD"), self.first)
        finally:
            if legacy is not None:
                try:
                    _, error = legacy.communicate(timeout=WAIT)
                except subprocess.TimeoutExpired:
                    legacy.kill()
                    legacy.communicate(timeout=WAIT)
                    raise
        self.assertEqual(legacy.returncode, 0, error)
        self.assertEqual(self.git("-C", str(self.tree), "rev-parse", "HEAD"), self.second)

    def test_reopens_a_lock_replaced_after_opening_it(self):
        env = self.flock_wrapper("""\
if [ "${*: -1}" = 9 ] && [ ! -e "$CHECK_CONTROL/old-lock" ]; then
    mv -- "$OLO_PREPUSH_TREE.in-use" "$CHECK_CONTROL/old-lock"
    : > "$OLO_PREPUSH_TREE.in-use"
fi
""")
        with self.holding(self.tree, **env):
            self.assertTrue((self.control / "old-lock").is_file())
            self.assertIn("another run", self.assert_refused(self.tree))
            self.assertEqual(self.git("-C", str(self.tree), "rev-parse", "HEAD"), self.first)

    def test_outer_check_cannot_clean_an_active_inner_checkout_lock(self):
        self.git("worktree", "add", "--detach", "-q", str(self.tree), self.first)
        inner = self.tree / "inner"
        self.git("worktree", "add", "--detach", "-q", str(inner), self.first)
        with self.holding(inner, "legacy-prepush-checks"):
            lock = inner.with_suffix(".in-use")
            inode = lock.stat().st_ino
            outer = self.run_check(self.tree, self.second)
            self.assertTrue(lock.is_file(), f"The outer check removed the inner lock\n{outer.stderr}")
            self.assertEqual(lock.stat().st_ino, inode)
            self.assertNotEqual(outer.returncode, 0, outer.stderr)
            self.assert_refused(inner)
            self.assertEqual(self.git("-C", str(inner), "rev-parse", "HEAD"), self.first)

    def test_can_check_inside_the_invoking_repo_but_not_inside_another_worktree(self):
        result = self.run_check("scratch/tree")
        self.assertEqual(result.returncode, 0, result.stderr)
        outer = self.repo / "scratch/tree"
        inner = outer / "inner"
        self.assert_refused(inner)
        self.assertFalse(inner.exists())

    def test_reuses_a_checkout_with_relative_git_metadata(self):
        self.git("config", "worktree.useRelativePaths", "true")
        path = "scratch/tree"
        first = self.run_check(path)
        self.assertEqual(first.returncode, 0, first.stderr)
        tree = self.repo / path
        gitdir = self.git("-C", str(tree), "rev-parse", "--absolute-git-dir")
        self.assertFalse(Path((Path(gitdir) / "gitdir").read_text().rstrip("\n")).is_absolute())
        second = self.run_check(path, self.second)
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertEqual(self.git("-C", str(tree), "rev-parse", "HEAD"), self.second)

    def assert_checkout_copy_refused(self):
        self.git("worktree", "add", "--detach", "-q", str(self.tree), self.first)
        copy = self.root / "copied checkout"
        shutil.copytree(self.tree, copy)
        carried = self.tree / "tools/dev/carried-build-check"
        carried.write_text(CHECK + "# Staged by the original checkout\n", encoding="utf-8")
        self.git("-C", str(self.tree), "add", str(carried))
        staged = self.git("-C", str(self.tree), "write-tree")
        result = self.run_check(copy, self.second)
        self.assertEqual(self.git("-C", str(self.tree), "rev-parse", "HEAD"), self.first, result.stderr)
        self.assertEqual(self.git("-C", str(self.tree), "write-tree"), staged)
        self.assertNotEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("checking the host programs", result.stderr)
        self.assertFalse(copy.with_suffix(".in-use").exists())

    def test_a_copied_gitfile_cannot_change_the_original_checkout(self):
        self.assert_checkout_copy_refused()

    def test_a_copied_relative_gitfile_cannot_change_the_original_checkout(self):
        self.git("config", "worktree.useRelativePaths", "true")
        self.assert_checkout_copy_refused()

    def test_rejects_paths_that_are_not_a_checkout_of_its_own(self):
        occupied = self.root / "file"
        occupied.touch()
        broken = self.root / "broken-worktree"
        broken.mkdir()
        (broken / ".git").write_text("invalid gitfile\n", encoding="utf-8")
        attached = self.root / "attached"
        self.git("worktree", "add", "-qb", "attached", str(attached), self.second)
        foreign = self.root / "other-repo"
        self.git("clone", "-q", "--no-hardlinks", str(self.repo), str(foreign))
        foreign_tree = self.root / "other-worktree"
        self.git("-C", str(foreign), "worktree", "add", "--detach", "-q", str(foreign_tree), self.second)
        sentinel = self.repo / "keep-me"
        sentinel.touch()
        (attached / sentinel.name).touch()
        for path in ("/", ".", ".git", occupied, broken, attached, foreign_tree):
            with self.subTest(path=path):
                result = self.run_check(path)
                self.assertNotEqual(result.returncode, 0, result.stderr)
                self.assertIn("pre-push:", result.stderr)
                self.assertNotIn("checking the host programs", result.stderr)
                self.assertTrue(sentinel.exists())
                self.assertTrue((attached / sentinel.name).exists())
                if isinstance(path, Path):
                    self.assertFalse(path.with_suffix(".in-use").exists())
        self.assertEqual(self.git("rev-parse", "HEAD"), self.second)


if __name__ == "__main__":
    unittest.main()
