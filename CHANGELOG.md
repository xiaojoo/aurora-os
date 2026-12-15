# Changelog

本文件遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/) 格式，
版本号遵循 [Semantic Versioning](https://semver.org/lang/zh-CN/)。

**当前没有任何已发布版本（0 个 tag）。** 首个计划标签为 `v0.1.0-alpha`，
退出条件见 `docs/外部评估核实与执行记录-20261214.md` 的路线图表。
逐轮施工细节与全部读数在 `BACKLOG.md`（追加式台账）与 `docs/adr/`，本文件只记里程碑级变化。

## [Unreleased]

### Added
- 许可证：**MIT**，工作区全部 38 个成员统一 `license = "MIT"`（`LICENSE` + 各 `Cargo.toml`）；
  第三方产物（BusyBox 派生物 GPL-2.0 / musl / Limine）保留上游许可证，见 `LICENSE` 与 SBOM。
- 仓库基础文件：`README.md`、`CHANGELOG.md`、`CONTRIBUTING.md`、`CODEOWNERS`。
- ADR 索引表 `docs/adr/INDEX.md`（由 `tools/gen_adr_index.py` 机械生成，含状态列）。
- 显式 `fsync`（syscall 98，ADR-752）：write 后可主动提交，close 仍提交并释放写槽。
- TCP 每连接重传队列（ADR-753）：`RetxQueue<12>` + 192 槽共享载荷池，替换全局单段 `RETX_BUF`。
- 第 56 道静态门禁 `check-fatal-in-pass`：同一跑出现 `[fatal]` 而判定 PASS 即红。
- CI 静态门禁步骤（windows-latest）与宿主测试 6 包 → 21 包（GitHub 上真跑仍未验证）。

### Fixed
- 判定表亲和性行（`目的地由宿主…`）：`SP` 高位分不出"哪个核"（任务栈搬进 HHDM 后失效），
  判据改为"内核进门数 == QEMU 入口转储条数"的相等式 + 控制器 `dest` 的方向式下界。
- AuroraFS 页缓存卷键带盘身份（ADR-757）：`/aurora` 只读产品闭环整链转绿。
- 帧缓冲行证人（ADR-758）：废覆盖性重截、D2 绿块握手窗口、G8 重锚 W14 终态。
- auicalc 无显示档重绘补 `va>0` 守卫（ADR-759）：ps2-kbd 单档确定性崩溃修复。
- mlprobe/heapprobe 读槽竞态：握手范式（ADR-726 范式、ADR-751 落地），两族整链转绿。
- `t_user_sse` 族 HANG：用例自足起 timer（ADR-748）。

### Changed
- `KNOWN-LIMITATIONS.md` §4.2 按代码重写：每连接重传队列移入"已交付"节（§5.4），
  余下缺口改为多段在途的拥塞控制联动判据。
- `.gitignore` 收编本机 `.bak-*` 改前备份、`.tools` 下载标记、`.claude/`、`.qoder/`、`COORD.md`。

### Known issues（如实）
- 判定表最近整链（2026-12-15，`build/matrix-50.log`）**125 符合 / 2 不符合**：
  `S5 init 服务监督与 Pipe 闭环`（每次重启留 1 个 VMO 在父进程 `owned` 袋里，随 init 退出才回落，
  证据链见 `docs/外部评估核实与执行记录-20261214.md` § 七）与 `变体用时偏离中位数`
  （三条变体连续两链稳定偏慢 3.0–3.6x，待逐条归因）。
- 真机 0/51；19 条发布条件 blocked-external；无 KASLR/栈保护（ADR-314/315 裁决暂不实施）。