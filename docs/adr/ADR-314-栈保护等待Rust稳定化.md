# ADR-314：栈保护——裁定不做（等 Rust 稳定化为复审条件）

状态：**已采纳（决定不做，2026-12-02）**。关联：ADR-313 §2.4；`docs/KNOWN-LIMITATIONS.md` §1.2；BACKLOG §610。

## 1. 事实

栈保护**不是内核自己写的东西**，是编译器插桩。主流都这样：

| 系统 | canary 来源 | 插桩由谁做 |
|---|---|---|
| Linux | `get_random_canary()`（`include/linux/stackprotector.h`），每任务一份，per-CPU `__stack_chk_guard` | GCC/Clang 的 `-fstack-protector-strong` |
| Windows | `__security_cookie` | MSVC 的 `/GS` |

Linux 那两份头文件里**没有一行插桩代码** —— 它们只回答「canary 从哪来、什么时候换」。
64 位下 `CANARY_MASK = 0xffffffffffffff00`：首字节清零，防非终止字符串溢出，剩 56 bit 熵。

## 2. Rust 侧的实测（2026-12-02，本机 1.99.1 稳定版）

```
$ rustc --target x86_64-unknown-none -C stack-protector=strong --print sysroot
error: unknown codegen option: `stack-protector`

$ rustc --target x86_64-unknown-none -Z stack-protector=strong --print sysroot
error: the option `Z` is only accepted on the nightly compiler
```

也就是说：**稳定版没有这个 codegen 选项，nightly 有但只在 `-Z` 后面**。

## 3. 三条路径与裁决

### 3.1 内核改 nightly 构建 —— **不选**

代价清单：

1. 破坏「同工具链可复现」：`docs/BASELINE.md` 的 `toolchain` 字段、`docs/baseline-snapshot.json`、
   `.github/workflows/s1.yml` 的 `dtolnay/rust-toolchain@1.99.1`、`tools/aurora.py` 的 `CARGO` 全部要改；
2. nightly 是**移动靶**：今天能编的代码明天可能编不过，与「发布候选要可复现」直接冲突；
3. Miri 与 fuzz 已经在 nightly 上跑，但那是**测试**，不是**产物** —— 两者的稳定性要求不同。

### 3.2 手写 canary —— **不选**

Rust 没有逐函数插桩的接口。能做的最多是「用汇编 stub 包住少量函数」，
覆盖率取决于人工列举，**覆盖不全的栈保护会给人虚假安全感** —— 那比没有更坏。
主流也没有人这么走。

### 3.3 接受「无栈保护」并记进 KNOWN-LIMITATIONS —— **选这条**

写入 `docs/KNOWN-LIMITATIONS.md` §1.2，含三段：缺什么 / 为什么不补 / 什么条件下重开。

**补偿措施（不是替代）**：内核栈已有 guard page（`stage_cpu_protections()` 的 #DF 栈换页）。
它检测的是**越界写**，不是**返回地址被改写** —— 两者不是一回事，文档里明写不能互相冒充。

## 4. 重开条件

任一成立即重开：

1. Rust 稳定化 `-C stack-protector`（届时只需在 `.cargo/config.toml` 加一行 + 写一条判据 + 一个变异）；
2. 使用者明确裁决「内核转 nightly」并接受 §3.1 的三项代价。

## 5. 对 REQ-203 的影响

`REQ-203` **仍是 `[ ]` + `blocked-external`**，但原因改成指向本 ADR 与 KNOWN-LIMITATIONS。
它不会因为本 ADR 变成可勾选 —— 本 ADR 做的是**把「做不到」记清楚**，不是「做到」。

## 6. 未决

- Rust 侧 `-C stack-protector` 的稳定化进度没有官方时间表，本 ADR 不预测。
- 真机上的栈行为仍未验证（真机 0/51）。

## 7. 使用者裁决（2026-12-02）

**不做。** 栈保护与 KASLR（ADR-315）**均暂不实施**，保持为已知限制。

据此的处置：

1. `docs/KNOWN-LIMITATIONS.md` §1.2 **保持现行记录**，不删不改口径。
2. `REQ-203` **保持 `[ ]` + `blocked-external`** —— 「决定不做」与「做到了」是两件不同的事，
   不得因本裁决被勾选。
3. 本 ADR 状态从「已采纳（等 Rust 稳定化）」改为「**已采纳（决定不做）**」。
4. 三节 §3.1/§3.2 的否决理由**维持**：它们是「为什么不走那两条路」的记录，
   与「这次不做」是两回事 —— 将来重开时还要用。

**复审条件**（任一成立即重开）：

- Rust 稳定化 `-C stack-protector`（届时只需加一行配置 + 一条判据 + 一个变异）；
- 使用者改变主意，明确裁决「内核转 nightly」并接受 §3.1 的三项代价；
- 每次发布候选前的例行复审。

**本裁决不改变的事实**：

- 内核函数没有 canary 插桩，栈溢出不会在函数返回时被检测；
- 内核栈 guard page 检测的是**越界写**，不是**返回地址被改写** —— 两者不能互相冒充。

## 8. 附：C/C++ 路径的实测（2026-12-02）

使用者问过「能不能用 C++ 写栈保护」。**实测了，结论是救不了内核。**

**C 侧确实能生成 canary**（NDK clang 17.0.2，本机实测）：

```
$ clang --target=x86_64-unknown-none -mno-red-zone -ffreestanding \
        -fstack-protector-strong -S build/_sp.c
        movq    __stack_chk_guard(%rip), %rax
        callq   __stack_chk_fail@PLT
```

**Rust 侧绕不过去**（同一个 LLVM 后端，但 rustc 没开这个开关）：

```
$ rustc --target x86_64-unknown-none -C stack-protector=strong
error: unknown codegen option: `stack-protector`
$ rustc ... -C llvm-args=-enable-stack-protector=strong
error: Unknown command line argument '-enable-stack-protector=strong'
$ rustc ... -C llvm-args=--stack-protector-guard=global
error: Unknown command line argument '--stack-protector-guard=global'
```

`-C llvm-args` 传不进去 —— 这个开关由 **rustc 的 codegen 层**决定要不要传给 LLVM，
不是 LLVM 自己的命令行选项。

**为什么 C 路径救不了内核**：

| 覆盖方式 | 覆盖面 | 结论 |
|---|---|---|
| 把 Rust 函数改写成 C | 相当于重写内核 | 违背硬约束 #2「不为引入 C 而引入 C」 |
| 只给 C 部分加保护 | 内核 99% 是 Rust | 覆盖不到风险所在 |
| C 写汇编 stub 包住少数 Rust 函数 | 人工列举，覆盖不全 | **比没有更坏**（§3.2 已裁决） |

栈保护防的是「栈上缓冲区溢出改写返回地址」。内核里最需要它的恰恰是 Rust 的 `unsafe` 块、
裸指针与 `[u8; N]` 栈缓冲 —— **C 侧的 canary 保护不到它们**。
用 C 加栈保护，等于给没有风险的地方上锁、有风险的地方没锁。

**仓库现实约束**：`tools/s5/aurora-musl-clang` 第 20 行本来就写着 `-fno-stack-protector`
（用户态程序主动关掉），要用它得先改 wrapper 并给 musl 提供 `__stack_chk_guard` / `__stack_chk_fail` ——
那又回到「用户态 vs 内核态不是一回事」。
