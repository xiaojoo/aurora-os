# ADR-276：PATH、独立 ELF 与完整 argv 的产品接线

状态：**已采纳**（2026-11-28）。关联：ADR-130（argv 区）、ADR-131（用户态装载器）、ADR-263（S2 同步）、ADR-275（线程放行）。

## 1. 缺口

S2 的 `run` 只会给裸命令补一个 `/`，没有 PATH 搜索；runtime 只写 `argv[0]`，后续参数在到达子进程前被丢弃；可写卷只有数据文件，没有独立于内核内嵌探针的命令产物。

## 2. 决策

1. shell `run` 对含 `/` 的名字按显式路径解析；裸命令按默认 `PATH=/w:/bin:/` 逐段查找。先 `open` 探测命中，再启动命中项；全部未命中回 `NOTFOUND`。
2. runtime 新增 `launch_args/run_args`，把完整 argv 逐字、NUL 分隔写入 StartupInfo 的 280..512 区；总长超限明确拒绝，不截断。既有 `launch/run` 保留为单参数包装。
3. 新增独立用户产物 `aurora-user-echoargs`，逐行打印收到的每个 argv。它不是内核内嵌探针，由构建链写入可写卷 `/w/ECHO.ELF`。
4. `docs/pkg/commands.json` 登记命令路径、字节数、SHA-256 与 argv 契约；`make_fat32_rw.py` 落盘前后都与该清单和 ELF 原字节对账。
5. 新增 `s2-path` 产品档（`a3-shell + fs-rw`）与判定行；宿主剔除串口内核日志行后，要求输出严格为解析路径、argv[0]、`alpha`、`two words`、退出码 0。

## 3. 证据

- `python tools/aurora.py run --features s2-path --timeout 120`：`run: /w/ECHO.ELF`，随后 `/w/ECHO.ELF`、`alpha`、`two words`、` exit=0`，`qemu-exit=33`。证据 `build/s2-path-e2e.log`（run-19781）。
- 变异证红：`run_args` 只传 `&[path]` 时，子进程只剩 argv[0]，`alpha`/`two words` 消失；证据 `build/s2-argv-mutant.log`（run-19780），还原后恢复完整三参数。
- `fs-rw` 回归：扩卷后 `qemu-exit=33`；两处 ABI 次版本断言随 84 号升级到 18。
- 独立产物：7648 字节，SHA-256 `24810fb038f369526679139d41127e06c65626dd9ecf6bc11a4575ef62c842c0`；可写卷 15 簇，读回逐字节一致。

## 4. 已知边界

- PATH 暂为编译期默认值，没有环境变量覆盖或可执行权限位。
- 命令清单是宿主构建/夹具对账，不是启动时签名验证；`/w/ECHO.ELF` 当前走“无覆盖包”路径。
- 真机未验证。

## 补记（2026-12-02，合并后移植回 main）

- 合并 `feat/s5-s9` 时按裁决把本 ADR 的实现随 `s2-path` 特性一起推迟；本条记录移植结果。
- 移植内容：kernel 特性 `s2-path = ["a3-shell", "fs-rw"]`；shell `run` 的 PATH 探测（`/w`、`/bin`、`/`）与 argv[0..] 组装
  （保留 `run_init`/压力路径的调度）；A3 命令选择的 `s2-path` 分支；`user/echoargs` 回到工作区成员与 crates.toml；
  `make_fat32_rw.py` 把 `ECHO.ELF` 写进 `/w`（与 `docs/pkg/commands.json` 双向对账）；`FAT_RW_EXPECT` 按新卷重算。
- 读数：`run-20632/20635`（`--features s2-path`）输出严格含 `run: /w/ECHO.ELF`、`/w/ECHO.ELF`、`alpha`、`two words`、` exit=0`；
  产物 7656 字节、sha256 `24469a0c9935…`（与 ADR 原文 7648/24810fb 不同：runtime 已随 S5–S7 演进，清单已同步）。
- 变异证红：只传 `argv[0]` ⇒ `run-20633` 丢掉 `alpha`/`two words`；探测恒不命中 ⇒ `run-20634` 输出 ` error=-8`；还原复绿。
- 登记：`user/echoargs` U5 2（`find_console`/`args_at`），普查总计 786、U5 181、U6 45（后者来自合并后主线既有条目）。
- 未变边界：PATH 仍是编译期默认值；无执行权限位；真机未验证。