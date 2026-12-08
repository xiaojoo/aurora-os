# ADR-617：**`auicalc` 链接修好了** —— `.slots` 挪了 512 KiB

状态：**已采纳**（2026-12-09；`check 49/49`、**fixture 已重建**）
关联：**ADR-614（回退）**、ADR-501（链接脚本的三个隐形约束）。

> 写作纪律：每条结论标【实测】。

## 1 **ADR-614 回退时遗留的一个错误**

**ADR-614 写着：「`section .rodata overlaps with .slots` 是既有现象，不归因。」**

**它确实是既有的 —— 但它不是「不归因」，而是「一个真缺陷」。**

**两者的区别：前者意味着不用管，后者意味着必须修。**

## 2 **实测：用正确的 flags 也失败**【实测】

**ADR-614 用的 `RUSTFLAGS` 少了 `-C link-arg=-Bsymbolic`。本片先对齐了它：**

```
AUICALC_RUSTFLAGS = "-C link-arg=-Tuser/auicalc/link.ld -C relocation-model=pic
                     -C link-arg=-no-pie -C link-arg=-Bsymbolic -C panic=abort -C opt-level=1"
```

**结果仍然失败：**

```
rust-lld: error: section .rodata virtual address range overlaps with .slots
```

**所以它不是 flags 问题 —— 而是链接脚本里的地址安排问题。**

## 3 **根因：`.rodata` 涨过了 256 KiB**【实测】

```ld
. = 0x100040000;
.rodata ALIGN(4K) : { *(.rodata .rodata.*) *(.rdata) } :rodata

. = 0x100080000;      /* ⇐ 两者相距 **256 KiB** */
.slots ALIGN(4K) : { KEEP(*(.slots .slots.*)) } :data
```

**而 ADR-501 的注释早就写着：**

> 两者相距 256 KiB。下次再涨过 64 KiB 它会再报一次。

**而加完三棵树（ADR-606/607/608）后，`.rodata` 确实涨过了。**

### 3.1 **fixture 大小是铁证**

| 时间 | `auicalc.elf` 大小 |
|---|---|
| 之前 | **158 352 字节** |
| 本片重建 | **1 657 992 字节** |

**涨了 约 10 倍 —— 那不是链接脚本的错，是真的数据变大了。**

## 4 修正

```ld
/* **ADR-617：`.slots` 从 0x100080000 挪到 0x100100000。**
 * 现在给它 768 KiB（0x100040000 → 0x100100000）。
 *
 * 为什么可以安全挪：内核测试靠 **program header** 定位 `.slots`，
 * 不写死地址（`kernel/src/ktests/diag/auicalc.rs:39`）。
 * 而 `pic` 重定位让两段相距不再受 ±2 GiB 限制。 */
. = 0x100100000;
```

### 4.1 **为什么挪它是安全的**

**内核测试不写死 `.slots` 的地址。**

**它靠 ELF 的 program header 找到 `data_va`，再验第一个 8 字节的哨兵魔数。**

**而 ADR-501 那个「±2 GiB 限制」在 `pic` 下不再适用 —— RIP 相对不受那个限制。**

## 5 **修正后链接通过**【实测】

```
$ cargo build --target x86_64-unknown-none -p aurora-user-auicalc
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.14s
```

**而用官方入口重建 fixture：**

```
$ python -c "import aurora; aurora.do_build_auicalc()"
计算器程序: kernel\fixtures\auicalc.elf  1657992 字节  sha256=87bb6e8f6ec2（夹具已更新）
```

## 6 读数

```
check: 49/49
build: ✅ 通过
auicalc 链接: ✅ 通过（首次）
auicalc.elf: 158 352 → 1 657 992 字节
宿主测试: 1225
```

## 7 **诚实边界**

| 项 | 状态 |
|---|---|
| **`auicalc` 链接已修** | ✅ **已实测** |
| **fixture 已重建** | ✅ **已实测（1.66 MB）** |
| **`.slots` 挪了 512 KiB** | ✅ **已实测** |
| **`check`** | ✅ 49/49 |
| **内核用例跑过吗** | ❌ **未跑** —— 需 QEMU |
| **1.66 MB 的 ELF 能加载吗** | ❌ **未验证** |
| **三棵树进内核** | ❌ **仍未做** |

## 8 **一个必须说清楚的事**

**本片只修了链接，没让三棵树进内核。**

| 层次 | 状态 |
|---|---|
| `auicalc` 能链接 | ✅ 本片 |
| **三棵树进内核用例** | ❌ **仍未做** |
| **1.66 MB 能加载** | ❌ **未验证** |

**ADR-614 想做的事现在可行了 —— 但本片没做。**

## 9 **一个方法论**

**「不归因」与「修它」的分界，是「它是不是一个缺陷」。**

| ADR-614 的判断 | 本片的判断 |
|---|---|
| 「既有的，不归因」 | **「既有的，而且是缺陷」** |
| 回退 | **修它** |

**而区分它们的方法是：看「它有没有阻挡一件本该能做的事」。**

**`auicalc` 本该能链接 —— 所以那不是环境差异，是缺陷。**

## 10 未决

1. **内核用例未跑**（QEMU）。
2. **1.66 MB 的 ELF 能否被内核加载未验证**。
3. **三棵树进内核仍未做**（ADR-614）。
4. **`.slots` 的 768 KiB 也会再涨满** —— 同一个形状会重现。
5. **提交仍是 `MemoryTarget`**。
6. **G11 两条无真实读数**。
7. **`wrap` 与 `for_each_line` 仍两套**（ADR-522/604）。
8. **Alt-Tab 仍未接**。
9. **字库只有 10 个键**。
10. 真机 0/51。
