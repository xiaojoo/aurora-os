# ADR-347：服务单元解析层拆出 host-svc-unit

状态：**已采纳**（2026-12-05 使用者裁决；依据一次实测的链接失败与拆后复验）
关联：ADR-269（S5c 服务监督纯函数层）、ADR-179（大数组改运行时分配）、
服务器版开发文档 WP-7（`docs/design/服务器版完整化开发文档-整理稿.md` §10.2）与 §7.4 的核对注；
`user/init`（静态链接，`. = 0x100000000`）；`user/svcprobe`。

> 写作纪律：已采纳 ADR 与有测试证据的事实优先于本文的目标设计。每条结论标「实测」或「推断」。

## 背景

服务器版文档 §10.2 要求服务单元支持 `needs`（依赖）与 `[budget] mem_mib/cpu_pct`（资源预算）。
§7.4 的核对注已经指出：`host-svc::parse_unit` 只认 5 个键，**未知键与段头都直接 Err**，
所以"声明已存在、只是没执行"是不成立的——字段本身要先加。

把三组键加进 `crates/host-svc` 之后，**实测**得到链接失败：

~~~text
rust-lld: error: libhost_svc-....rlib(...):(function host_svc::parse_unit: .text...parse_unit+0x4ad):
relocation R_X86_64_32S out of range: 4294987952 is not in [-2147483648, 2147483647];
references section '.rodata._RNvCsfMrpgbaVyWu_8host_svc10parse_unit'
~~~

4294987952 = `0x100000000 + 偏移`——正是 `user/init/link.ld` 里的镜像基址 4 GiB。
也就是说：`parse_unit` 自己那段 `.rodata`（panic `Location`、跳转表之类）被**32 位绝对重定位**引用了。

两次规避尝试（都是实测）：

1. 把函数体里的 `dup` 闭包改成自由函数 `dup_key`；
2. 把函数体整体包进 `#[inline(never)] fn parse_unit_worker`。

**两次都失败，失败形态完全一样**：报错里的函数名从 `parse_unit` 换成 `parse_unit_worker`，
地址一个字没动（仍是 4294987952）。这否掉了"某个调用点的问题"这个解释——
膨胀的是那个函数自己的一段 `.rodata`，换名字挪不走。

## 决策

**把"单元文件解析"整块拆成独立 crate `crates/host-svc-unit`，`host-svc` 原样重导出。**

- 搬到新 crate 的：`NAME_MAX`/`EXEC_MAX`/`BACKOFF_MAX`/`RING_MAX`/`WINDOW_MS`、
  `Restart`、`ParseErr`、`Unit`、`parse_unit`、`next_delay`，以及本轮新增的
  `NEEDS_MAX`/`NEED_MAX`/`CPU_PCT_MAX` 与 `needs`/`mem_mib`/`cpu_pct` 三组键。
- 留在 `host-svc` 的：`Breaker`、`on_exit`、`Exit`、`Action`——有状态的监督逻辑，
  与"读一份单元文件"不是一回事。
- **`host-svc` 重导出新 crate 的全部公开符号**，所以 `user/init` 与 `user/svcprobe` 的
  `host_svc::parse_unit(...)` **一个字都不用改**。拆分的目的是"不改行为"；
  如果还要改调用方，那就成了另一件事。

### 为什么不改成"if 链"（排除掉的方案，值得记）

一开始的假设是"字节串 `match` 会降成跳转表、表落在 `.rodata`，改成 `if` 链就没有表了"。
**部分否定这个假设**：在**还没加新键**的 5 键版本上把 `match key` 改成 `if key == b"name" { ... }`
之后，`user/init` 确实照常链上（这个实验是绿的）。但一旦按 WP-7 把三组键加回去，
函数体本身的长短又把它推回红线。所以"改 if 链"不是可靠解，只是把阈值往后挪了一点；
真正的解是把那段代码**放到另一个 crate 的段里**，让 `init` 那侧的 32 位绝对重定位根本引用不到它。

## 备选方案

