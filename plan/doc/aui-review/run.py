"""Run the standalone host probe offline. Cargo outputs stay in a temporary directory."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def main():
    here = Path(__file__).resolve().parent
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", type=Path, default=here.parents[1] / "aurora-os")
    parser.add_argument(
        "--verify", action="store_true",
        help="Check the current AUI contracts. Omit to reproduce historical observations.",
    )
    parser.add_argument("--ppm", type=Path, help="Save the synthetic browser frame for inspection.")
    parser.add_argument("--samples", type=Path, help="Export the desktop, editor and clip test frames.")
    args = parser.parse_args()
    root = args.repo.resolve()
    if args.verify:
        subprocess.run(
            [sys.executable, "-B", "tools/gen_aui_ui_font.py", "--check-coverage"],
            cwd=root, check=True,
        )
    crates = ("app", "compositor", "core", "desktop", "editor", "ime", "render", "text", "widgets")
    with tempfile.TemporaryDirectory(prefix="aui-review-") as scratch:
        temp = Path(scratch)
        manifest = temp / "Cargo.toml"
        deps = []
        for name in crates:
            path = (root / "crates" / f"aui-{name}").as_posix()
            deps.append(f'aui-{name} = {{ path = {json.dumps(path, ensure_ascii=False)} }}')
        manifest.write_text(
            '[package]\nname = "aui-review"\nversion = "0.1.0"\nedition = "2021"\n'
            'publish = false\n\n[workspace]\n\n[features]\nverify = []\n\n[dependencies]\n'
            + "\n".join(deps) + "\n",
            encoding="utf-8",
        )
        (temp / "src").mkdir()
        (temp / "src" / "main.rs").write_bytes((here / "probe.rs").read_bytes())
        env = dict(os.environ, CARGO_TARGET_DIR=str(temp / "target"))
        env.pop("AUI_REVIEW_PPM", None)
        env.pop("AUI_REVIEW_SAMPLES", None)
        if args.ppm:
            env["AUI_REVIEW_PPM"] = str(args.ppm.resolve())
        if args.samples:
            args.samples.mkdir(parents=True, exist_ok=True)
            env["AUI_REVIEW_SAMPLES"] = str(args.samples.resolve())
        cmd = ["cargo", "run", "--offline", "--quiet", "--release", "--manifest-path", str(manifest)]
        if args.verify:
            cmd += ["--features", "verify"]
        subprocess.run(cmd, cwd=root, env=env, check=True)


if __name__ == "__main__":
    main()
