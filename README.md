# Aurora OS

x86-64 单内核操作系统，Rust（`no_std`，工具链 1.99.1）编写，Limine 引导，
在 QEMU 上开发与验证。目标是企业级可发布系统；**当前处于研发预览（pre-alpha）阶段**。

## 状态（如实，勿当营销读）

- 静态门禁 **56 道**（`python tools/aurora.py check`）。
- 行为判定表 **126 行**（`python tools/aurora.py test`，每行独立构建 + QEMU 跑 + 宿主机第二仪器对账）。
  最近一次整链（2026-12-15，`build/matrix-50.log`）：**125 符合 / 2 不符合**。
  余 2 条：`S5 init服务监督与Pipe`（每次重启留 1 个 VMO 在父进程的 owned 袋里，随 init 退出才回落，
  根因与下一步见 `docs/外部评估核实与执行记录-20261214.md` § 七）与 `变体用时偏离中位数`
  （三条变体连续两链稳定偏慢 3.0–3.6x，待逐条归因）。
- 真机验证 **0/51**（`docs/hardware/bringup.md`，全部"待测"）；发布清单 25 条 REQ 勾选 0 条，
  其中 19 条卡在外部条件（`docs/release/RELEASE-CHECKLIST.md`）。
- 只在 QEMU（TCG）上验证过；无 KASLR、无栈保护（使用者裁决暂不实施，ADR-314/315）；
  验签只检测不拒启、TUF 锚点为测试种子（生产钥匙未到位）。详见 `docs/KNOWN-LIMITATIONS.md`。

**这个仓库的纪律是"不许自欺"**：文档说缺的必须真缺（门禁咬），判据必须能被负样本证红，
偶发偏差先同 ELF 单跑定性、不许为变绿改口径。读任何结论前先看它的证据行。

## 快速开始（Windows 开发机）

```powershell
# 工具链在 .tools/（gitignored，来源与校验值固定在 tools/versions.toml）
$env:PYTHONIOENCODING = "utf-8"; $env:PYTHONUTF8 = "1"
python tools/aurora.py build            # 构建内核与镜像
python tools/aurora.py check            # 56 道静态门禁（不编译）
python tools/aurora.py run              # QEMU 跑默认档
python tools/aurora.py test             # 126 行判定表整链（约 15–25 分钟）
```

控制台是 GBK 的机器必须带上面两个环境变量，否则中文判据行会静默读错。
多 agent 并行开发时仪器（QEMU）要排队，见 `COORD.md`（本机文件，不入库）。

## 仓库布局

| 路径 | 内容 |
|---|---|
| `kernel/` | 内核本体（`src/` 按模块分层，`ktests/` 是 324 个内核内判据） |
| `crates/` | 宿主机侧纯函数库与第二仪器（host-tcp、host-aurorafs、aui-* 等） |
| `user/` | 用户态程序（shell、auicalc、探针、musl/BusyBox 夹具源） |
| `tools/` | 构建/运行/判定入口 `aurora.py` 与配套量具 |
| `docs/` | 架构手册、ADR（727 份，索引见 `docs/adr/INDEX.md`）、已知限制、发布清单 |
| `BACKLOG.md` | 追加式工程台账（只追加、不改他人段落） |
| `AGENTS.md` | 工程纪律权威文本（人读版见 `CONTRIBUTING.md`） |

## 文档地图

- 工程纪律与硬约束：`AGENTS.md`
- 已知限制（每条写清缺什么/为什么不补/什么条件下重开）：`docs/KNOWN-LIMITATIONS.md`
- 发布清单与外部阻塞：`docs/release/RELEASE-CHECKLIST.md`
- 架构决策记录：`docs/adr/`（索引 `docs/adr/INDEX.md`）
- 安全政策与漏洞报告：`SECURITY.md`
- 逐轮施工与读数台账：`BACKLOG.md`

## 许可证

**MIT**，全文见 [`LICENSE`](LICENSE)。工作区全部 38 个成员（内核、宿主 crate、用户态程序、
AUI 各库）在各自 `Cargo.toml` 里统一声明 `license = "MIT"`。

随仓库分发的第三方产物保留各自上游许可证（BusyBox 派生物 GPL-2.0、musl MIT、
Limine BSD-2-Clause），逐包清单见 `docs/release/sbom.json`。重新分发前请按各上游许可证
履行义务——MIT 不会把 BusyBox 二进制变成 MIT。

## 安全

漏洞报告渠道与运营状态见 `SECURITY.md`（如实标注：部分渠道尚未运营）。
生产密钥、安全启动、第三方审计等外部条件未到位前，**请勿将本系统用于生产环境**。