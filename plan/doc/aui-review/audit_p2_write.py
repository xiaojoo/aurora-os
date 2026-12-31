"""Audit the P2 comparison and composition races, their controls and the 43-frame baseline."""

import re

import audit_p2_stay as stay
import p2_stay
import p2_write


# Each failure must follow a particular service event, before the next hold.
CONTROLS = {
    "busy": ("start", "窗口服务误提交写入中帧"),
    "compare": ("busy", "窗口服务误提交比较拼接帧"),
    "a": ("recover-compare", "窗口服务误提交 A 拼接帧"),
    "b": ("recover-a", "窗口服务误提交 B 拼接帧"),
}
_MUTATIONS = {
    "busy": ("0x41, 0xf6, 0xc0, 0x01,", "0x41, 0xf6, 0xc0, 0x00,"),
    "compare": ("0x4d, 0x39, 0xd0,", "0x4d, 0x39, 0xc0,"),
    "a": ("0x4d, 0x39, 0xc2,", "0x4d, 0x39, 0xd2,"),
    "b": ("0x4d, 0x39, 0xcb,", "0x4d, 0x39, 0xdb,"),
}


def check_mutation(path, name):
    file = "kernel/src/ktests/display/surface_pair/clients/write.rs"
    stay.check_single_edit(path, name, file, *_MUTATIONS[name])


def check_control(log, name, reference):
    stage, reason = CONTROLS[name]
    # The normal run has already passed the serial and pixel checks. Keep all
    # earlier service events and require two writer and three service mappings.
    expected = stay._prefix(reference, "done") + ["surface_map: 段数=2 块数=5"] * 5
    marker = stage if stage in ("start", "busy") else f"frame={stage}"
    for event in re.findall(stay.live._INFO + r"(aui-write: .*)$", reference, re.M):
        expected.append(event)
        if event.startswith(f"aui-write: {marker} "):
            return stay.check_failure(log, name, stage, reason, expected)
    raise ValueError(f"missing reference stage {stage}")


def _trial(path, log):
    p2_stay.verify(path, log)
    if path.name == "baseline":
        if "aui-write:" in log:
            raise ValueError("baseline: unexpected write trial")
        return p2_stay.PRELUDES, 43
    p2_write.verify(path, log)
    if path.name == "shots-1":
        # Compare the original 43 frames and 3 device captures across builds.
        # The shared series audit already checks both repeats against shots-1.
        stay.check_screenshots(path.parent / "baseline", p2_stay.PRELUDES, 43, path)
    return p2_write.PRELUDES, 49


def audit_runs(root, aurora, images):
    return stay.audit_series(root, aurora, images, controls=CONTROLS, mutation=check_mutation,
                             control_log=check_control, trial=_trial)


def audit(root, aurora, images=None):
    return stay.audit_archive(root, aurora, images, audit_runs)


if __name__ == "__main__":
    stay.cli(__doc__, audit)
