# ADR-762：syzkaller 上线路线 —— 描述文件、执行器与 QEMU 驱动分期

状态：已起草（2026-12-18，阶段 1 开工；使用者裁决「先试跑 20 次再扩量」的同批产物。证据来源：`docs/外部评估核实与执行记录-20261214.md` §二十四「syzkaller 上线——全仓仅计划/引用，无实现」、§三十五）
关联：手册 R12；阶段 1（v0.5.0-beta）退出条件④；ADR-763（Linux ABI 子集，syzkaller 描述文件的号表依赖它）；现有 cargo-fuzz 六目标（`.github/workflows/s1.yml` fuzz job，不是 syzkaller）

> 写作纪律：本文全部为**计划**，除引用既有实测外无新实测；任何一期未落地前不得把
> 「syzkaller 上线」写成已完成。

## 背景

- 现状（实测，§二十四）：仓库只有 cargo-fuzz 六个宿主目标（fw_parse/fw_verify/tcp_reasm/tcp_sack/cpio_newc/svc_unit），它们 fuzz 的是**宿主库**，不是内核 syscall 面；syzkaller 仅出现在手册 R12 的计划里。
- 内核 syscall 面现状：自有号表（`kernel/src/sched/user.rs`，如 `SYS_EXIT=3`、`SYS_MMAP=64`），分派表受 `check-syscall-abi-arms` 三条判据约束；未知号回 -1（99 号负样本）。
- syzkaller 对自定义 OS 的三件硬前提：①syscall 描述（syzlang）；②能在目标 OS 里跑的 executor（syz-executor 交叉编译 + 目标侧 IPC）；③syz-manager 的 VM 驱动（QEMU 启动/串口判活/崩溃识别）。Aurora 三者都没有。

## 决策（分期，每期独立可验收）

1. **P0 描述文件**：新建 `tools/syzkaller/aurora.txt`（syzlang），先覆盖已有实测语义的最小面：exit/read/write/open/close/mmap/munmap/mprotect/pipe/dup2/fcntl + 句柄族。号表**引用** `kernel/src/sched/user.rs` 常量生成（脚本生成而非手抄，配 `check` 门禁对账防漂移）。若 ADR-763 的 Linux 号表落地，描述文件切换到 Linux 号（未修改 syz-executor 的前提）。
2. **P1 executor 通路**：优先走 ADR-763 的 Linux ABI 子集使**未修改的 syz-executor（musl 静态）**直接跑；不可行时的备选是移植 executor 到 Aurora 自有 ABI（工作量大，列为备选不默认）。IPC 用共享文件/串口，具体机制届时实测裁决。
3. **P2 manager 驱动**：syz-manager `type: qemu` 自定义 image/kernel 参数复用 `tools/aurora.py` 的镜像产物与 `-serial` 约定；崩溃识别锚定既有串口契约（`[fatal]`、`crash: 落盘`、`verdict:`、debugexit 端口），不新造日志格式。
4. **P3 进 CI**：先 nightly 短时（如 30 分钟）smoke fuzz job，崩溃语料入库 `tools/syzkaller/corpus/`；稳定后才谈常驻。

## 备选方案

- **只做 cargo-fuzz 扩面**：便宜，但覆盖不到内核 syscall 时序/并发面，不满足阶段 1 退出条件的字面要求；保留为补充而非替代。
- **直接移植 syz-executor 到自有 ABI**：不依赖 ADR-763，但 executor 依赖 futex/epoll 等大量 Linux 语义，移植成本高于先做 Linux ABI 子集；列为 P1 备选。

## 影响

- 新增目录 `tools/syzkaller/` 与一道号表对账门禁；不改内核语义。
- 与 ADR-763 强耦合：P1 的默认路径以 Linux ABI 子集为前提；若 763 延期，本 ADR P1 顺延。
- 代价：syz-manager 常驻需要独立算力，CI 免费 runner 只够 smoke 档。

## 验收与负样本

- P0：描述文件经 `syz-check` 通过；号表对账门禁改一个号必须红（变异证红）。
- P1：executor 在 QEMU 里跑通 `syz-executor prog` 最小握手（串口见证），未修改二进制 sha256 入档。
- P2：manager 能识别一次**注入的**崩溃（复用既有 fault-* 注入档当负样本）并保存 repro。
- P3：nightly job 连续 7 天有覆盖增量报告；无覆盖增量视为空转，判红。
- 本文写作时以上全部**未验证**。