"""Test Cargo command selection without building a project or starting a desktop."""

import json
import os
from pathlib import Path
import runpy
import tempfile
import unittest
from unittest.mock import Mock, patch


class StayHome(unittest.TestCase):
    def test_build_uses_the_project_target_and_reads_cargo_artifacts(self):
        root = Path(__file__).resolve().parents[2]
        programs = runpy.run_path(str(root / "tools/dev/stay-home"))["programs"]
        manifest = "tools/helper/Cargo.toml"
        record = dict(reason="compiler-artifact", executable="/target/test",
                      profile=dict(test=True), manifest_path=str(root / manifest),
                      target=dict(kind=["lib"], name="helper"))
        for binary, runner in [("/bin/jato", ["jato", "cargo"]), (None, ["cargo"])]:
            with self.subTest(runner=runner), patch("shutil.which", return_value=binary), patch("subprocess.run") as build:
                build.return_value.returncode = 0
                build.return_value.stdout = json.dumps(record) + "\n"
                found = programs(["helper"], root, manifest)
                self.assertEqual(build.call_args.args[0], [
                    *runner, "test", "--no-run", "--message-format=json", "--manifest-path", manifest, "-p", "helper",
                ])
                self.assertEqual(found, [("tools/helper lib helper", root / "tools/helper", "/target/test")])


class SessionCommands(unittest.TestCase):
    def test_missing_executable_suggests_the_selected_build_or_override(self):
        tool = Path(__file__).resolve().parents[1] / "dev/tsession"
        with tempfile.TemporaryDirectory(dir="/var/tmp") as tmp, patch.dict(os.environ, TSESSION_DIR=tmp, CARGO_TARGET_DIR=tmp):
            os.environ.pop("TSESSION_SESSION_EXE", None)
            for profile, flag in [("debug", ""), ("release", " --release")]:
                os.environ["TSESSION_PROFILE"] = profile
                start = runpy.run_path(str(tool))["start"]
                with patch.dict(start.__globals__, private_bus=Mock(side_effect=AssertionError("A missing program started a bus."))):
                    for binary, runner in [("/bin/jato", "jato cargo"), (None, "cargo")]:
                        with patch("shutil.which", return_value=binary):
                            for opts, package in [([], "app_server"), (["--session"], "olo-session")]:
                                with self.assertRaisesRegex(SystemExit, f"{runner} build{flag} -p {package}"):
                                    start("missing", ["--owner", "none", *opts])
                    with patch.dict(os.environ, TSESSION_SESSION_EXE=f"{tmp}/absent"):
                        with self.assertRaisesRegex(SystemExit, "unset TSESSION_SESSION_EXE"):
                            start("missing", ["--owner", "none", "--session"])
            self.assertFalse((Path(tmp) / "desks/missing").exists())


if __name__ == "__main__":
    unittest.main()
