#!/usr/bin/env python3
from __future__ import annotations

import importlib.util
import json
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("sbom_convert", ROOT / "tools" / "sbom_convert.py")
assert SPEC is not None and SPEC.loader is not None
sbom_convert = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(sbom_convert)


class SbomConvertTests(unittest.TestCase):
    def setUp(self) -> None:
        self.data = {
            "format": "aurora-sbom-v1",
            "packages": [{"name": "aurora-kernel", "version": "0.0.0", "license": "", "source": "workspace"}],
            "source_packages": [{"name": "musl", "version": "1.2.5", "license": "MIT", "source": "https://musl.libc.org/releases/musl-1.2.5.tar.gz", "sha256": "a" * 64}],
        }

    def test_spdx_and_cyclonedx_shapes(self) -> None:
        spdx = sbom_convert.to_spdx(self.data)
        cdx = sbom_convert.to_cyclonedx(self.data)
        self.assertEqual(spdx["spdxVersion"], "SPDX-2.3")
        self.assertEqual(spdx["packages"][0]["licenseDeclared"], "NOASSERTION")
        self.assertEqual(cdx["bomFormat"], "CycloneDX")
        self.assertEqual(cdx["specVersion"], "1.6")
        self.assertEqual(len(cdx["components"]), 2)

    def test_output_is_deterministic(self) -> None:
        self.assertEqual(sbom_convert.to_spdx(self.data), sbom_convert.to_spdx(self.data))
        self.assertEqual(sbom_convert.to_cyclonedx(self.data), sbom_convert.to_cyclonedx(self.data))

    def test_missing_name_is_rejected(self) -> None:
        bad = {**self.data, "packages": [{"version": "1"}]}
        with self.assertRaises(sbom_convert.SbomError):
            sbom_convert.to_spdx(bad)

    def test_unknown_format_is_rejected(self) -> None:
        with self.assertRaises(sbom_convert.SbomError):
            sbom_convert.convert(self.data, "html")

    def test_cli_writes_json(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / "sbom.json"
            output = Path(directory) / "spdx.json"
            source.write_text(json.dumps(self.data), encoding="utf-8")
            self.assertEqual(sbom_convert.main([str(source), "--format", "spdx", "--output", str(output)]), 0)
            self.assertEqual(json.loads(output.read_text(encoding="utf-8"))["spdxVersion"], "SPDX-2.3")


if __name__ == "__main__":
    unittest.main()
