# ADR-281：AuroraFS A/B 更新状态机与防回滚下限

状态：**已采纳（2026-11-29，S6 更新首片）**。关联：ADR-278 R4、ADR-280。本 ADR 只固定可独立测试的状态转换，不宣称验签钥匙、槽位身份、持久化或生产拒启已完成。

## 1. 状态与事件

状态：`Idle → Downloaded → Verified → Staged → HealthCheck → Committed`；健康失败进入 `RolledBack`；提交前显式取消进入 `Aborted`。`Committed/RolledBack/Aborted` 可接受下一次下载。

事件：`Downloaded(Candidate)`、`Verified`、`Staged`、`Reboot`、`Healthy`、`Unhealthy`、`Abort`。

候选包含版本、32 字节镜像摘要、目标 A/B 槽。目标必须是当前活动槽的反面；版本必须严格大于防回滚下限；摘要不得全零。

## 2. 约束

1. 未下载不得验签，未验签不得暂存，未暂存不得进入重启健康确认。
2. 只有健康确认成功才提交并推进活动槽；失败保持旧活动槽并进入 `RolledBack`。
3. 成功提交把防回滚下限提升到已提交版本；后续下载不得等于或低于下限。
4. 任何阶段错配、重复 reboot、旧版本、全零摘要或目标活动槽都返回显式错误，不静默降级。
5. 状态机不执行 I/O、不验签、不持久化；生产 fail-closed 仍等 ADR-011 与生产钥匙。

## 3. 验证

- 黄金路径、阶段错配、重复 reboot、非活动槽、旧版本、全零摘要、健康回滚、取消与连续更新测试。
- 变异：允许未验签暂存或允许旧版本提交，对应对账必须红。
- 真机、真实断电与生产钥匙未验证。

## 4. 实现读数（2026-11-29）

- `host_aurorafs::update` 共 **7/7** 状态机测试，连同格式/Store 总计 **17/17**；宿主五包 **349/349**，`check 23/23`。
- 变异：允许 `Downloaded` 直接 `Staged` ⇒ `unverified_or_unstaged_transitions_are_rejected` 红；把版本下限从 `<=` 放宽为 `<` ⇒ 两个防回滚测试红；还原后均绿。
- 256 字节 `AURORAUP` 持久化记录已编码 stage/active slot/rollback floor/candidate/hash 与 CRC32C；往返、2048 个单比特翻转、阶段候选完整性、保留区测试新增 4 个，`host-aurorafs` 合计 **21/21**，宿主五包 **353/353**。删除记录保留区校验使对应测试红，还原后绿。
- 尚未接真实验签、槽位身份、健康探针、启动路径或生产钥匙。
