# ADR-285：S9 SBOM 标准格式转换与发布流程文档首片

状态：**已采纳（2026-11-29，S9 首片）**。关联：ADR-278 S8/S9。本 ADR 只落地可重复生成的 SBOM 标准格式与流程草案，不宣称审计、签名、LTS 或披露渠道已运营。

## 1. SBOM 转换

- 输入为 `docs/release/sbom.json` 的 `aurora-sbom-v1`，合并 `packages` 与 `source_packages`。
- 输出 SPDX 2.3 JSON 与 CycloneDX 1.6 JSON；空许可证写 `NOASSERTION`，不伪造许可证。
- 输出确定性：时间固定为纪元零点，文档/序列标识由输入摘要派生；同输入必须同字节。
- 缺名称、版本、非法结构或未知格式失败关闭。

## 2. 流程文档

- `SECURITY.md`：私密报告、90 天协调披露、支持范围；联系方式未配置时明确标“未验证”。
- `docs/release/RELEASE-CHECKLIST.md`：S8/S9 验收项与证据栏，外部条件未满足不得勾选。
- `docs/release/LTS-POLICY.md`：语义化版本、≥2 年安全修复、两版弃用、回补优先级；当前为草案，不构成已生效 LTS 承诺。

## 3. 验证与边界

- 测试覆盖两种格式、确定性、空许可证、缺字段与未知格式。
- `check-sbom-formats` 运行转换器测试。
- 尚未接真实签名钥匙、审计供应商/预算、三云 72 小时、200 次整链、漏洞报告渠道或 v1.0 发布。

## 4. 实现读数（2026-11-29）

- `tools/sbom_convert.py` 的 5 个测试通过：SPDX/CycloneDX 形状、确定性、空许可证、缺字段、未知格式与 CLI。
- `check-sbom-formats` 已接入，`check` **25/25**；宿主六包 **368/368**。
- `SECURITY.md`、发布清单与 LTS 政策均为明确标注的草案；私密渠道、审计、签名钥匙、三云长稳与 v1.0 发布仍未验证。
- 已生成并提交 `docs/release/sbom.spdx.json` 与 `sbom.cdx.json`；`check-sbom-formats` 现同时验证转换器测试与两份产物逐字节新鲜度。追加空格的变异被门禁精确检出，还原后绿。
