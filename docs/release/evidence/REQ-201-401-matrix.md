# 判定矩阵证据（REQ-201 / REQ-401 未达成）

状态：**未达成**。本文件是这两条的**可复算入口**，不是通过证据。
它存在的原因是：原先两行 evidence 都指向 `build/s7h-matrix.log`，而 `build/` 被
`.gitignore:3` 挡着、**git 里 0 个文件** —— 那份"证据"在任何一次新检出上都不存在，
只有本机恰好留着它时才显得绿。门禁 `check-release-evidence` 第 5 条现在会咬这一点。

## 怎么复算

```
# 125 行整链（需要冻结树 + 专用机时；本机要 source .tools/env.sh）
python tools/aurora.py test

# 单档探针（快，但只覆盖该档自己的判定行）
python tools/aurora.py run --features fat32-probe,handles
```

产物是 `build/run-<序号>.log` 与整链的判定表汇总。**这些产物本身不进版本库**
（`.gitignore` 的 `/build/`），所以引用"某一跑的日志"做证据，等于引用一个不存在的东西；
要让证据可复核，必须写**命令 + 当时的读数 + 日期**，由复核者自己跑出来对账。

## 当前读数（**不是通过**）

| 项 | 读数 | 来源 |
|---|---|---|
| 判定表行数 | **125** | `tools/aurora.py` 的 `do_test` 的 `rows` 块 |
| 最近一次完整整链 | **108 符合 / 17 不符合** | `build/a5-matrix.log`（2026-12-12 03:25，head `a49512c`，51 分钟，未跟踪） |
| 上一次（对照） | 96 符合 / 29 不符合 | `build/a3-matrix.log`（2026-12-11 04:19，head `26c5f1b`） |
| 静态门禁 | **55/55** | `python tools/aurora.py check` |

## 29 条不符合的逐族分类（脚本分类，不是人读）

来源 `build/a3-matrix.log`（12-11 04:19）。按 期望值 × 实际值 分五族：

| 族 | 条数 | 形态 | 处置方向 |
|---|---|---|---|
| A | 5 | HANG，期望 PASS | 用跑批器 next 行点名，不用静态列表 |
| B | 3 | CONTENT-MISMATCH，期望 PASS | 核外对账不过，先查量具 |
| C | 14 | FAIL(35)，期望 PASS | 真红，成因在串口里 |
| D | 1 | PASS(rc=35)，期望 PASS(rc=33) | 判定值对、退出码不对 |
| F | 6 | 负样本没咬（4 CONTENT-MISMATCH + 2 HANG） | 该红的没红对，比正向红更危险 |

这份分类不说明今天 HEAD 的读数：它是 12-11 那一跑。整链必须重跑才算数；
它的用途是「重跑时知道该盯哪 29 条」。

**29 条不符合里就包含这两条要的东西**：`S5 init服务监督与Pipe产品闭环`、
`AuroraFS /aurora只读产品闭环` 都在不符合列。所以这两条**不能勾**，也不该指向任何"看起来通过"的日志。

## REQ-201 还缺什么

BusyBox core applets / HTTP 服务 / C 与 Rust hello 的整链通过。单档读数不等于整链。
**2026-12-20 更新**：当前 127 行整链（build/test-grind6fix-full-1.log，head 6e80b9d）里
`S5 init服务监督与Pipe产品闭环` 已 PASS；本条仍未勾，因为证据页尚未按当前链逐行复核、
结论未经人工验收（见文末补记）。

## REQ-401 还缺什么

AuroraFS 的 COW / 校验 / 双 metadata / 快照 / 副本与 scrub。**已交付的部分有判据**
（ADR-281/292/293/294/295/340…）。**2026-12-20 更新**：`/aurora` 只读产品闭环那一行在
当前整链已 PASS（见文末补记）；仍缺的是默认 POSIX 持久语义（提交点在 close 非 write，
fsync@98 已接但默认路径不调用）、rename/truncate/mkdir 内核入口号、并发挂载与快照持久化
（以 `docs/KNOWN-LIMITATIONS.md` §4.1/§4.2 现行文本为准）。

## 2026-12-20 补记（当前读数，head 6e80b9d）

上文「当前读数」表是 2026-12-12 的历史快照，保留不删。当前读数：

| 项 | 读数 | 来源 |
|---|---|---|
| 判定表行数 | **127** | `tools/aurora.py` 的 `do_test` |
| 最近一次完整整链（TCG） | **126 符合 / 1 不符合** | `build/test-grind6fix-full-1.log`（2026-12-20，head `6e80b9d`，未跟踪） |
| 唯一红行 | `变体用时偏离中位数`（block-notify,fault-notify-panic-fatal 用时 ~17.5s vs 基线 ~4.9s） | 同上；定因进行中，未归因前不得宣称修复 |
| S5 init服务监督与Pipe产品闭环 | **PASS(rc=33)** | 同上 |
| AuroraFS /aurora只读产品闭环 | **PASS(rc=33)** | 同上 |
| 静态门禁 | **57/57** | `build/check-syzfix-1.log`（2026-12-20） |

注意：整链唯一红行是**计时回归**，不是功能 FAIL；但 REQ-302/303 的验收口径包含它，
所以 REQ-201/401 的复核也要等这条红行定因后一并进行。本补记不改变任何勾选状态。
