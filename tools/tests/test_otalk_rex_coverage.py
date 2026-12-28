"""Check the off-line comparisons without a Rex server or a Mac project."""

import contextlib
import io
from pathlib import Path
import runpy
import unittest


CHECK = runpy.run_path(str(Path(__file__).resolve().parents[1] / "dev/otalk-rex-coverage"))


class MacReference(unittest.TestCase):
    def test_descriptions_can_contain_code_and_shortcuts_have_an_order(self):
        rows = {"app.one": {"mac_keys": ["ctrl+a", "ctrl+b"]}}
        row = ('<tr><td><span id="action-one"></span>A <code>value</code></td>'
               '<td><code>app.one</code><span hidden><code>hint</code></span></td>'
               '<td><code>ctrl+a</code>, <code>ctrl+b</code></td></tr>')
        with contextlib.redirect_stdout(io.StringIO()):
            CHECK["compare_mac_page"](rows, "<table>" + row + "</table>")
        for page in (row + row, "", row.replace("app.one", "app.two"), row.replace("ctrl+b", "ctrl+a"),
                     row.replace("<code>app.one</code>", "")):
            with self.subTest(page=page), self.assertRaises(ValueError):
                CHECK["compare_mac_page"](rows, page)

    def test_an_empty_client_or_a_changed_binding_cannot_pass(self):
        rows = {"one": {"arguments": {"key": {"type": "string", "required": True}}, "remaining": "Compare."}}
        schema = dict(type="object", properties={"key": {"type": "string"}}, required=["key"], additionalProperties=False)
        declaration = dict(id="one", provider="editor", supported=True, aliases=[], args=schema)
        action = dict(name="one", kind="client", args=schema)
        report = dict(alternate=True, commands=[declaration], bridge=[], registration=[action])
        legacy = dict(workspace=["one"], bridge=[])
        effective = dict(actions=[], bindings=[dict(action="one", keys=["ctrl+n"], args={"key": "a"})])
        compare = CHECK["compare"]
        self.assertEqual(compare(rows, report, legacy, {"one": action}, effective), ([], []))
        self.assertTrue(compare(rows, report, legacy, {}, effective)[0])
        for args in ({}, {"unknown": "a"}, {"key": 3}, {"key": True}):
            with self.subTest(args=args):
                effective["bindings"][0]["args"] = args
                self.assertTrue(compare(rows, report, legacy, {"one": action}, effective)[0])
