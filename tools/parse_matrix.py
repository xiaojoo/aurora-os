
# -*- coding: utf-8 -*-
"""Parse a matrix log -> family table. Reusable for any build/aN-matrix.log."""
import re, sys, collections

def parse(path):
    rows, bad = [], []
    with open(path, "rb") as f:
        for raw in f:
            ln = raw.decode("utf-8", "replace").rstrip("\r\n")
            if "-> 符合" in ln or "-> 不符合" in ln:
                m = re.match(r"\s*(.+?)\s*:\s*(\S+)\(rc=(-?\d+)\)\s*期望\s*(\S+)\(rc=(-?\d+)\)", ln)
                if not m:
                    continue
                r = dict(name=m.group(1).strip(), got=m.group(2), grc=int(m.group(3)),
                         want=m.group(4), wrc=int(m.group(5)),
                         ok=("-> 符合" in ln))
                rows.append(r)
                if not r["ok"]:
                    bad.append(r)
    return rows, bad

def family(r):
    if r["want"] == "FAIL":
        return "F 负样本没咬" if r["got"] != "FAIL" or r["grc"] != 35 else "OK-负样本"
    if r["got"] == "HANG":
        return "A HANG"
    if r["got"] == "CONTENT-MISMATCH":
        return "B CONTENT-MISMATCH"
    if r["got"] == "FAIL":
        return "C FAIL(35)"
    if r["got"] == r["want"] and r["grc"] != r["wrc"]:
        return "D 值同码异"
    return "E 其它"

if __name__ == "__main__":
    path = sys.argv[1]
    rows, bad = parse(path)
    print("rows:", len(rows), "mismatch:", len(bad))
    c = collections.Counter(family(r) for r in bad)
    for k in sorted(c):
        print("  %-22s %d" % (k, c[k]))
    print()
    for r in bad:
        print("  [%s] %-34s got=%s(rc=%d) want=%s(rc=%d)" % (
            family(r), r["name"], r["got"], r["grc"], r["want"], r["wrc"]))
