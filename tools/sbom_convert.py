#!/usr/bin/env python3
"""Convert Aurora's SBOM to deterministic SPDX 2.3 and CycloneDX 1.6 JSON."""
from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
import uuid
from pathlib import Path

CREATED = "1970-01-01T00:00:00Z"


class SbomError(ValueError):
    pass


def load_sbom(path: Path) -> dict:
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        raise SbomError(f"cannot read SBOM: {error}") from error
    if not isinstance(data, dict) or data.get("format") != "aurora-sbom-v1":
        raise SbomError("unsupported SBOM format")
    return data


def components(data: dict) -> list[dict]:
    packages = data.get("packages", []) + data.get("source_packages", [])
    if not isinstance(packages, list) or not packages:
        raise SbomError("SBOM has no packages")
    result = []
    for package in packages:
        if not isinstance(package, dict):
            raise SbomError("package entry must be an object")
        name = package.get("name")
        version = package.get("version")
        if not isinstance(name, str) or not name or not isinstance(version, str) or not version:
            raise SbomError("package name and version are required")
        result.append(package)
    return result


def digest(data: dict) -> str:
    return hashlib.sha256(json.dumps(data, sort_keys=True, separators=(",", ":")).encode("utf-8")).hexdigest()


def safe_id(value: str) -> str:
    cleaned = re.sub(r"[^A-Za-z0-9.-]+", "-", value).strip("-")
    return cleaned or "package"


def to_spdx(data: dict) -> dict:
    sha = digest(data)
    packages = []
    for package in components(data):
        name = package["name"]
        version = package["version"]
        declared = package.get("license") or "NOASSERTION"
        source = package.get("source") or "NOASSERTION"
        entry = {
            "SPDXID": f"SPDXRef-Package-{safe_id(name)}",
            "name": name,
            "versionInfo": version,
            "downloadLocation": source,
            "filesAnalyzed": False,
            "licenseConcluded": "NOASSERTION",
            "licenseDeclared": declared,
            "copyrightText": "NOASSERTION",
        }
        if package.get("sha256"):
            entry["checksums"] = [{"algorithm": "SHA256", "checksumValue": package["sha256"]}]
        packages.append(entry)
    return {
        "spdxVersion": "SPDX-2.3",
        "dataLicense": "CC0-1.0",
        "SPDXID": "SPDXRef-DOCUMENT",
        "name": "Aurora OS SBOM",
        "documentNamespace": f"urn:aurora:spdx:{sha}",
        "creationInfo": {"creators": ["Tool: aurora-sbom-convert"], "created": CREATED},
        "packages": packages,
    }


def to_cyclonedx(data: dict) -> dict:
    sha = digest(data)
    entries = []
    for package in components(data):
        name = package["name"]
        version = package["version"]
        declared = package.get("license") or "NOASSERTION"
        entry = {
            "type": "library",
            "bom-ref": f"pkg:generic/{safe_id(name)}@{version}",
            "name": name,
            "version": version,
            "licenses": [{"license": {"name": declared}}],
        }
        if package.get("sha256"):
            entry["hashes"] = [{"alg": "SHA-256", "content": package["sha256"]}]
        if package.get("source"):
            entry["externalReferences"] = [{"type": "distribution", "url": package["source"]}]
        entries.append(entry)
    return {
        "bomFormat": "CycloneDX",
        "specVersion": "1.6",
        "serialNumber": f"urn:uuid:{uuid.UUID(bytes=bytes.fromhex(sha[:32]), version=5)}",
        "version": 1,
        "metadata": {"timestamp": CREATED, "tools": [{"vendor": "Aurora", "name": "aurora-sbom-convert"}]},
        "components": entries,
    }


def convert(data: dict, output_format: str) -> dict:
    if output_format == "spdx":
        return to_spdx(data)
    if output_format == "cyclonedx":
        return to_cyclonedx(data)
    raise SbomError(f"unknown format {output_format!r}")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("input", type=Path)
    parser.add_argument("--format", choices=("spdx", "cyclonedx"), required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args(argv)
    try:
        result = convert(load_sbom(args.input), args.format)
    except SbomError as error:
        print(f"sbom-convert: {error}", file=sys.stderr)
        return 1
    args.output.write_text(json.dumps(result, indent=2, sort_keys=True) + "\n", encoding="utf-8",
                           newline="\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
