"""Check which Olo packages get a live layout test at commit time."""

from pathlib import Path
import subprocess
import unittest


HOOKS = Path(__file__).resolve().parents[1] / "hooks"


class LayoutCoverage(unittest.TestCase):
    def test_both_the_default_and_german_runs_count(self):
        for name in ("crates/kit/src/menu.rs", "apps/preferences/src/main.rs", "apps/weather/src/view.rs"):
            with self.subTest(name=name):
                run = subprocess.run([HOOKS / "lint-covers"], input=name + "\n", text=True)
                self.assertEqual(run.returncode, 0)

    def test_a_document_alone_needs_no_desktop(self):
        run = subprocess.run([HOOKS / "lint-covers"], input="docs/HACKING.md\n", text=True)
        self.assertEqual(run.returncode, 1)
