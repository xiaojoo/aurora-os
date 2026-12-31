"""Run without network, QEMU or downloaded packages."""
from hashlib import sha256
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import virgl_version as v


class VersionTests(unittest.TestCase):
    def test_wire_and_feature_version(self):
        wire = (v.HERE / "virgl-wire.txt").read_bytes()
        self.assertEqual(len(v.capabilities(wire)), 1716)
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            v.capabilities(wire[:-1])
        for index, offset in ((2, 0), (4, 0), (4, 556)):
            lines = wire.decode().splitlines()
            request, reply = lines[index].split()
            data = bytearray.fromhex(reply)
            data[24 + offset] ^= 1
            lines[index] = request + " " + data.hex()
            changed = ("\n".join(lines) + "\n").encode()
            with patch.dict(v.LOCK, wire_sha256=sha256(changed).hexdigest()):
                with self.assertRaisesRegex(ValueError, "layout"):
                    v.capabilities(changed)

    def test_module_location_content_and_package_are_all_required(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            files = [root / name for name in v.LOCK["windows"]]
            hashes = {}
            for path in files:
                content = path.name.encode()
                path.write_bytes(content)
                hashes[path.name] = sha256(content).hexdigest()
            exe = root / "qemu-system-x86_64.exe"
            dll = root / v.DLL
            data = dll.read_bytes()
            other = root / "elsewhere" / v.DLL
            with patch.dict(v.LOCK, windows=hashes):
                v.verify_modules(exe, files, data)
                with self.assertRaisesRegex(ValueError, "module path"):
                    v.verify_modules(dll, files, data)
                for bad in ([p for p in files if p != dll], files + [other], [other], []):
                    with self.assertRaisesRegex(ValueError, "module path"):
                        v.verify_modules(exe, bad, data)
                with self.assertRaisesRegex(ValueError, "package"):
                    v.verify_modules(exe, files, b"other")
                for path in files:
                    original = path.read_bytes()
                    path.write_bytes(original + b"!")
                    with self.assertRaisesRegex(ValueError, "SHA-256"):
                        v.verify_modules(exe, files, data)
                    path.write_bytes(original)

    def test_wrong_tag_or_recipe_rejected_before_unpacking(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for tag, commit, message in (("0.0.0", v.LOCK["commit"], "tag"),
                                         (v.VERSION, "unknown", "tag"),
                                         (v.VERSION, v.LOCK["commit"], "PKGBUILD")):
                (root / "release-tag.json").write_text(json.dumps(dict(name=tag, commit=dict(id=commit))))
                (root / "PKGBUILD").write_bytes(b"wrong recipe")
                with self.assertRaisesRegex(ValueError, message):
                    v.sources(root)
