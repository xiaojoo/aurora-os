"""In-memory evidence mutations for the host CPU frame-time audit."""
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
import unittest
from unittest.mock import patch

import audit_software_frame as audit


def capture():
    lines = ["os,arch,threads,profile,width,height,theme,cursor",
             "windows,x86_64,8,release,1280,800,dark,external",
             "phase,frame,x,y,render_ns,mismatched_pixels,documents_rgb,downloads_rgb"]
    # Large warmups and descending samples distinguish rank, order and inclusion errors.
    for phase, count in (("warmup", 20), ("sample", 200)):
        for n in range(1, count + 1):
            y, color = (168, "171d29") if n % 2 else (203, "272d38")
            ns = 999999 if phase == "warmup" else 201 - n
            lines.append(f"{phase},{n},222,{y},{ns},0,272d38,{color}")
    lines.append("scope,clock,warmup,samples,method,p50_ns,p95_ns,p99_ns")
    lines.append("Desktop::render,Instant,20,200,nearest-rank,100,190,198")
    return lines


class SoftwareFrameTests(unittest.TestCase):
    def run_cli(self, lines):
        out, err = StringIO(), StringIO()
        stream = StringIO("\r\n".join(lines) + "\r\n")
        with patch.object(Path, "open", return_value=stream), redirect_stdout(out), redirect_stderr(err):
            rc = audit.main(["frames.csv"])
        return rc, out.getvalue(), err.getvalue()

    def reject(self, lines, reason):
        rc, out, err = self.run_cli(lines)
        self.assertEqual((rc, out), (1, ""))
        self.assertIn(reason, err)

    def test_nearest_rank_ignores_warmup(self):
        rc, out, err = self.run_cli(capture())
        self.assertEqual((rc, err), (0, ""))
        self.assertIn("warmup=20 samples=200 p50_ns=100 p95_ns=190 p99_ns=198", out)

    def test_missing_warmup_or_sample(self):
        for index in (3, 22, 23, 122, -3):
            with self.subTest(index=index):
                lines = capture()
                del lines[index]
                self.reject(lines, "missing")

    def test_same_side_swap_duplicate_and_wrong_pointer(self):
        lines = capture()
        lines[23], lines[25] = lines[25], lines[23]
        self.reject(lines, "out of order")
        lines = capture()
        lines[25] = lines[23]
        self.reject(lines, "out of order")
        lines = capture()
        lines[24] = lines[24].replace(",222,203,", ",222,168,")
        self.reject(lines, "wrong hover point")

    def test_percentile_mutations_and_changed_raw_time(self):
        for index in (5, 6, 7):
            with self.subTest(index=index):
                lines = capture()
                fields = lines[-1].split(",")
                fields[index] = str(int(fields[index]) + 1)
                lines[-1] = ",".join(fields)
                self.reject(lines, "percentiles disagree")
        lines = capture()
        lines[-3] = lines[-3].replace(",203,1,", ",203,201,")
        self.reject(lines, "percentiles disagree")

    def test_flip_outside_highlight_in_last_frame(self):
        lines = capture()
        lines[-3] = lines[-3].replace(",0,272d38,", ",1,272d38,")
        self.reject(lines, "sample 200: mismatched_pixels=1")

    def test_bad_highlight_or_warmup_pixels(self):
        for index, old, new, reason in ((3, ",0,272d38,", ",1,272d38,", "mismatched_pixels"),
                                        (23, "171d29", "272d38", "highlight"),
                                        (24, "272d38,272d38", "171d29,272d38", "highlight"),
                                        (24, "272d38,272d38", "272d38,171d29", "highlight")):
            with self.subTest(index=index, new=new):
                lines = capture()
                lines[index] = lines[index].replace(old, new)
                self.reject(lines, reason)

    def test_invalid_duration(self):
        for ns in ("", "0", "-1", "1.5", "NaN", "1_000"):
            with self.subTest(ns=ns):
                lines = capture()
                lines[23] = lines[23].replace(",168,200,", f",168,{ns},")
                self.reject(lines, "render_ns")

    def test_wrong_environment_and_scope(self):
        for index, old, new, reason in ((1, "release", "debug", "environment"),
                                        (1, "1280", "1279", "environment"),
                                        (1, "external", "software", "environment"),
                                        (1, "dark", "light", "environment"),
                                        (1, "x86_64", "", "environment"),
                                        (-1, "20,200", "0,220", "count"),
                                        (-1, "nearest-rank", "linear", "method"),
                                        (-1, "Desktop::render", "present", "scope")):
            with self.subTest(old=old):
                lines = capture()
                lines[index] = lines[index].replace(old, new)
                self.reject(lines, reason)

    def test_missing_or_extra_records(self):
        lines = capture()
        self.reject([], "header")
        self.reject(lines[:-1], "scope")
        self.reject(lines + [lines[-1]], "unexpected rows")
        lines[23] += ",trailing"
        self.reject(lines, "sample 1")


if __name__ == "__main__":
    unittest.main()
