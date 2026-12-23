# Aurora OS 工程化数字基线

本文件只登记当前快照数字；历史读数留在 `BACKLOG.md`，不参与机器门禁。

- 宿主测试：<!-- aurora:metric host_tests -->1321<!-- /aurora:metric -->
- fuzz 目标：<!-- aurora:metric fuzz_targets -->6<!-- /aurora:metric -->
- 静态门禁：<!-- aurora:metric checks -->57<!-- /aurora:metric -->

## 口径

- 宿主测试的包清单以 `tools/gen_baseline_snapshot.py` 的 `PACKAGES` 为唯一来源（当前 25 个包），不计 doctest 与 ignored。**加包必须同时改这里、`s1.yml` 的 `cargo test` 行与 miri 行**——只改其中一处就是"跑了但没进基线"或"基线算了但 CI 没跑"。
- fuzz 每个目标在 CI 中至少运行 600 秒；十分钟冒烟不等于长期无缺陷。
- 静态门禁数量来自 `tools/aurora.py` 的 `do_check` 注册表。
- `docs/baseline-snapshot.json` 是机器可读唯一基线；修改测试或门禁后运行 `python tools/gen_baseline_snapshot.py --write` 显式重生。
- 快照证明“数字与源码一致”，不证明 QEMU、真机或安全目标已经通过。
