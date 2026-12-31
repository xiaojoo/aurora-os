# Aurora OS · G1 PCI 与 AUI 控件示例已验收（2026-12-31）

## 1. 当前总目标与验收标准

完成 doc/plan.md G1 前三项（PCI Capability 解析、不同 BAR 定位、偏移/范围/宽度校验）及 doc/aui-plan.md §5 末段（按钮、列表、文本框、弹层的开发文档与可独立回放示例）。每条分线首交后完成两轮不同故障注入、证红、还原和复验。验收包含生产路径静态检查、宿主 Rust 测试、三档缩放回放、证据校验和本轮 WSL 临时副本清理。

## 2. 已完成改动清单

- A 线会话 e2cfdf4b-78f5-4cc7-85d8-68d2e106899f 完成 aurora-os/kernel/src/driver/virtio.rs 的访问宽度与可选字段边界处理，以及 kernel/src/driver/virtio/transport.rs 的共用 PCI 能力链解析、跨 BAR 映射、布局/范围检查、失败回收和 8 个宿主用例。doc/gpu-review/test_pci_fixture.py、两轮日志和五节交接已落盘。
- B 线会话 f60e3268-f7f9-4f15-8eaa-35b9146f66a8 新增 aurora-os/crates/aui-host/examples/controls.rs、8 项 controls/tests.rs、aurora-os/docs/ui/application.md，并同步 doc/aui-plan.md、doc/aui-review/verify_controls.py、测试和五节交接。
- 两条分线均已收到两次实质复核。A 线验证错选 COMMON BAR 与 DEVICE 跨界长度。B 线验证 125% 行高取整与 UTF-8 字节容量计数。两轮均记录 0 → 1 → 0 结果并确认还原。

## 3. 已运行验证与真实结果

- Windows Python 3.12.10：python -B doc/gpu-review/test_pci_fixture.py 1 和 2 均完成，变异各退出 1、还原各退出 0。doc/aui-review/verify_controls.py 为 3/3，test_verify_controls.py 为 5/5。Aurora 工具测试 python -B -m unittest discover -s tools -p test_gpu*.py 通过 104 项。
- WSL Rust 1.99.1：cargo check --locked --offline -p aurora-kernel 通过。rustc --edition=2021 --test tools/gpu_host_tests.rs 后运行通过 46/46。cargo test --locked --offline -p aui-host --example controls 通过 8/8，cargo run --offline --locked -p aui-host --example controls 三档输出与文档完全一致。
- 证据归档 aurora-os/build/gpu-verify/g1-controls-20261231/ 内 5 份日志及 SHA256SUMS 通过校验。仅删除本轮隔离副本 /var/tmp/aurora-pci-widgets.kbwcLEL4，可用空间由 842899316736 增至 843448061952 字节，回收 548745216 字节。
- cargo test --locked --offline -p aurora-kernel 未通过，因为 aurora-kernel 仅提供 no_std 二进制，没有 library test target，且生产测试模块依赖 std。该失败不影响 cargo check、独立宿主测试或已验收的 AUI 示例。

## 4. 未完成事项与下一步第一条指令

本组目标已完成，没有待收分线、运行中的构建或未回滚的故障注入。后续若继续开发，先读取本节与 doc/gpu-review/HANDOFF.md、doc/aui-review/HANDOFF.md 顶部五节，再从计划中的下一项开始。完整系统矩阵、宿主帧稳定性、P2 持续写、VirGL 和真机验证仍按既有计划暂缓。

## 5. 关键约束与已排雷结论

保留工作树既有在途改动，不整体暂存、重置或清理。Rust 生产检查使用 cargo check，PCI/AUI 宿主用例使用独立离线入口。根目录不是 Git 仓库，代码仓库是 aurora-os。本轮隔离目录已核实无进程占用后删除。cargo test -p aurora-kernel 的 no_std 测试限制已记录，不能把它误报为产品编译失败。AOCI MCP 不可用，索引未更新。
---
