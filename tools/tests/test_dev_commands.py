"""Test Cargo command selection without building a project or starting a desktop."""

import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest
from unittest.mock import Mock, patch


class TestRunners(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(dir="/var/tmp")
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.tools = Path(__file__).resolve().parents[1] / "dev"
        (self.root / "Cargo.toml").write_text('[package]\nname = "demo"\n')
        (self.root / "target").mkdir()

    def commands(self, tool, args, jato, phases=((),)):
        # Only the stand-ins are on PATH. A release run records the test
        # program on disk, so let the driver stand in for that file too.
        log = self.root / "commands"
        log.write_text("")
        driver = self.root / ("jato" if jato else "cargo")
        driver.write_text('''#!/bin/sh
[ -z "$JATO_LOG$JATO_CACHE_TESTS" ] || exit 2
echo "${0##*/} $*" >> commands
case "$*" in
    *--no-run) echo "Executable unittests lib.rs ($0)" ;;
    *) echo "test demo ... ok" ;;
esac
''')
        driver.chmod(0o700)
        try:
            env = {"PATH": str(self.root), "CARGO_TARGET_DIR": "target"}
            for phase in phases:
                run = subprocess.run([sys.executable, tool, *args, *phase], cwd=self.root, env=env, capture_output=True, text=True)
                self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
            return log.read_text().splitlines()
        finally:
            driver.unlink()

    def test_races_run_only_the_selected_package_with_output(self):
        tool = self.root / "tools/dev/race-tests"
        tool.parent.mkdir(parents=True)
        shutil.copyfile(self.tools / tool.name, tool)
        (self.root / "lib.rs").write_text('#[ignore = "race: writes"]\nfn save() {}\n')
        other = self.root / "other"
        other.mkdir()
        (other / "Cargo.toml").write_text('[package]\nname = "other"\n')
        (other / "lib.rs").write_text('#[ignore = "race: reads"]\nfn load() {}\n')
        for jato, runner in [(True, "jato dev test --cargo-profile"), (False, "cargo test")]:
            self.assertEqual(self.commands(tool, ["demo"], jato), [f"{runner} -p demo save -- --ignored --nocapture"])

    def test_release_suite_builds_then_runs_live_in_the_same_profile(self):
        git = self.root / "git"
        git.write_text("#!/bin/sh\nexit 0\n")
        git.chmod(0o700)
        for jato, runner in [(True, "jato cargo test"), (False, "cargo test")]:
            for flags, phases in [([], [[]]), (["--release"], [["--build-only"], ["--run-only"]])]:
                prefix = " ".join([runner, *flags, "--workspace"])
                self.assertEqual(self.commands(self.tools / "test-budget", ["--repo", self.root, *flags], jato, phases), [
                    f"{prefix} --no-run",
                    f"{prefix} --no-fail-fast -- -Z unstable-options --report-time",
                ])

    def test_carried_check_runs_the_executable_reported_by_the_build(self):
        def intercept(args, **kwargs):
            if "--manifest-path" not in args:
                raise InterruptedError
            manifest = args[args.index("--manifest-path") + 1]
            messages = []
            for target in tomllib.loads(manifest.read_text())["bin"]:
                exe = self.root / target["name"]
                exe.touch()
                messages.append(json.dumps(dict(reason="compiler-artifact", target=target, executable=str(exe))))
            return subprocess.CompletedProcess(args, 0, stdout="\n".join(messages))

        for binary, runner in [("/bin/jato", ["jato", "dev", "build", "--cargo-profile"]), (None, ["cargo", "build"])]:
            with patch.dict(os.environ, TMPDIR=str(self.root)), patch("shutil.which", return_value=binary), patch("subprocess.run", side_effect=intercept) as run:
                with self.assertRaises(InterruptedError):
                    runpy.run_path(str(self.tools / "carried-build-check"))
                build, start = run.call_args_list
                manifest = Path(build.kwargs["env"]["CARGO_TARGET_DIR"]).parent / "Cargo.toml"
                self.assertEqual(build.args[0], [*runner, "--manifest-path", manifest, "--message-format=json-render-diagnostics"])
                self.assertEqual(Path(start.args[0][0]), self.root / "olo-token-pool")


class StayHome(unittest.TestCase):
    def test_populated_home_binds_the_test_executables_own_tmp(self):
        tool = Path(__file__).resolve().parents[1] / "dev/stay-home"
        populated = runpy.run_path(str(tool))["populated"]
        with tempfile.TemporaryDirectory(dir="/var/tmp") as tmp, patch.dict(os.environ, CARGO_TARGET_DIR="unrelated"):
            repo = Path(tmp)
            target = repo / "managed"
            (target / "tmp").mkdir(parents=True)
            for layout in ["deps", "build/helper/hash/out"]:
                home = repo / layout
                home.mkdir(parents=True)
                exe = target / "debug" / layout / "demo"
                command, env = populated(repo, repo, str(exe), home)
                self.assertEqual(env["CARGO_TARGET_TMPDIR"], str(target / "tmp"))
                self.assertIn(target / "tmp", command)

    def test_build_uses_the_project_target_and_reads_cargo_artifacts(self):
        root = Path(__file__).resolve().parents[2]
        programs = runpy.run_path(str(root / "tools/dev/stay-home"))["programs"]
        manifest = "tools/helper/Cargo.toml"
        record = dict(reason="compiler-artifact", executable="/target/test",
                      profile=dict(test=True), manifest_path=str(root / manifest),
                      target=dict(kind=["lib"], name="helper"))
        for binary, runner in [("/bin/jato", ["jato", "dev", "test", "--cargo-profile"]), (None, ["cargo", "test"])]:
            with self.subTest(runner=runner), patch("shutil.which", return_value=binary), patch("subprocess.run") as build:
                build.return_value.returncode = 0
                build.return_value.stdout = json.dumps(record) + "\n"
                found = programs(["helper"], root, manifest)
                self.assertEqual(build.call_args.args[0], [
                    *runner, "--no-run", "--message-format=json", "--manifest-path", manifest, "-p", "helper",
                ])
                self.assertEqual(found, [("tools/helper lib helper", root / "tools/helper", "/target/test")])


class SessionCommands(unittest.TestCase):
    def test_lint_and_session_suggest_the_selected_build_or_override(self):
        tools = Path(__file__).resolve().parents[1] / "dev"
        with tempfile.TemporaryDirectory(dir="/var/tmp") as tmp, patch.dict(os.environ, TSESSION_DIR=tmp, CARGO_TARGET_DIR=tmp):
            os.environ.pop("TSESSION_SESSION_EXE", None)
            for profile, jato, cargo in [
                ("debug", "jato dev build --cargo-profile", "cargo build"),
                ("release", "jato dev build --profile release", "cargo build --release"),
            ]:
                os.environ["TSESSION_PROFILE"] = profile
                start = runpy.run_path(str(tools / "tsession"))["start"]
                with patch.object(sys, "argv", ["ui-lint", "--dev"] if profile == "debug" else ["ui-lint"]):
                    build_line = runpy.run_path(str(tools / "ui-lint"))["build_line"]
                with patch.dict(start.__globals__, private_bus=Mock(side_effect=AssertionError("A missing program started a bus."))):
                    for binary, runner in [("/bin/jato", jato), (None, cargo)]:
                        with patch("shutil.which", return_value=binary):
                            extra = (f" --message-format=json-render-diagnostics. Set CARGO_TARGET_DIR to the directory above "
                                     f"{profile} in the reported executable path") if binary else ""
                            self.assertEqual(build_line(["olo-app-server", "olo-fakesound"]), f"{runner} -p app_server -p olo-fakesound{extra}")
                            for opts, package in [([], "app_server"), (["--session"], "olo-session")]:
                                with self.assertRaises(SystemExit) as stopped:
                                    start("missing", ["--owner", "none", *opts])
                                self.assertIn(f"{runner} -p {package}{extra}.", str(stopped.exception))
                    with patch.dict(os.environ, TSESSION_SESSION_EXE=f"{tmp}/absent"):
                        with self.assertRaisesRegex(SystemExit, "unset TSESSION_SESSION_EXE"):
                            start("missing", ["--owner", "none", "--session"])
            self.assertFalse((Path(tmp) / "desks/missing").exists())


if __name__ == "__main__":
    unittest.main()
