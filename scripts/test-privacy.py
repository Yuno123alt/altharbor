import json
from pathlib import Path
import runpy
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
recorder = runpy.run_path(str(ROOT / "scripts" / "record-fixture.py"))


class PrivacyTests(unittest.TestCase):
    def test_recording_is_scrubbed_before_save(self):
        user = {"id": 123, "username": "OriginalUser", "displayName": "OriginalUser"}
        data = {
            "headers": {"X-CSRF-Token": ["originalcsrf"], "roblox-machine-id": ["a" * 36]},
            "pairs": [["X-CSRF-Token", "originalcsrf"]],
            "meta": '<meta content="originalcsrf" name="csrf-token">',
            "html": '<head data-machine-id="' + "a" * 36 + '">',
            "comment": "<!-- MachineID: " + "a" * 36 + " -->",
            "annotated": {"x-csrf-token": "<captured originalcsrf>"},
            "author": {"login": "OriginalUser", "id": 123, "url": "https://example.invalid/OriginalUser"},
            "parsed": {"name": "csrf-token", "content": "originalcsrf"},
            "auth": {"name": "authorization", "value": "originalAuth"},
            "set-cookie": ["sample=originalCookie; Secure"],
            "body": json.dumps(user), "users": [user], "userIds": [123],
            "linkCode": "1234567890123456789012345",
            "url": "https://example.invalid/?linkCode=1234567890123456789012345",
        }
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "probe.json"
            recorder["record"](json.dumps(data), path)
            text = path.read_text(encoding="utf-8")
            for sensitive in ["originalcsrf", "OriginalUser", "originalAuth", "originalCookie", "a" * 36, data["linkCode"]]:
                self.assertNotIn(sensitive, text)
            result = json.loads(text)
            token = result["headers"]["X-CSRF-Token"][0]
            self.assertIn(result["headers"]["roblox-machine-id"][0], result["html"])
            self.assertEqual(result["author"]["login"], result["users"][0]["username"])
            self.assertIn(token, result["meta"])
            self.assertEqual(result["pairs"][0][1], token)
            self.assertEqual(result["parsed"]["content"], token)
            self.assertEqual(result["users"][0], json.loads(result["body"]))
            self.assertEqual(result["users"][0]["id"], result["userIds"][0])
            self.assertEqual(result["users"][0]["username"], result["users"][0]["displayName"])
            self.assertTrue(result["url"].endswith(result["linkCode"]))
            self.assertRegex(result["linkCode"], r"^[0-9]{25}$")
            recorder["record"](text, path)
            self.assertEqual(path.read_text(encoding="utf-8"), text)

    def test_cookie_export_warning(self):
        catalogs = sorted((ROOT / "src/i18n/locales").glob("*.json"))
        for catalog in catalogs:
            with self.subTest(language=catalog.stem):
                warning = json.loads(catalog.read_text(encoding="utf-8"))["accounts.exportWarning"]
                self.assertIn("Windows", warning)
                if catalog.stem == "en":
                    for phrase in ("without a password", "10 minutes", "copies", "Machine-written"):
                        self.assertIn(phrase, warning)

    def test_gitignore(self):
        for name in ("target/x", ".env", ".env.local", "a.pem", "a.key", "a.p12", "a.pfx", "a.db", "a.db-wal",
                     "a.db-shm", "a.bak", "a.roalt", "update-token.bin", "AltHarbor-cookies-probe.txt",
                     "AltHarbor-cookies-probe.txt.tmp", "a.altharbor-key.json", "release-out/probe", ".env.example"):
            with self.subTest(name=name):
                result = subprocess.run(["git", "check-ignore", "--no-index", "-q", "--", name], cwd=ROOT)
                self.assertEqual(result.returncode, int(name == ".env.example"))


if __name__ == "__main__":
    unittest.main()
