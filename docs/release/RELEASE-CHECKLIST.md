# Aurora OS v1.0 Release Checklist

状态：**未发布**。本文件由门禁 `check-release-evidence` 逐条机器对账：

- 每条必须是 `- [ ]` 或 `- [x]` 开头，紧跟 `REQ-<区块><两位>` 编号；
- 每条下面必须有且只有一行 `  evidence: <path>[, <path>...]` 或 `  evidence: blocked-external: <原因>`；
- `[x]` 的每条 evidence 路径**必须真实存在**且非空；`blocked-external` 的条目**不许**打勾；
- 未打勾且未标 `blocked-external` 的条目必须写明 `pending: <还缺什么>`。

模拟、单跑或未验证项不得冒充验收。**这一页没有一条 `[x]` 是对的**——它记录的是 v1.0 尚未达成。

## 1. 构建与可复现性

- [ ] REQ-101 两个独立环境构建同源码，内核/镜像/清单 SHA-256 一致。
  evidence: blocked-external: 第二台独立构建机未提供
- [ ] REQ-102 SPDX 2.3 与 CycloneDX 1.6 SBOM 生成并校验。
  evidence: docs/release/sbom.spdx.json, docs/release/sbom.cdx.json
- [ ] REQ-103 依赖、许可证与源码摘要清单齐备。
  evidence: docs/release/sbom.json, tools/s5/source-manifest.json
- [ ] REQ-104 镜像、更新清单与签名验证工具可用。
  evidence: blocked-external: 生产钥匙未提供（ADR-080 未决 1）

## 2. 功能与 ABI

- [ ] REQ-201 BusyBox 核心 applets、HTTP 服务、C/Rust hello 均通过。
  evidence: docs/release/evidence/REQ-201-401-matrix.md
- [ ] REQ-202 ABI 1–77 文档评审完成，废弃/兼容策略明确。
  evidence: blocked-external: ABI 评审会未召开
- [ ] REQ-203 KASLR、栈保护、W^X、SMEP/SMAP 默认开启并有证据。
  evidence: blocked-external: W^X 与 SMEP/SMAP 已达成并有证据（linker.ld PHDRS + cr4 复核行 + fault-no-smap 负样本）；KASLR 与栈保护**经使用者裁定暂不实施**（ADR-314 §7 / ADR-315 §5，2026-12-02），记入 docs/KNOWN-LIMITATIONS.md §1.1/§1.2；熵指标已修订为「≥ 9 bit 或明确不做」（Linux x86_64 自己也只有 9 bit）
- [ ] REQ-204 签名失败在生产档拒启；开发档明确标 detect-only。
  evidence: blocked-external: 生产档拒启依赖生产钥匙（ADR-011 正式方案）

## 3. 稳定与性能

- [ ] REQ-301 三类云环境各 72 小时无崩溃，附原始日志与时间窗。
  evidence: blocked-external: 三云账号未提供
- [ ] REQ-302 完整判定矩阵连续 200 次无偶发。
  evidence: blocked-external: 200 次整链未执行（需冻结树与专用机时）
- [ ] REQ-303 五组性能指标相对基线回归不超过 5%。
  evidence: docs/testing/baselines
- [ ] REQ-304 1% 丢包/50 ms RTT 吞吐达到 Linux 的 ≥60%。
  evidence: blocked-external: 对照 Linux 的测试床未提供
- [ ] REQ-305 SYN flood 下仍可服务。
  evidence: blocked-external: 压力测试床未提供

## 4. 文件系统与更新

- [ ] REQ-401 AuroraFS COW、校验、双 metadata、快照、副本/scrub 完成。
  evidence: docs/release/evidence/REQ-201-401-matrix.md
- [ ] REQ-402 ≥100,000 次断电注入，位翻转检测率 100%。
  evidence: blocked-external: 断电注入台未提供
- [ ] REQ-403 1,000 次 A/B 更新中断，每次均可启动。
  evidence: blocked-external: A/B 槽位与生产钥匙未提供
- [ ] REQ-404 防回滚下限、revocation、TUF-like 清单与健康确认有证据。
  evidence: blocked-external: 生产 root 钥匙未提供；TUF 真验签/换根机制已交付（ADR-340/342/343），但两个锚点仍是测试种子，生产拒启需真实钥匙

## 5. 网络与审计

- [ ] REQ-501 packetdrill 通过率 ≥95%。
  evidence: blocked-external: packetdrill 测试床未提供
- [ ] REQ-502 第三方审计启动，范围覆盖内核边界、capability、网络解析与更新链。
  evidence: blocked-external: 审计供应商与预算未提供（ADR-278 §4）
- [ ] REQ-503 审计高危问题清零；中低危问题有裁决与修复/接受记录。
  evidence: blocked-external: 依赖 REQ-502
- [ ] REQ-504 SECURITY 私密报告渠道与 90 天协调披露流程完成实战演练。
  evidence: blocked-external: 私密渠道未配置（SECURITY.md 已标未运营）

## 6. 发行与 LTS

- [ ] REQ-601 README、ARCHITECTURE、KNOWN-LIMITATIONS、迁移指南评审完成。
  evidence: blocked-external: 评审未召开
- [ ] REQ-602 qcow2、raw、microVM rootfs、可选 ISO 均签名并附 SBOM。
  evidence: blocked-external: 签名钥匙未提供
- [ ] REQ-603 LTS 分支/标签、≥2 年安全修复承诺与两版弃用政策正式生效。
  evidence: docs/release/LTS-POLICY.md
- [ ] REQ-604 回补优先级、回归测试与支持渠道公布。
  evidence: blocked-external: 支持渠道未配置

## 7. 发布签字

| 角色 | 姓名/身份 | 日期 | 证据引用 |
|---|---|---|---|
| 发布负责人 | 待填 | 待填 | 待填 |
| 安全负责人 | 待填 | 待填 | 待填 |
| 文件系统/更新负责人 | 待填 | 待填 | 待填 |
| 云平台负责人 | 待填 | 待填 | 待填 |

## 8. 这份清单怎么被机器检查

`python tools/aurora.py check` 的第 26 道门禁 `check-release-evidence` 做四件事：

1. 编号唯一且形如 `REQ-<区块><两位>`；
2. 每条有且只有一行 `evidence:`；
3. `[x]` 的 evidence 不得是 `blocked-external`，且每个路径**必须存在且非空**；
4. `[ ]` 的 evidence 不得指向一个不存在的文件（写错路径 = 假证据）。

它**不**检查证据内容是否真的支持那条结论——那需要人。它检查的是「不许写一条指向空气的证据」。