| 方案 | 为什么不选 / 选 |
|---|---|
| **A. 拆 crate（本 ADR）** | 拆开后 `user/init` 正常链上（实测），调用方零改动，边界也更清晰。**采纳** |
| B. 改 if 链 | 见上：只在"还没加新键"时有效，加回三组键就复发。不是解 |
| C. 包 `#[inline(never)]` 薄壳 | 实测只改报错里的函数名，地址不变。无效 |
| D. 放弃三组键 | 那 WP-7 就永远停在"文档里有、代码里没有"。不选 |
| E. 塞进另一个已有 crate | 会让那个 crate 与"服务单元"产生无关耦合；拆新的最小 |

## 影响

**正面**：`user/init` 能链上且**行为不变**（`host-svc` 仍全绿、`host-svc-unit` 8/8 新增用例绿）；
解析层可以被任何 crate 单独依赖而不拖上熔断逻辑。

**负面 / 代价**：
- 多一个 crate ⇒ 多一条 `crates.toml` / `license.pending` / SBOM 成员条目；
- `host-svc` 的 `fault-svc-parse-accept-dup` 等变异开关要**转发**到新 crate
  （`fault-svc-parse-accept-dup = ["host-svc-unit/fault-svc-parse-accept-dup"]`），
  否则老的命令会静默失去效果；
- `Unit` 的 `name/name_len/exec/exec_len/backoff/backoff_len` 为了跨 crate 构造测试改成 `pub`
  （**接口面扩大**，不是顺手）。`needs` 等新字段仍私有，只经访问器读。

**对既有基线的影响**：宿主测试总数 +8；SBOM 成员 +1。

## 验收与负样本

| 判据 | 怎么造这个错（负样本） |
|---|---|
| `cargo test -p host-svc-unit` 8/8 绿 | —— |
| `cargo test -p host-svc` 全绿（宿主行为不变） | —— |
| `cargo build -p aurora-user-init --target x86_64-unknown-none` 链上 | 把三组键加回 `host-svc`（不拆 crate）⇒ **实测** `R_X86_64_32S 4294987952` |
| `needs=a,,b` 被拒 | 开 `--features fault-svc-needs-allow-empty` ⇒ **实测** `needs_empty_item_is_rejected` FAILED |
| `cpu_pct=101` 被拒 | 开 `--features fault-svc-cpu-pct-no-upper` ⇒ **实测** `cpu_pct_boundaries` FAILED |
| `[budget]` 段头仍被拒 | 这条是**故意不支持**：扁平 key=value，段头没有 `=` ⇒ `NoEquals`。用例钉住它 |

## 迁移与回滚

- 迁移：纯加法 + 一个 crate 拆分。调用方**零改动**。
- 回滚条件：任一侧测试变红、`user/init` 链不上、或 `user-init` 的 sha 变化解释不成
  "多了一个 crate 的代码"。
- 不能回滚的部分：如果 `host-svc` 又长出别的大函数，同一个坑会以别的函数名复发。
  **这条不是"修好了"，是"把一个已知阈值挪开了"**——见未决 1。

## 采纳记录（2026-12-05）

使用者裁决：**采纳方案 A（拆 crate）**。同时明确：本 ADR **不解决根因**，
只把已知阈值挪开（见未决 1）；下次 `host-svc` 再长大要重新面对同一个错误。

## 未决

1. **根因没有消除**。成因是"这个 crate 的 `.rodata` 超过某个尺寸就会被 32 位绝对重定位引用"。
   `host-svc` 现在变小了，但再长回来同一个错误会重现。需要的是一条**机器判据**
   （例如 `user/init` 链接后检查有没有指向 4 GiB 之上的 `R_X86_64_32S`），
   而不是"记住别把函数写大"。
2. **`needs` 只是解析出来，没有调用方消费**。§609b 那句"声明已存在但未执行"的另一半：
   执行（按依赖排序、按预算限额）仍然没有。
3. `[budget]` 段头**不支持**是刻意决定。若将来一定要段头语法，那是解析器的语法扩展，
   要另一份 ADR，不能在 `parse_unit` 里悄悄加"当前段"状态机。
