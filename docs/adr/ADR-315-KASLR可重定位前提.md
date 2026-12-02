# ADR-315：KASLR 的可重定位前提（不实现，只界定范围）

状态：**已采纳（决定不做，2026-12-02）**。关联：ADR-313 §2.3；`docs/KNOWN-LIMITATIONS.md` §1.1；BACKLOG §611。

> 本 ADR **不实现** KASLR。它做三件事：核实 Limine 到底支持什么、把「改引导模型」拆成可估的工作面、
> 给出「做」与「不做」各自的完整代价。**它不替使用者选。**

## 1. 已核实的一手事实

### 1.1 Limine 支持 PIE + KASLR（不是我们猜的）

`limine` 源码 `common/protos/limine.c`（trunk）里有两处直接证据：

```c
char *kaslr_s = config_get_value(config, 0, "KASLR");
bool kaslr = false;
if (kaslr_s != NULL && strcmp(kaslr_s, "yes") == 0) { kaslr = true; }
```

```c
// A quarter of the higher half of wiggle room for KASLR, align to 1GiB steps.
uint64_t mask = ((uint64_t)1 << (paging_mode_va_bits(paging_mode) - 3)) - 1;
direct_map_offset += (safe_rand64() & ~((uint64_t)0x40000000 - 1)) & mask;
```

`PROTOCOL.md`（v8.x）原文：

> For relocatable executables asking to be loaded at address 0, a minimum slide of `0xffffffff80000000` is applied.
> … If the executable is a **position independent executable**, the bootloader is free to relocate it as it sees fit,
> potentially performing KASLR (as specified by the config).

**所以 Limine 这一侧是通的** —— 它既有 `KASLR: yes` 配置项，也真的随机化 HHDM 基址（按 1 GiB 步进、
在 higher half 的四分之一范围内）。前提只有一个：**我们的内核得是 PIE**。

### 1.2 我们当前不是 PIE

`.cargo/config.toml`：

```toml
"-C", "relocation-model=static",   # 非 PIE：Limine 的不可重定位内核直接用 higher-half 虚拟地址
```

`kernel/linker.ld`：`SECTIONS { . = 0xffffffff80000000; }` —— 链接地址是常量。

### 1.3 熵的量级（Linux 的原文）

`arch/x86/Kconfig` 的 `RANDOMIZE_BASE` 帮助文本：

> On 64-bit … The virtual address will be randomized from 16MB up to 1GB (**9 bits of entropy**)…
> only **10 bits of entropy are theoretically possible**, but the implementations are further limited due to memory layouts.

**所以「≥20 bit」这个指标从来不是主流能达成的数。** 本仓库已按 ADR-313 把它修订为「≥9 bit 或明确不做」。

## 2. 改成 PIE 要动什么（工作面）

按影响面从大到小：

| # | 项 | 为什么会被碰到 |
|---|---|---|
| 1 | `relocation-model=static` → `pie` | 本机 1.99.1 实测该选项**可用**（`-C relocation-model=pie --print sysroot` 退出码 0） |
| 2 | `linker.ld` 的固定 VA | PIE 下基址由加载器决定；`__text_start` 等符号仍是链接期常量，但**运行时基址会变** |
| 3 | 页表建立（`mm`） | 现在按固定 VA 建映射；PIE 后要按**实际加载地址**建 |
| 4 | 符号化回溯 / crash 记录 | `diag/crash.rs` 用 ELF 符号表把地址还原成函数名；基址变了要减 slide |
| 5 | kdump 捕获内核（`capture.rs`） | 它有自己的固定布局假设，见 ADR-247 |
| 6 | `limine.conf` | 要加 `KASLR: yes`（当前没有这一行） |

**第 3/4/5 项是真正的工作量**，不是改配置。它们都属于「不改已实测语义」的硬约束范围，
改它们需要各自的 ADR 与负样本。

## 3. 两条路与代价

### 3.1 做（改引导模型为 PIE + 开 Limine KASLR）

**收益**：拿到 9–10 bit 的虚拟地址随机化 + Limine 自带的 HHDM 随机化。
与 Linux 的量级一致，但**远低于**原指标 20 bit。

**代价**：上面六项；其中 3/4/5 要重写并重新取证（页表、crash 符号化、kdump）。
按本仓库的纪律，每一项都要配变异证红，等于三个独立切片。

**风险**：PIE 会改变链接布局 ⇒ 符号哈希与镜像字节全变 ⇒ **判定表 120 行要整链重跑**，
且历史基线（`docs/testing/baselines/` 67 份）与性能读数不可直接比较。

### 3.2 不做（记进 KNOWN-LIMITATIONS）

**已按 ADR-313 落地**：`docs/KNOWN-LIMITATIONS.md` §1.1 写明缺什么、为什么不补、什么条件下重开。

**代价**：内核地址可预测，这是真实的攻击面削弱。文档里不掩饰这一点。

## 4. 本 ADR 的建议（不是裁决）

**建议不做，除非同时满足**：

1. 有明确的威胁模型要求内核地址不可预测（当前没有 —— 发布清单里 KASLR 是「加固项」，不是「阻断项」）；
2. 愿意接受「9 bit 而不是 20 bit」这个**修订后的**指标；
3. 愿意为页表 / crash 符号化 / kdump 三处各开一个切片，并重跑整链建立新基线。

**理由**：投入产出比不合适。9 bit 的 KASLR 挡不住有本地信息泄露的攻击者，
而它要动的是本仓库最不能动的那几处（页表与 crash 路径）。

## 5. 使用者裁决（2026-12-02）

**不做。** KASLR 与栈保护（ADR-314）**均暂不实施**，保持为已知限制。

据此的处置：

1. `docs/KNOWN-LIMITATIONS.md` §1.1（KASLR）与 §1.2（栈保护）**保持现行记录**，不删不改口径。
2. `REQ-203` **保持 `[ ]` + `blocked-external`**，指向上述两节；不得因本裁决被勾选，
   也不得被读成「已通过」—— 「决定不做」与「做到了」是两件不同的事。
3. 本 ADR 的状态从「提议」改为「**已采纳（决定不做）**」。
4. 熵指标「≥ 9 bit 或明确不做」**维持**（ADR-313 修订），因为它是与做不做无关的事实修正：
   原「≥20 bit」从来不是主流能达到的数。

**复审条件**（任一成立即重开本 ADR）：

- 威胁模型发生变化，明确要求内核地址不可预测；
- Rust 稳定化 `-C stack-protector`（栈保护侧，ADR-314 §4）；
- 出现必须改引导模型的其他理由（届时 KASLR 可以搭车，边际成本下降）；
- 每次发布候选前的例行复审。

**本裁决不改变的事实**：

- 内核地址可预测、栈溢出不会被 canary 检测 —— 这是真实的攻击面削弱，文档里不掩饰；
- 补偿措施（内核栈 guard page 检测越界写）**不是**栈保护的替代，两者检测的是不同事件。
权威参考：Limine `common/protos/limine.c`（`KASLR` 配置项与 `set_paging_mode(randomise_hhdm_base)`）、
Limine `PROTOCOL.md` v8.x（PIE 与 relocation 段落）、Linux `arch/x86/Kconfig` 的 `RELOCATABLE` / `RANDOMIZE_BASE`。
