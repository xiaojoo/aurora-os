# P2　双客户窗口与缓冲接口草案

**供评审。** [实施计划 §6](../aui-plan.md) 的试点包含两个 240 × 320 窗口。客户只绘制自己的缓冲，窗口服务负责层级、焦点、指针抓取和合成，并按 [ADR-362](../../aurora-os/docs/adr/ADR-362-显示提交落地.md) 独占显示输出。以下操作描述软件行为，暂不规定传输方式、消息布局或系统调用号。

## 建议接口

服务按连接核对窗口归属。窗口使用 [ADR-551 的稳定句柄](../../aurora-os/docs/adr/ADR-551-窗口句柄现在是稳定的.md)，置顶后用 `find(handle)` 重新查下标。每次提交用 `Ticket(handle, sequence, slot)` 标识。序号在同一连接的同一窗口内从 1 递增，缓冲槽为 0 或 1。若客户存活期间允许服务重启并重置序号，确认和释放还须核对[服务连接代次](#保留客户进程只重启服务)。产品协议中如何携带代次仍待定。

| 操作 | 成功条件和效果 |
|---|---|
| 客户开窗 | 服务预留两侧映射额度，核对尺寸、像素格式和步长。窗口和首帧都被接纳后，返回句柄和首帧票据。 |
| 客户提交 | 选择空闲槽，提交完整像素缓冲和窗口内的损伤矩形。服务校验归属、范围、序号和槽状态，整批接纳后才推进序号并返回票据。首帧覆盖全窗。 |
| 服务输出 | 合成时保存目标像素、输出矩形及参与本批的票据。按 [ADR-472](../../aurora-os/docs/adr/ADR-472-合成器上屏桥接.md) 保留失败批次。仅当 `Presenter` 确认的矩形数与提交数完全一致，且本批票据仍与排队票据匹配时，才将该帧转为当前帧。 |
| 服务通知释放 | 旧帧被替换且服务不再读取它时，发回**旧帧**的完整票据。客户核对连接、票据及槽状态后才可重写。首帧成功没有旧帧可释放。帧节流通知不能代替释放通知。 |
| 客户关窗或断开 | 服务撤销输入路由和句柄，重绘露出区。已合成的重试批次只保留独立目标和票据。结束全部读取后撤映射、归还额度。重连使用新句柄。 |

每窗最多两张未释放票据，其中最多一张排队。每槽依次经历 **空闲 → 排队 → 当前帧 → 等待释放通知 → 空闲**。已有排队帧或没有空闲槽时，只暂停该窗口的新提交。A 停更时，服务仍可用 A 的当前帧与 B 的新帧合成。

## 宿主证据与故障处理

[双客户示例](../../aurora-os/crates/aui-host/examples/two_clients.rs)从六项增至七项，[七项均通过](../../aurora-os/build/verify-p2-baseline/release-dI703HTE/host.log)。示例用静态只读图和内存输出，按整窗提交。每块紧密缓冲为 307,200 字节，折合 75 页、5 个映射项。双缓冲模型中每客户占 10 项，服务共占 20 项，未计其他资源。真实映射占用另见实施计划 §6。

| 故障或时序 | 应有结果 | 示例测试 |
|---|---|---|
| 客户或服务剩余额度不足 | 拒绝整笔预留，双方占用不变 | `mapping_budget_rolls_back` |
| 表面太小、窗口已满或服务额度不足 | 撤销新窗，已有窗口仍可输出，关闭后回到原预算 | `failed_open_rolls_back_without_displacing_live_windows` |
| 序号已达上限 | 拒绝提交，保留旧帧和票据，序号不回绕 | `exhausted_sequence_does_not_replace_the_frame` |
| A 停更，B 输出失败后重试 | 失败时不释放，成功后只退 B 的旧帧。拒绝重复、跨窗口及过期释放 | `two_clients_replay` |
| A 输出失败后 B 才提交 | 重试只确认 A，B 的新帧留待下一批 | `retry_leaves_later_submission_for_the_next_frame` |
| 重试前关闭重连，下标、槽和序号都相同 | 旧批成功仍不能确认或释放新窗首帧 | `retry_cannot_confirm_a_reconnected_client` |
| 旧窗首帧的释放回执迟到，新窗首帧已被替换、正在等释放 | 拒绝旧句柄，B 可继续提交。新窗槽 0 再次使用后，序号 1 不能释放序号 3 | `delayed_release_cannot_free_a_reused_slot` |

最后两项覆盖不同的时序。前者检查输出重试能否误确认排队帧。后者让新窗首帧已经满足释放的状态条件，只有校验完整票据才能挡住旧回执。宿主分别忽略[句柄](../../aurora-os/build/verify-p2-baseline/host-release-af7b2e91/without_handle.log)和[序号](../../aurora-os/build/verify-p2-baseline/host-release-af7b2e91/without_sequence.log)，新增用例均在相应断言失败。

## Ring 3 回执试验（2026-12-30）

[内核用例](../../aurora-os/kernel/src/ktests/display/surface_pair/clients/release.rs)让每个进程只开一窗。它用 `(进程代次 << 32) | 进程号` 区分连接，配合序号和槽号核验回执。这个标识只用于试验。宿主示例仍用稳定窗口句柄，多窗连接的标识与传输方式待定。

内核通过栈页控制区逐条发送请求，客户在 Ring 3 判断能否绘图、确认或释放。服务从只读映射检查每页首尾像素，读回后才发确认。新帧尚未确认时，当前帧和排队帧都不能释放。确认后，只有被替换的那一帧可凭原票据释放一次。旧连接、跨客户、错槽、越界槽、重复和旧序号均被拒绝。A 无法复用槽时，B 还能更新两次。正常关闭后 Job 用量、进程数和服务映射页数均归零。

此处确认只代表完成采样。宿主另用 `RecordingPresenter` 验证提交失败和重试，用独立图层顺序核对内存中的整屏像素。这两组试验尚未把跨进程表面接入实际显示输出。

### 复核方法

在 `aurora-os/` 下执行。第一组读取本机归档，不启动 QEMU。[串口复核脚本](check_p2_release.py)比对两轮完整 ELF 摘要、五轮逐项测试结果、运行表、失败原因与退出码，输出应与[本轮结果](p2-release.txt)一致。两轮摘要分别来自 `run-003.sha256` 和 `run-004.sha256`。最后一条命令另核对工作区的七个文件，源码后续变化会使这项检查报差异。

```bash
set -euo pipefail
export PYTHONIOENCODING=utf-8 PYTHONUTF8=1
base=build/verify-p2-baseline
trial="$base/release-dI703HTE"
raw="$base/release-raw-dI703HTE"
for d in "$trial" "$raw" "$base/host-release-af7b2e91"; do
    (cd "$d" && sha256sum -c SHA256SUMS)
done
python3 -B ../doc/aui-review/check_p2_release.py "$raw" | diff -u ../doc/aui-review/p2-release.txt -
for n in 003 004; do
    python3 -B "$trial/verify-shots.py" "$trial/final-$n"
done
sha256sum -c "$trial/source.sha256"
```

在已配置工具链的隔离副本中，以下命令复跑当前源码。先构建 `framebuffer` 再列用例，保持两轮运行之间源码与配置不变。宿主包合计 143 项，含合成器 61、宿主库 27、三个示例 3 + 1 + 7、输入库 44。

```bash
set -euo pipefail
export PYTHONIOENCODING=utf-8 PYTHONUTF8=1 CARGO_NET_OFFLINE=true
cargo test --locked --offline -p aui-host -p aui-compositor -p aui-input
python3 -Bu tools/aurora.py build --features framebuffer
python3 -Bu tools/aurora.py ktests
for n in 1 2; do
    python3 -Bu tools/aurora.py run --features framebuffer --accel kvm --timeout 180
done
python3 -Bu tools/aurora.py check
python3 -B -m unittest discover -s tools -p 'test_gpu*.py'
```

若要同时取证 G8，给每次 `run` 设置 `AURORA_QEMU_QMP` 为本机空闲端口，在下一次运行前保存该轮串口和三张截图。上述命令不会注入变异，也不执行完整系统矩阵。

**版本差异。** [双缓冲归档](../../aurora-os/build/verify-p2-baseline/release-dI703HTE/gpu-tests.log)和对应 WSL 副本的 GPU 工具均为 71/71。12 月 30 日 23:58 复跑 Windows 工作区时，`tools/test_gpu.py` 已增加两项压力测试。73 项中 71 项通过，`test_stress_needs_all_fenced_submissions` 失败，`test_stress_trace_requires_every_transfer_and_exact_damage` 因缺少 `check_stress_trace` 报错。这两项另行跟踪。

## 双窗回放与取证（2026-12-31）

本节针对 **`framebuffer,aui-pair`**。普通 `framebuffer` 的重连试验仍只读回样本。双窗试验由 [`composite::exercise`](../../aurora-os/kernel/src/ktests/display/surface_pair/clients/release/composite.rs) 调用同一套 Ring 3 绘图客户，内核代行窗口服务，脚本直接调用 [`Router`](../../aurora-os/crates/aui-input/src/lib.rs)。显示输出走 `submit::present_rects`。截图证明 QEMU 显示内容，不能据此推断设备扫描完成的时刻。

### 原八帧版本的缓冲所有权

1. 客户在空闲槽画完后应答，封存该槽。服务核验连接与票据，从只读映射逐页复制。读完第 64 页时尚余 11 页，此时请求释放排队帧、释放已有的当前帧或再次绘制，客户均须拒绝。该限制依赖客户遵守协议。
2. 每窗私有快照为 307,200 字节，两个窗口共 614,400 字节。[合成器](../../aurora-os/crates/aui-compositor/src/lib.rs)的 `composite_xrgb` 只在本次调用中借用快照。服务另持一个 520 × 400 × 4 字节的目标，像素占 832,000 字节，按 4 KiB 页向上取整为 204 页。上述是缓冲大小，不含分配器开销，也不计入客户端 Job 或服务端只读映射页数。
3. `update` 先用错误的持有者代次提交。提交须拒绝，显示点 (180,80) 仍为旧蓝色，原矩形批次保留，再次合成须失败。用正确持有者重试成功并核对显存后才确认 B 的新帧。A 的槽 0 此时仍未收到释放，B 可继续绘制。A 收到匹配回执后才恢复。

| 阶段 | 自底向上的画面 | 键盘焦点 | 抓取者 |
|---|---|---|---|
| overlap | 红 A、蓝 B | B | 无 |
| hold | 金 A、蓝 B | B | 无 |
| update | 金 A、绿 B | B | 无 |
| resume | 红 A、蓝 B | B | 无 |
| raise | 蓝 B、红 A | A | A |
| drag | 蓝 B、移至 (260,10) 的红 A | A | 无 |
| close-a | 蓝 B | B | 无 |
| close-b | 背景 | 无 | 无 |

[八帧对照图](p2-composite.png)取自 `shots-2`。每窗在局部 y=127、x=101…132 另有白线。宿主按表中层序独立生成期望图，在 1280 × 800 截图的左上 520 × 400 内逐点核对，包含遮挡处、旧窗位置和目标边界。区域外不在双窗判据内。图案、D2、D4、计算器 G8 由同轮另三张截图检查。

### 如何判断一次失败

[采集器](capture_p2_composite.py)对每个锚点只截图一次。它要求 189 个不同用例的开始与结果逐一对应，汇总、串口判定、退出码、运行表、变体和 ELF 摘要相符。双客户启动、八帧和零用量清退都必须出现在同一条 `t_surface_map` 用例内。只有完整通过才报告成功。[归档复核](audit_p2_composite.py)还会按已知结果检查保留的失败轮，复核脚本返回 0 表示记录与[结果表](p2-composite.txt)相符。

- `shots-1` 的镜像摘要为 `19516975f33e`，运行摘要为 `3645b1a41154`，排除。其后每轮独立分配输出目录、测试盘和 QMP 端口。第 2 至 6 轮使用同一 ELF `37103ef4edcb`，四轮 189/189。第 3 轮双窗通过，仍以整轮 188/189 记录。[跨核等待](../../aurora-os/kernel/src/ktests/sched/sched.rs)当次慢轮 29/200，高于 10% 上限。未更改调度器或门槛。
- 变异只改独立副本中的 [`composite.rs`](../../aurora-os/kernel/src/ktests/display/surface_pair/clients/release/composite.rs)，每次只应用一份补丁。下表三轮均为 **188/189，FAIL(35)**，只有 `t_surface_map` 失败。串口所列十项资源前后一致。

| 变异与 ELF | 最后通过的帧 | 必须命中的下一处错误 |
|---|---|---|
| [按下 A 后焦点仍给 B](../../aurora-os/build/verify-p2-baseline/composite-gHahl8r6/negative/focus.diff) `60cdb5d28839` | resume | 双窗切焦或置顶 |
| [移动直接交给命中窗口](../../aurora-os/build/verify-p2-baseline/composite-gHahl8r6/negative/grab.diff) `6813d5c29f89` | raise | 双窗拖动抓取或抬起 |
| [快照固定读槽 0](../../aurora-os/build/verify-p2-baseline/composite-gHahl8r6/negative/stale.diff) `5ed9dd1852ba` | overlap | hold 的 (20,20) 为旧红色，期望金色，随后报双窗逐像素对账 |

首次抓取变异另有 `t_signal_roundtrip` 失败，187/189。首次错槽变异在进入双窗前报“绘图进程回收”，不计为错槽检出。两项各用原变异的完整 ELF 摘要复跑，分别得到表中结果。变异副本还原后为另一 ELF `06a1a44386d9`，189/189，未取 QMP 截图。原副本随后用加强后的判据实跑 `shots-6`，完整摘要仍与 `shots-2` 相同。

### 离线复核与重新取证

在 `aurora-os/` 中运行。离线命令使用本机 [composite-gHahl8r6 归档](../../aurora-os/build/verify-p2-baseline/composite-gHahl8r6/)。`source.sha256` 仅覆盖归档时与隔离副本逐字节相同的九个关键文件。两处 `tools/aurora.py` 版本有差异，保留了各自的实测结果。

```bash
set -euo pipefail
export PYTHONIOENCODING=utf-8 PYTHONUTF8=1
review=../doc/aui-review
trial=build/verify-p2-baseline/composite-gHahl8r6
(cd "$trial" && sha256sum -c SHA256SUMS)
sha256sum -c "$trial/source.sha256"
(cd "$review" && sha256sum -c "../../aurora-os/$trial/review.sha256")
python3 -B "$review/audit_p2_composite.py" "$trial" | diff -u "$review/p2-composite.txt" -
python3 -B -m unittest discover -s "$review" -p 'test*composite.py'
```

实跑需要 KVM、离线工具链与独立工程副本。将 `review` 指向本工作区的 `doc/aui-review` 绝对路径，再执行以下命令。该轮内核构建使用[归档的 Cargo 包装脚本](../../aurora-os/build/verify-p2-baseline/composite-gHahl8r6/cargo-kernel)，只为内核设置优化等级 1。每次采集会新建输出目录和同名加 `-build` 的目录。失败时保留原目录，另取新名字复跑。

```bash
export PYTHONIOENCODING=utf-8 PYTHONUTF8=1 CARGO_NET_OFFLINE=true
export AURORA_CARGO="$PWD/build/cargo-kernel"
test -x "$AURORA_CARGO"
python3 -Bu tools/aurora.py build --features framebuffer,aui-pair
python3 -Bu tools/aurora.py ktests
out=$(mktemp -d "$PWD/build/pair.XXXXXXXX")
python3 -Bu "$review/capture_p2_composite.py" "$out/shots"
python3 -Bu tools/aurora.py check
```

复跑变异时另用一份独立的工程副本。令 `patches` 指向归档下 `negative/` 的绝对路径。以下命令只应作用于该副本，须在同一个 shell 中保留上面的 UTF-8、离线设置，并将 `AURORA_CARGO` 指向原包装脚本的绝对路径。一次只选 `focus`、`grab`、`stale` 中的一项，退出时撤销该项补丁。命令检查到预期失败时才返回成功。

```bash
(
    set -eu
    variant=stale
    src=kernel/src/ktests/display/surface_pair/clients/release/composite.rs
    out=$(mktemp -d "$PWD/build/$variant.XXXXXXXX")
    patch --batch --forward --fuzz=0 "$src" "$patches/$variant.diff"
    trap 'patch --batch -R --fuzz=0 "$src" "$patches/$variant.diff"' EXIT
    rc=0
    AURORA_BUILD="$out" python3 -Bu tools/aurora.py run \
        --features framebuffer,aui-pair --accel kvm --timeout 180 || rc=$?
    test "$rc" = 1
    PYTHONPATH="$review" python3 -B - "$out" "$variant" <<'PY'
from pathlib import Path
import sys
from audit_p2_composite import check_mutation, read_run
log, sha, _, failed = read_run(Path(sys.argv[1]))
if failed != {"t_surface_map"}:
    raise SystemExit(f"unexpected failures {failed}")
print(sha, check_mutation(log, sys.argv[2]))
PY
)
```

静态检查 56/56，相关 Rust 宿主包归档 144/144。Windows 最终复核的双窗脚本 14/14，含保存探针合计 21/21，当前 GPU 工具 76/76。系统矩阵没有取得最终判定表。上述变异命令整理自本轮分步运行，WSL 停止后未整段重跑。

## 快照中断与永久丢失释放回执（2026-12-31）

在目前的 [Ring 3 试验](../../aurora-os/kernel/src/ktests/display/surface_pair/clients/release/composite.rs)中，每窗有已发布和暂存两块私有快照。每块有效数据为 75 页，分配器实际取 128 页。前 64 页复制完、余下 11 页尚未开始时，如果客户已退出，服务保留上一张完整画面。[中断试验](../../aurora-os/kernel/src/ktests/display/surface_pair/clients/release/composite/abort.rs)还验证了撤销映射后可从旧快照重画。随后销毁桌面并归还输出权，再开始下一项试验。

### A 的第一张释放回执始终不送达

[丢回执试验](../../aurora-os/kernel/src/ktests/display/surface_pair/clients/release/composite/loss.rs)先开 B，再开 A。A 的槽 0（序号 1）退役后，服务仅保存一张待发票据。槽 1（序号 2）仍是当前帧。每次重试都会验证绘制被拒、两个槽的像素哨兵未变，并从客户控制页读回两个占用序号。B 独立完成两次换帧，每次都退还自己的旧槽。

| 画面 | 自底向上 | 焦点 / 抓取 | A 待发释放 | Job / 服务映射 / 快照，单位为页 |
|---|---|---|---:|---:|
| lost | 蓝 B、金 A | A / A | 1 | 306 / 300 / 512 |
| progress | 绿 B、金 A | A / A | 1 | 306 / 300 / 512 |
| again | 蓝 B、金 A | A / A | 1 | 306 / 300 / 512 |
| alone | 绿 B | B / 无 | 0 | 153 / 150 / 256 |
| fresh | 绿 B、红 A | 新 A / 无 | 0 | 306 / 300 / 512 |
| empty | 背景 | 无 / 无 | 0 | 0 / 0 / 0 |

![丢回执试验第 3 轮，六张 520 × 400 的 QMP 原始裁剪](p2-loss.png)

关闭旧 A 时，服务主动释放抓取、取消待发项、关闭窗口、回收进程并撤销映射。重叠点 (180,80) 应命中 B，原 A 独占的 (30,30) 应命中背景。VMO、地址空间页表及测试缓冲的模块计数必须回到只开 B 时的读数。快照列为测试模块相对开窗前的物理页增量，不含合成目标。服务只读映射与客户共享表面，三列不能直接相加当作物理用量。

重连时保留的旧票据副本只用于注入。旧 A 与新 A 的 PID 都是 1，首帧都是槽 0、序号 1。首次提交后先用旧票据尝试确认。新首帧已被第二帧替换后，再用旧票据尝试释放。两次均须拒绝。随后用新票据合法释放，第三帧才能复用槽 0。上述流程验证了显式关窗和重连，未定义自动超时策略。

### 负样本与复核

七个独立变异均为 **188/189，FAIL(35)**。只允许 `t_surface_map` 失败，十项资源读数必须前后一致。[复核脚本](audit_p2_loss.py)对照正常轮逐条核对错误前的记录，检查首个错误原因和失败位置。每项变异只改变试验副本，实际改动见下表。旧票据两项用可成功的当前票据替换本应拒绝的输入，验证试验可以识别错误放行。

| 变异 | 报错前最后一张丢回执画面 | 预期报错 |
|---|---|---|
| [关窗漏撤待发项](../../aurora-os/build/verify-p2-baseline/loss-bsrmQOEJ/negative/ticket/mutation.diff) | again | 丢失回执关窗未回到 B 基线 |
| [旧释放换成新票据](../../aurora-os/build/verify-p2-baseline/loss-bsrmQOEJ/negative/stale/mutation.diff) | alone | 丢失回执旧释放解锁新连接 |
| [提前释放槽 0](../../aurora-os/build/verify-p2-baseline/loss-bsrmQOEJ/negative/slot/mutation.diff) | 尚未记录 lost | 服务只读像素 |
| [额外占用一个快照页](../../aurora-os/build/verify-p2-baseline/loss-bsrmQOEJ/negative/snapshot/mutation.diff) | 尚未记录开窗 | 丢失回执快照页账 |
| [只清空槽 1 的序号](../../aurora-os/build/verify-p2-baseline/loss-bsrmQOEJ/negative/occupied/mutation.diff) | 尚未记录 lost | 丢失回执期间双槽序号变化 |
| [关窗保留抓取](../../aurora-os/build/verify-p2-baseline/loss-bsrmQOEJ/negative/grab/mutation.diff) | again | 丢失回执关窗后焦点或抓取残留 |
| [旧确认换成新票据](../../aurora-os/build/verify-p2-baseline/loss-bsrmQOEJ/negative/confirm/mutation.diff) | alone | 丢失回执旧确认推进新连接 |

在 `aurora-os/` 执行[计划附录中的复核命令](../aui-plan.md#p2-离线复核)。历史版本用 `p2_loss.py` 采集中断 5 帧、永久丢回执 6 帧、常规 8 帧和图案、D2、D4、G8 所需的另 3 张图。当前版本请用下节的 25 帧采集器。

## 连续拒绝、恢复和放弃重试（2026-12-31）

[内核试验](../../aurora-os/kernel/src/ktests/display/surface_pair/clients/release/composite/retry.rs)让 B 先开窗、A 后开窗。A 位于上层。两窗都是 240 × 320，初始位置分别是 B (160,50)、A (20,20)。下表的矩形数只计成功提交。串口里的 `pending=2` 表示**同一批的两个输出矩形**。每个客户各有一张当前帧和一张排队帧。显示提交在持有者检查处被拒，设备未接收这批数据。

| QMP 画面 | 屏幕上自底向上 | 本次成功提交的矩形数 | 仍待处理的内容 |
|---|---|---:|---|
| baseline | 蓝 B、红 A | 5 | 无 |
| denied | 蓝 B、红 A | 0 | 原位置的绿 B、金 A 被拒 4 次。另有 A 旧位置和新位置的损伤 |
| recovered | 绿 B、原位置的金 A | 2 | 两处移窗损伤 |
| deferred | 绿 B、移至 (260,10) 的金 A | 2 | 无 |
| abandoned | 绿 B、移窗后的金 A | 0 | 蓝 B、移窗后的红 A 被拒 4 次 |
| detached | 绿 B、移窗后的金 A | 0 | 两窗已关，桌面仍持有显示权，最后一批未提交 |

**每次拒绝后的检查。** [`deny`](../../aurora-os/kernel/src/ktests/display/surface_pair/clients/release/composite/retry.rs#L30)要求原矩形序列不变，拒绝重新合成，旧显存和待提交目标分别按独立参考图逐像素读回。两个客户各自拒绝提前释放当前帧、提前释放排队帧和再次绘制。服务读取控制页核对双槽序号，抽查共享表面各页首尾。Job 页数、进程数、服务映射及 VMO、地址空间页表、测试模块活页数均须保持稳定。

**恢复和清退。** 恢复时只重试原目标。成功上屏并核对显存后才确认序号 2，释放序号 1。另一次提交处理移窗。随后两客户在槽 0 写序号 3，第二组拒绝期间槽 1 仍是当前帧。关闭 A 后检查 B 单窗资源基线和焦点。关闭 B 后核对路由为空、提交计数不变、原批仍在、显存未变。此流程只适用于整张桌面退出，未验证单窗关闭后继续重试旧批的服务策略。

**最后一张图的时点。** [`detached` 的显存读回和截图标记](../../aurora-os/kernel/src/ktests/display/surface_pair/clients/release/composite/retry.rs#L172)位于 [`submit::release`](../../aurora-os/kernel/src/ktests/display/surface_pair/clients/release/composite.rs#L392) 之前。最后一批随桌面销毁，未确认成功，也未清屏。[退出后的检查](../../aurora-os/kernel/src/ktests/display/surface_pair/clients/release/composite.rs#L413)覆盖表面数、地址空间数、空闲帧、句柄数、VMO 数和显示权。[还原轮串口](../../aurora-os/build/verify-p2-baseline/retry-apG3sgCa/restored/serial.log#L792)依次记录 `frame=detached` 和 `done ... owner=none`。没有销毁后画面的独立证据。

### 连续拒绝时的负样本

五次变异在独立副本串行执行，每次还原再进行下一项。每轮只允许 `t_surface_map` 失败，十个资源读数须与该轮入口一致。[离线复核](audit_p2_retry.py)对照正常轮的中断、丢回执和拒绝记录，检查首个失败位置、原因、189 项用例、运行次序、退出码与完整 ELF 摘要。

| 变异 | 检出位置及结果 |
|---|---|
| [deferred](../../aurora-os/build/verify-p2-baseline/retry-apG3sgCa/negative/deferred/mutation.diff) | 第 3 次拒绝时清掉移窗损伤，报“拒绝期间覆盖在途批次或丢失后续损伤” |
| [target](../../aurora-os/build/verify-p2-baseline/retry-apG3sgCa/negative/target/mutation.diff) | 第 3 次拒绝后旧显存检查已通过，改坏待提交目标 (0,0)，实际为黑色，应为 `#172330` |
| [confirm](../../aurora-os/build/verify-p2-baseline/retry-apG3sgCa/negative/confirm/mutation.diff) | 首次拒绝时提前确认 A 的第 2 帧，报“拒绝期间当前帧或排队票据变化” |
| [snapshot](../../aurora-os/build/verify-p2-baseline/retry-apG3sgCa/negative/snapshot/mutation.diff) | 关闭 A 时仍持有其快照，报“放弃重试后未回到 B 基线” |
| [abandon](../../aurora-os/build/verify-p2-baseline/retry-apG3sgCa/negative/abandon/mutation.diff) | 放弃重试后仍提交被拒批次，关掉两窗后报“放弃重试后路由残留或误提交” |

### 采集与复核

复跑使用上文的 UTF-8、KVM、离线设置和[本次 Cargo 包装脚本](../../aurora-os/build/verify-p2-baseline/retry-apG3sgCa/cargo-kernel)。独占工程副本，`review` 指向本工作区 `doc/aui-review` 的绝对路径。四段回放在同一次启动中完成，另存三张设备截图。每张双窗截图核对左上角 520 × 400 目标区域。

```bash
set -euo pipefail
export PYTHONIOENCODING=utf-8 PYTHONUTF8=1 CARGO_NET_OFFLINE=true
export AURORA_CARGO="$PWD/build/cargo-kernel" AURORA_QEMU=/usr/bin/qemu-system-x86_64
test -x "$AURORA_CARGO"
out=$(mktemp -d "$PWD/build/retry.XXXXXXXX")
python3 -Bu tools/aurora.py build --features framebuffer,aui-pair
python3 -Bu tools/aurora.py ktests
python3 -Bu "$review/p2_retry.py" "$out/shots"
python3 -B "$review/p2_retry.py" "$out/shots" --verify
python3 -Bu tools/aurora.py check
```

本机[九份结果](p2-retry.txt)包含 19 帧对照与 25 帧首轮、五项变异、还原轮、复跑轮。按[计划附录](../aui-plan.md#p2-离线复核)复核。[离线输出](../../aurora-os/build/aui-appendix/eeLive3S/retry.txt)与[另读 WSL 原盘的输出](../../aurora-os/build/aui-appendix/eeLive3S/retry-images.txt)都与九份记录逐行相同。仅后者用 `--images` 从每份 ESP 读取内核，并比较五个失败轮留存的故障 ELF。[独立字节比较](../../aurora-os/build/aui-appendix/eeLive3S/elf-compare.log)显示首轮和还原轮的差异仅在非装载的 `.strtab`。还原轮与复跑轮仍须完整摘要相等。

## 单窗 Ring 3 服务中断与重启

本节只覆盖一次启动中的前三帧。随后 25 帧仍由内核代行双窗服务。以 [ADR-362](../../aurora-os/docs/adr/ADR-362-显示提交落地.md) 的同步 framebuffer 实现为准。客户和服务分属两个进程，内核父任务安排启动、映射、同步屏障和表面销毁。服务通过 96 号调用取得显示权，经 95 号调用提交目标。父任务尝试抢占或归还均被拒绝。

[启动流程](../../aurora-os/kernel/src/ktests/display/surface_pair/clients/service.rs#L74)通过 16 号转交输出句柄。原名失效，新句柄只含 `RIGHT_READ | RIGHT_TRANSFER`。服务有只读源和可写目标各 75 页，客户没有目标映射。两进程含各自启动页共占 Job 231 页。每代服务退出都要回到单客户 78 页和 1 个进程。[内核](../../aurora-os/kernel/src/ktests/display/surface_pair/clients/service.rs#L354)另对照表面、地址空间、页表、地址保留、句柄、父任务拥有资源及 VMO 七项基线。

| 服务记录 | 客户共享源 | 服务目标 | QMP 输出 | 累计提交 / 字节 |
|---|---|---|---|---:|
| `sealed` | 蓝 | 红 | 红 | 1 / 307,200 |
| `pending` | 蓝 | 蓝 | 红 | 1 / 307,200 |
| `restarted` | 绿 | 金 | 金 | 2 / 614,400 |

[三张截图](p2-service.png)各核对 240 × 320 像素。源和目标颜色来自内核逐页检查。第一代复制蓝帧后停在屏障，父任务用 18 号调用终止服务，退出码 137，映射数降为零。第二代复用 PID 与任务槽，进程代次和任务 ID 都变化。取得显示权后重放旧任务清退，检查新持有者仍有效。第二代经 97 号主动归还后退出，退出码 0。两个退出路径都检查清退期间没有额外提交。没有单独采集被杀到重启之间的屏幕。

### 单窗服务故障复核

[复核器](audit_p2_service.py)逐轮核对登记的 189 项测试、首个失败所在用例、阶段和完整错误文本。阶段号表示故障前已完成的 `aui-service` 记录数。容量测试完成后必须有三次映射，重启时还有两次。有效负样本只允许一条致命错误，必须是 `t_surface_map` 内的指定故障，随后立即报告该用例失败，不得进入双缓冲回放。

| 故障和变异 | 阶段及最后成功记录 | 唯一允许的错误 |
|---|---|---|
| [rights](../../aurora-os/build/verify-p2-baseline/service-jP9ZVHHE/negative/rights/mutation.diff) 给输出句柄多授 `RIGHT_MAP` | 0，已映射，尚无 `start` | 窗口服务输出授权 |
| [snapshot](../../aurora-os/build/verify-p2-baseline/service-jP9ZVHHE/negative/snapshot/mutation.diff) 覆盖目标第 64 页最后一个像素 | 1，`start` | 窗口服务快照被改写 |
| [pending](../../aurora-os/build/verify-p2-baseline/service-jP9ZVHHE/negative/pending/mutation.diff) 将应留在服务内的蓝帧提前提交 | 2，`sealed`，尚无 `pending` | 窗口服务提交次数或字节 |
| [reap](../../aurora-os/build/verify-p2-baseline/service-jP9ZVHHE/negative/reap/mutation.diff) 跳过任务回收时的显示权撤销 | 3，`pending`，尚无 `killed` | 窗口服务异常退出未归还显示权 |
| [stale](../../aurora-os/build/verify-p2-baseline/service-jP9ZVHHE/negative/stale/mutation.diff) 清退时误用新任务 ID | 4，`killed`，两次重映射后尚无 `restart` | 旧任务清退误伤新服务 |

[外层判据](../../aurora-os/kernel/src/ktests/display/surface_pair.rs#L169)按顺序对比表面、地址空间、页表、地址保留、空闲物理页、句柄、父任务拥有资源、残留进程、残留 Job 和 VMO 数量。每轮十项必须分别等于本轮入口值。空闲物理页允许跨轮不同。将串口按文本换行规则归一后，运行留档及崩溃日志均须逐字节相同。

首次 [reap](../../aurora-os/build/verify-p2-baseline/service-jP9ZVHHE/negative/reap/serial.log#L2059) 在 188/189 汇总之后又报告性能标定无法区分 1 次和 4 次，比例乘 100 为 183。脚本单独核对该偏差并标记 `EXCLUDED`，不将其计入五项有效故障。用原启动盘副本和同一份故障 ELF `52fdccbd9498` [复跑](../../aurora-os/build/verify-p2-baseline/service-jP9ZVHHE/negative/reap-repeat/serial.log#L718)，未重编译，比例乘 100 为 399，仅出现预期错误。性能偏差不归因于服务。

两次 `reap` 的[运行后磁盘比较](../../aurora-os/build/verify-p2-baseline/service-jP9ZVHHE/disk-compare.log)显示，ESP 读回的 7 个文件逐字节相同。两盘在 LBA 2336 和 264192 有差异，后者的启动状态字段 `failed` 从 1 变为 2。复跑沿用了首次运行后的磁盘状态，整盘摘要不同。

### 复核单窗归档

从 `aurora-os/` 运行。第一条只复核单轮正常回放，第二条按[计划附录](../aui-plan.md#p2-离线复核)核对全部 12 份记录。默认读归档内的 `images.zip`，也可通过 `--images` 指定同结构目录或 ZIP。每份启动分区内核都须匹配运行记录的完整 SHA-256，六个失败轮另查故障 ELF。普通 `framebuffer` 对照独立核验。磁盘核对范围限于 ESP 内核内容。

```bash
export PYTHONIOENCODING=utf-8 PYTHONUTF8=1
trial=build/verify-p2-baseline/service-jP9ZVHHE
python3 -B ../doc/aui-review/p2_service.py "$trial/shots-2" --verify
python3 -B ../doc/aui-review/audit_p2_service.py "$trial"
```

重新取证时，在独占副本里沿用上文的离线构建与 KVM 设置，使用 `p2_service.py` 替换 `p2_retry.py`。每轮结束将截图、串口、运行记录、启动盘和失败时的故障 ELF 转存到工作区，核对后清理该轮 WSL 文件。设备图案、D2、D4、G8 与服务三帧、双窗 25 帧分别判定。

## 复制中改写与双窗服务重连

### 单窗怎样拒绝拼接帧

[单窗服务](../../aurora-os/kernel/src/ktests/display/surface_pair/clients/service.rs#L266)在复制过程中停两次，每次独立构造一张拼接帧。第一次先复制蓝色的前 65,536 个像素，客户将整张源改成金色，服务再复制余下的 11,264 个像素。第二次只复制一个绿色像素，客户改成蓝色，服务再复制余下的 76,799 个像素。前一个切口位于第 64 页末尾，后一个位于第一页内。

父任务检查切口和目标的两段颜色。服务在 Ring 3 比较私有目标与此时已稳定的共享源，自行决定是否调用 95 号提交。[串口](../../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/shots-1/serial.log#L715)中两次均为 `rejected=1`，累计 1 次、307,200 字节。显存和 QMP 截图仍为红色。每次拒绝后整帧重拷，拒绝标志必须清零。第二张重拷的蓝帧在提交前被中断。这两个切口验证了屏障控制下的改写，持续写入或比较期间再次改写仍未验证。

### 两代服务与八次旧票据检查

[双窗用例](../../aurora-os/kernel/src/ktests/display/surface_pair/clients/release/duo.rs)由第三个 Ring 3 进程读取 A、B 各两个只读源槽，在独立目标中合成并提交。每张表面 75 页，服务占 378 页，两客户各 153 页。父任务安排映射、同步和票据转送，逐像素核对目标与显存。[QMP 复核](p2_live.py)按独立的颜色、裁剪和遮挡规则检查 240 × 320 像素。B 从 (80,80) 开始，遮住 A 的白线。B 的白线可见范围为 y=207、x=181 至 212。

| 取证点 | 私有目标 A / B | 屏幕 A / B | 累计提交 | 在下一帧之前检查 |
|---|---|---|---:|---|
| `duo-live` | 红 / 蓝 | 红 / 蓝 | 1 | 确认两窗首帧 |
| `duo-pending` | 金 / 绿 | 红 / 蓝 | 1 | 终止服务，两个待提交帧仍占槽 |
| `duo-resume` | 尚未合成 | 红 / 蓝 | 1 | 新服务同 PID 换代，显示权已重新取得 |
| `duo-first` | 绿 / 金 | 绿 / 金 | 2 | 两客户各拒绝旧确认 1，再接受新确认 1 |
| `duo-second` | 蓝 / 红 | 蓝 / 红 | 3 | 各拒绝旧确认 2、旧释放 1，对应的新票据均生效 |
| `duo-reuse` | 金 / 绿 | 金 / 绿 | 4 | 各拒绝旧释放 2，再接受新释放 2 |

第一次服务被终止时退出码为 137，显示权已归还，Job 从 684 页、3 个进程降为 306 页、2 个进程。两客户均拒绝提前释放当前槽和排队槽，绘图也未抢占这两个槽。原客户显式退出，Job 回零后才重建三个进程。[首轮两代连接](../../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/shots-1/serial.log#L735)中 A、B、服务分别复用 PID 0、1、2，进程代次分别从 11、10、3 变为 12、11、4。第二代服务主动归还显示权，退出码为 0，累计提交 1,228,800 字节，最后 Job 和进程均归零。

旧当前帧与新首帧同为槽 0、序号 1。旧在途帧与新第二帧同为槽 1、序号 2。重放时只有连接代次不同。[确认](../../aurora-os/kernel/src/ktests/display/surface_pair/clients/release/duo.rs#L172)在新帧已显示、尚待确认时重放。[释放](../../aurora-os/kernel/src/ktests/display/surface_pair/clients/release/duo.rs#L308)等到新一代同号帧已经退役才重放。拒绝旧释放后核对槽序号、绘图阻塞和两槽各页首尾像素，再送合法释放。第一次释放后在槽 0 实画序号 3。第二次释放后核对成功应答，未再绘制槽 1。

### 单项故障与预期阶段

[复核器](audit_p2_live.py)从容量测试通过处开始，依次比对映射记录和服务事件，忽略串口行号。单窗首次映射 3 张表面，重启再映射 2 张。双窗每代映射 9 次。只有登记的 189 项全部跑完、仅 `t_surface_map` 失败、唯一致命错误紧接下表指定阶段、十项资源分别回到入口值，才接纳为有效负样本。失败后不得继续后面的 25 帧回放。

| 独立变异 | 最后完成的记录 | 预期错误 |
|---|---|---|
| [cut](../../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/negative/cut/mutation.diff) 第二个切口多复制一个像素 | `split64` | 窗口服务未停在指定像素 |
| [tail](../../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/negative/tail/mutation.diff) 跳过后缀复制 | `sealed` | 窗口服务未形成拼接帧 |
| [leak](../../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/negative/leak/mutation.diff) 提交已判为拼接的目标 | `sealed` | 窗口服务误提交拼接帧 |
| [overlay](../../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/negative/overlay/mutation.diff) 前景错读 A 的源 | `aui-duo: start` | 双窗服务目标合成错误 |
| [pending](../../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/negative/pending/mutation.diff) 提前提交第二批 | `duo-live` | 双窗服务提交次数或字节 |

票据故障每次只将一次旧票重放的实参换成同槽、同序号的新票。客户会接受这张有效票，试验必须当场报错。这样可以证明对应拒绝检查确实执行。正常轮仍用原来的旧票和新票逐对验证。下表每个链接对应一次独立启动的变更记录，复核时还要核对替换的客户、操作和票据。

| 重放操作 | A 的变异 | B 的变异 | 最后成功帧 | 唯一错误中的操作 |
|---|---|---|---|---|
| 槽 0，确认 1 | [confirm-a](../../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/negative/confirm-a/mutation.diff) | [confirm-b1](../../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/negative/confirm-b1/mutation.diff) | `duo-first` | 旧确认被接受 |
| 槽 1，确认 2 | [confirm-a2](../../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/negative/confirm-a2/mutation.diff) | [confirm-b](../../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/negative/confirm-b/mutation.diff) | `duo-second` | 旧确认被接受 |
| 槽 0，释放 1 | [release-a](../../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/negative/release-a/mutation.diff) | [release-b](../../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/negative/release-b/mutation.diff) | `duo-second` | 旧释放被接受 |
| 槽 1，释放 2 | [inflight-a](../../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/negative/inflight-a/mutation.diff) | [inflight](../../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/negative/inflight/mutation.diff) | `duo-reuse` | 在途旧释放被接受 |

完整错误还要匹配客户名，例如 `双窗 A 旧确认被接受`。两次确认靠帧顺序区分。确认 2 和释放 1 都停在 `duo-second`，靠操作名区分。[复核测试](test_audit_p2_live.py)交叉替换八项记录，另测错补丁、额外失败、错盘、重复运行、错序和资源变化。

**排除两轮。** [早期试跑](../../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/pilot/serial.log#L752)在槽 0 复用前只报告六次拒绝。首次 [leak](../../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/negative/leak/serial.log#L1926) 在目标故障之外又出现 `t_signal_roundtrip` 失败，`SIGCHLD记录/精确选中=false`，为 187/189。使用该轮运行后的磁盘副本和同一故障 ELF `7657d9cecade` [复跑](../../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/negative/leak-repeat/serial.log#L717)，仅在 `sealed` 后报误提交，188/189。信号测试偏差未能重现，原因未确定。

## 保留客户进程，只重启服务

**同一个客户、槽号和序号可以在重启前后各出现一次。** [本轮试验](../../aurora-os/kernel/src/ktests/display/surface_pair/clients/release/duo.rs#L492)仅创建一次 A、B 和四张源表面。客户 A 的 PID 为 0、代次为 13，B 的 PID 为 1、代次为 12。两名客户在服务退出后、替代服务退出后均保留原地址空间、映射权限和物理页，各占 153 页。服务复用 PID 2，代次从 5 增至 6。下表各阶段取自[首轮串口](../../aurora-os/build/verify-p2-baseline/stay-MQzgJbUl/shots-1/serial.log#L764)。

| 时点 | 进程 / Job 页数 | 可观察的结果 |
|---|---|---|
| `stay-live` → `stay-pending` | 3 / 684 | 已显示红、蓝。金、绿已合成但未提交，两个客户各占满两槽。 |
| `killed` | 2 / 306 | 旧服务退出 137，无显示持有者。两窗均拒绝提前释放和再画，源槽各页首尾的样本保持原值。 |
| `stay-resume` | 3 / 684 | 新服务取得显示权，仍显示红、蓝，累计提交 1 次。只增加服务的四张只读源映射和一张目标映射。 |
| `rebound` | 3 / 684 | 两客户各拒绝同代绑定，接受 5 → 6，四槽清零。再各拒绝以 5 为预期旧代、以 7 为目标的过期请求。 |
| `stay-first` → `stay-second` | 3 / 684 | 先画槽 0 序号 1，再画槽 1 序号 2。各拒绝旧确认 1、2 和旧释放 1，合法票据生效。 |
| `stay-reuse` → `stay-fourth` | 3 / 684 | 槽 0 重画序号 3。各拒绝旧释放 2，合法释放后槽 1 重画序号 4。累计提交 5 次、1,536,000 字节。 |
| `released` → `done` | 2 / 306 → 0 / 0 | 服务主动归还显示权并正常退出。两个客户最后退出。 |

[客户程序](../../aurora-os/kernel/src/ktests/display/surface_pair/clients/release.rs#L39)把票据中的服务代次和当前绑定代次分开保存。父任务在旧服务清退、新服务尚未开始合成时才发送换代请求。客户检查身份、预期旧代和严格递增的新代，成功时重置最后提交序号、确认序号与两槽占用。[重放旧票](../../aurora-os/kernel/src/ktests/display/surface_pair/clients/release/duo.rs#L172)时只改变服务代次，随后立即送达合法票据。拒绝旧释放后还要确认槽状态未变、绘图仍受阻。此试验依赖父任务串行授权，未验证服务跨 PID、代次回绕、并发换代或异步设备仍在读取时的回收。

### 存活客户的五项故障

每轮只改[隔离副本](../../aurora-os/build/verify-p2-baseline/stay-MQzgJbUl/batch.py)一处。[复核器](audit_p2_stay.py)核对变更文件和替换内容、故障前所有服务事件及映射次数、唯一错误、十项资源、启动盘与崩溃 ELF。五轮均为 188/189、FAIL(35)，只有 `t_surface_map` 失败。正常轮重放八张旧票，其中两处另做新票替换试验。

| 故障 | 最后一帧 | 必须紧接着出现的错误 |
|---|---|---|
| [epoch](../../aurora-os/build/verify-p2-baseline/stay-MQzgJbUl/negative/epoch/mutation.diff) 放行同代绑定 | `stay-resume` | 存活客户未拒绝同代绑定 |
| [slots](../../aurora-os/build/verify-p2-baseline/stay-MQzgJbUl/negative/slots/mutation.diff) 漏清槽 1 | `stay-resume` | 存活客户换代后槽未回收 |
| [confirm](../../aurora-os/build/verify-p2-baseline/stay-MQzgJbUl/negative/confirm/mutation.diff) 用新票替换 A 的旧确认 1 | `stay-first` | 双窗 A 旧确认被接受 |
| [release](../../aurora-os/build/verify-p2-baseline/stay-MQzgJbUl/negative/release/mutation.diff) 用新票替换 B 的旧释放 2 | `stay-reuse` | 双窗 B 在途旧释放被接受 |
| [replay](../../aurora-os/build/verify-p2-baseline/stay-MQzgJbUl/negative/replay/mutation.diff) 跳过当前代次比较 | `stay-resume` | 存活客户接受过期换代 |

[七张原尺寸截图](p2-stay.png)只展示 240 × 320 合成区域。逐像素预期由 [p2_stay.py](p2_stay.py) 独立生成。完整复核还比较三轮各 46 张 PPM 的全部字节，命令见[离线复核](../aui-plan.md#p2-离线复核)。`stay-pending` 与 `stay-resume` 分别拍在终止前和新服务取得显示权后，中间没有连续录像。

## 接入独立窗口服务前待决

- [持续写入与拼接帧风险](../aui-plan.md#p2-持续写入与拼接帧风险)已登记，暂停测试。单窗已有证据仅覆盖固定切口和比较期间源稳定的情况。票据序号用来识别提交及释放，不能据此推断共享页在读取期间未变。
- 约定局部损伤的坐标、矩形数量上限与缩放换缓冲规则。建议尺寸或缩放变化时另建缓冲，首帧完整提交后再退旧缓冲，额度不足则保留旧画面。
- 约定长期无应答的处理和断开条件。已验证两客户显式重连和客户存活时同 PID 服务换代。仍需验证服务额度耗尽与异步设备已接收提交但未完成的情况。
