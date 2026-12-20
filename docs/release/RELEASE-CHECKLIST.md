# Aurora OS v1.0 Release Checklist

状态：**未发布**。本文件由门禁 `check-release-evidence` 逐条机器对账：

- 每条必须是 `- [ ]` 或 `- [x]` 开头，紧跟 `REQ-<区块><两位>` 编号；
- 每条下面必须有且只有一行 `  evidence: <path>[, <path>...]` 或 `  evidence: blocked-external: <原因>`；
- `[x]` 的每条 evidence 路径**必须真实存在**且非空；`blocked-external` 的条目**不许**打勾；
- **（第 5 条，2026-12-12 起由机器强制）** 未打勾且未标 `blocked-external` 的条目**必须**写明
  `  pending: <还缺什么>`；gate 会**指名**没写的那几条。
  **为什么要这一条**：前 4 条只保证「证据路径存在」，于是「文件在」被当成「结论达成」——
  实测 6 条条目有真实路径却没有 pending，读者看不出它们其实一条都没达成。

模拟、单跑或未验证项不得冒充验收。**除 REQ-101（可复现构建，2026-12-19 验收）外，这一页没有一条 `[x]`**——它记录的是 v1.0 尚未达成。

## 1. 构建与可复现性

- [x] REQ-101 两个独立环境构建同源码，内核/镜像/清单 SHA-256 一致。
  evidence: docs/release/evidence/REQ-101-repro-build.md
- [ ] REQ-102 SPDX 2.3 与 CycloneDX 1.6 SBOM 生成并校验。
  evidence: docs/release/sbom.spdx.json, docs/release/sbom.cdx.json
  pending: SBOM 两份已生成并纳入新鲜度门禁，但**没有独立第三方复核**；结论（v1.0 的 SBOM 已验收）未达成。
- [ ] REQ-103 依赖、许可证与源码摘要清单齐备。
  evidence: docs/release/sbom.json, tools/s5/source-manifest.json
  pending: 依赖/许可证/源码摘要清单在位，缺**许可证人工复核**与**清单与构建产物的字节级绑定**。
- [ ] REQ-104 镜像、更新清单与签名验证工具可用。
  evidence: blocked-external: 生产钥匙未提供（ADR-080 未决 1）

## 2. 功能与 ABI

- [ ] REQ-201 BusyBox 核心 applets、HTTP 服务、C/Rust hello 均通过。
  evidence: docs/release/evidence/REQ-201-401-matrix.md
  pending: 见 docs/release/evidence/REQ-201-401-matrix.md（含 2026-12-20 补记）：当前 127 行整链里 S5 产品行已 PASS（build/test-grind6fix-full-1.log），但证据页未按当前链逐行复核、结论未经人工验收；单档读数不等于整链。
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
  evidence: blocked-external: 200 次整链未执行（当前处于 20 次试跑定偶发阶段，见 docs/testing/grind-ledger.md，连绿计数 0；需冻结树与专用机时）
- [ ] REQ-303 五组性能指标相对基线回归不超过 5%。
  evidence: docs/testing/baselines
  pending: docs/testing/baselines 下有 91 份 p3p4 原始读数，但**五组指标与 v1.0 基线的 5% 回归比较没有跑过**（比较器已接整链判定 C 的用时裁决并实际咬出过回归，但五组 p3p4 指标对 v1.0 基线的 5% 比较未跑）。
- [ ] REQ-304 1% 丢包/50 ms RTT 吞吐达到 Linux 的 ≥60%。
  evidence: blocked-external: 对照 Linux 的测试床未提供
- [ ] REQ-305 SYN flood 下仍可服务。
  evidence: blocked-external: 压力测试床未提供

## 4. 文件系统与更新

- [ ] REQ-401 AuroraFS COW、校验、双 metadata、快照、副本/scrub 完成。
  evidence: docs/release/evidence/REQ-201-401-matrix.md
  pending: 见 docs/release/evidence/REQ-201-401-matrix.md（含 2026-12-20 补记）：AuroraFS 探针行在当前 127 行整链已 PASS；仍缺默认 POSIX 持久语义（提交点在 close 非 write）、rename/truncate/mkdir 内核入口号、并发挂载与快照持久化；证据页未按当前链复核。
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
  evidence: blocked-external: 私密渠道 2026-12-18 已启用（SECURITY.md，单人维护、无响应 SLA），但未做实战演练、90 天协调披露流程未走通

## 6. 发行与 LTS

- [ ] REQ-601 README、ARCHITECTURE、KNOWN-LIMITATIONS、迁移指南评审完成。
  evidence: blocked-external: 评审未召开
- [ ] REQ-602 qcow2、raw、microVM rootfs、可选 ISO 均签名并附 SBOM。
  evidence: blocked-external: 签名钥匙未提供
- [ ] REQ-603 LTS 分支/标签、≥2 年安全修复承诺与两版弃用政策正式生效。
  evidence: docs/release/LTS-POLICY.md
  pending: LTS-POLICY.md 自己标着「草案，未生效」；**仅工程预览 tag v0.1.0-alpha（指向 9306608）、无 release 分支**。门禁只查文件存在，不查它是否生效——所以这条必须靠 pending 行说清楚。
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
