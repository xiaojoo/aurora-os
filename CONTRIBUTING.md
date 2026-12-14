# 贡献指南

**权威文本是 [`AGENTS.md`](AGENTS.md)**（工程纪律）与 `COORD.md`（多 agent 协作，本机文件）。
本文件是人读摘要；两者冲突时以 `AGENTS.md` 为准。

## 提交前必须过的门

1. `python tools/aurora.py check` —— 56 道静态门禁全绿（不编译，但会重算夹具）。
2. 改了内核/用户态代码：相关特性档 `build` + 单行 `run`，负样本证红（改一个期望值看它红不红）。
3. 合并态必须重跑 `check` + 判定表整链 —— 两边都绿不等于合起来绿。
4. 提交信息写清读数：`check x/56`、判定表 `n 行 m 符合`、负样本一句话、**没做的**。

## 硬约束（违反即打回）

- **改 ADR 已定语义、改锁序、加 syscall 号、拆 crate、改日志契约**：先停下来问，裁决后起草 ADR 再动代码。
- **不 `git add -A` / `git add .`**：一律显式文件名。
- **不 `stash`（不带 tag）/ `reset --hard` / `clean` / `checkout --` / 强推**：主树是多方的落点。
- **不手改 `kernel/fixtures/*.elf`、`build/*.img`、`build/*.log`**：它们是产物，由配方重算。
- **不为读数变绿改判据口径**：偶发偏差先"同一份源码单跑"定性；改口径要 ADR + BACKLOG 记明。
- **`log_fatal!` 不改变判定**：判据变量写完 `log_fatal!` 之后必须并进返回值（第 56 道门禁只拦一种形状）。
- **BACKLOG.md 只追加**，不改他人写过的段；ADR 编号按分区取用，不占他人的号。
- **行尾纪律**：`tools/aurora.py`、`tools/make_fat32_mem.py` 是 CRLF 契约（`.gitattributes -text`）；
  其余文件编辑前先量行尾，改完 `git diff --numstat` 确认零行尾翻动。
- **AOCI 认知索引**：改了 `managed_scope` 内对象且到最终稳定态，收尾前必须 `aoci_maintain`；
  跳过必须在汇报里写明原因（AGENTS.md 第 10 条）。

## 多 agent / 多工作树

一人一棵 worktree、一人一个分支；编辑与构建并行，**仪器（QEMU）排队**（`coord.py lock qemu`）。
合回 main 由指定合并人做，分支作者不能自己放行。详见 `COORD.md`。

## 环境注意

- Windows 控制台 GBK：跑入口带 `PYTHONIOENCODING=utf-8`、`PYTHONUTF8=1`。
- 工具链在 `.tools/`（gitignored），来源与校验值固定在 `tools/versions.toml`；
  worktree 必须建 `.tools` junction，否则 build 报 WinError 2。
- `check` 需要 `RUSTUP_HOME`/`CARGO_HOME`（见 `.tools/env.sh`）；缺了会把环境故障报成架构违规
  （check-doc-numbers 已区分 ENV-MISSING，check-module-interfaces 尚未）。

## 许可

贡献即表示同意以 **MIT**（见 [`LICENSE`](LICENSE)）发布你的贡献。
引入第三方代码先确认许可证，再更新 `docs/architecture/crates.toml` 的白名单
（`license.allow[]`）并用生成器重算 `docs/release/sbom.json`——`check-sbom` 会指名不在白名单里的包。
**注意**：随仓库分发的 BusyBox 派生产物是 GPL-2.0，项目的 MIT 许可不覆盖它们。