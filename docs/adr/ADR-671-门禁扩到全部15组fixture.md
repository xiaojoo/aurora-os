# ADR-671: **门禁扩到全部 15 组 fixture** —— 并查出还有三个更深的问题

状态：**已采纳**（2026-12-09；`check 51/51`、**变异证红**）
关联：**ADR-670（第一道）**、ADR-669（根因）。

> 写作纪律：每条结论标【实测】。

## 1 扩到 15 组

**上一轮只守 `auicalc.elf`。而 `do_build_*` 生成的夹具共 15 组，都有同一个过期风险。**

```python
pairs = [
    ("probe.elf",     PROBE_ELF,     PROBE_FIXTURE),
    ("sseprobeb.elf", SSEPROBE_ELF,  SSEPROBE_FIXTURE_B),
    ("auicalc.elf",   AUICALC_ELF,   AUICALC_FIXTURE),
    # ... 共 15 组
]
```

## 2 **扩的过程中查出三个更深的问题**

### 2.1 **`do_build_heapprobe()` 也从未被调用**

```
do_build_sseprobe   def@594  calls@735
do_build_heapprobe  def@652  calls@(空)   <- 与 ADR-669 同一个毛病
do_build_mlprobe    def@672  calls@736
```

**与 `do_build_auicalc` 完全同一个形状。已接进 `_do_build_rest`。**

### 2.2 **`sseprobe` / `mlprobe` 是 A/B 双产物**

```rust
// 先构建 A 版、写进 SSEPROBE_FIXTURE
data = SSEPROBE_ELF.read_bytes();  SSEPROBE_FIXTURE.write_bytes(data)

// 再构建 B 版、写进 SSEPROBE_FIXTURE_B
data_b = SSEPROBE_ELF.read_bytes();  SSEPROBE_FIXTURE_B.write_bytes(data_b)
```

**而 `SSEPROBE_ELF` 是同一个路径 —— 第二次构建把它覆盖成 B 版。**

**所以它最终存的是 B 版，而门禁拿它去对 A 版的 fixture ⇒ 永远不等。**

**修法：改对 `_FIXTURE_B`。**

### 2.3 **11 个 fixture 确实已经过期了**【实测】

```
sseprobe.elf:   fixture 9 216   vs product 9 216     <- 大小相同、内容不同
auicalc.elf:    fixture 1 658 752 vs product 1 767 568
heapprobe.elf:  fixture 15 112  vs product 15 192
mlprobe.elf:    fixture 8 976   vs product 8 960
shell.elf:      fixture 152 560 vs product 161 592
notify.elf:     fixture 7 928   vs product 201 016
（共 11 个）
```

**`sseprobe.elf` 那一行是关键：大小相同、内容不同 ——**
**只比大小的门禁会放它过去。必须逐字节。**

## 3 **变异证红**【实测】

**把 `shell.elf` 的第 100 字节翻转一位（大小不变）：**

```
gate: [shell.elf: fixture 161592 bytes, build product 161592 bytes -- stale]
```

**它抓住了 —— 而一个只比大小的门禁会放它过去。**

**还原后 `OK`。**

## 4 读数

```
check: 51/51
check-assembly-fresh: 15 组全绿
全库宿主测试: 1241
12 个 fixture 已重建（5.8 MB 总计）
CRLF: 9（不变）
```

## 5 **为什么新 fixture 变大了 25–97 倍**【实测】

```
echoargs.elf:   7 656   -> 742 272  (97x)
execprobe.elf:  27 432  -> 760 536  (28x)
heapprobe.elf:  15 112  -> 874 408  (58x)
syncprobe.elf:  12 752  -> 747 376  (59x)
```

**而已跟踪的 `probe.elf` 本来就是 754 048 字节 ——**
**新产物与它同一个量级（都是带 debuginfo 的 debug 构建）。**

**而 `init.elf` 重建两次得同一个哈希 ⇒ 构建确定性，可提交。**

## 6 **诚实边界**

| 项 | 状态 |
|---|---|
| **门禁已扩到 15 组** | ✅ **已实测** |
| **`heapprobe` 已接进构建** | ✅ **已实测** |
| **A/B 双产物已改对 `_FIXTURE_B`** | ✅ **已实测** |
| **变异证红（只改一个字节）** | ✅ **已实测** |
| **`check`** | ✅ 51/51 |
| **12 个 fixture 已重建提交** | ✅ **5.8 MB** |
| **为什么旧 fixture 那么小** | ❌ **未查**（可能是旧工具链或另一组 flags）|

## 7 **一个必须说清楚的事**

**本片把 12 个 fixture 重建并提交了 —— 它们之前都是过期的。**

| 之前 | 现在 |
|---|---|
| 仓库里的 fixture 与当前工具链不一致 | ✅ **逐字节一致** |
| **而那可能就是很多「抖动」的真相** | ✅ **门禁会告诉下一个人** |

## 8 一个方法论

**「把一个门禁扩到全部对象」会把隐藏的问题一次曝光。**

| 做法 | 发现了什么 |
|---|---|
| 守 1 个 | 它过期了 |
| **守 15 个** | ✅ **11 个过期 + 1 个函数从未被调用 + 2 个 A/B 配错** |

**而那三类问题都是同一个毛病的不同面。**

## 9 **下一片该怎么做**

| # | 做法 | 为什么 |
|---|---|---|
| 1 | **重做「人眼验证真屏」** | ADR-668 想做的事被回归挡住了，现在环境干净 |
| 2 | **查为什么旧 fixture 那么小** | 可能是一个真的构建配置差异 |
| 3 | 做事件循环 | §3.2 的最后一块 |

## 10 未决

1. **旧 fixture 为何那么小未查**。
2. **事件循环未实现**。
3. **真屏未人眼验证**。
4. **G8 的「三棵树未跑」**（ADR-651）。
5. **`ExecStats.pixels` 仍无读取者**（ADR-648）。
6. **`t_heapprobe_heap` / `t_elf_load_run` FAIL**（既有）。
7. **`wrap` 与 `for_each_line` 仍两套**（ADR-522/604）。
8. **真机 0/51**。
9. **§4.9 T0–T6 本机不可完成**（ADR-647）。
10. **G10 需换环境**。
