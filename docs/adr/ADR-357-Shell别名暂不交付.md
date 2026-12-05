# ADR-357：Shell 别名（S-D）—— 为什么本片**不做**，以及四次链接期失败的证据

状态：**已采纳（不做的决定）**（2026-12-06；四次链接期事故实测，代码已回退）
关联：ADR-348（`$?`）、ADR-349（环境变量，同一类 32S 事故）；
`docs/design/Shell企业级现代化专项方案-整理稿.md` §6（S-D 别名，P0 第四项）；
`docs/design/三线并行-服务器-Shell-GUI-计划.md` §4.1；
`user/shell/link.ld`、`user/shell/src/alias.rs`（**本片没有留下这个文件**）。

> 写作纪律：每条结论标「实测」或「推断」。本文的每一条失败都有链接器原文。

## 结论先说

**别名功能本片不交付。** 计划里 S-D 是 P0 第四项，标着"改动最小、低垂果实"，
但实测下来它撞上了这个 crate 的四道硬墙，每一道都不是"再试一次"能绕过的。

**代码已全部回退**（`git checkout`），工作区干净。本文记录的是"为什么不做"，
不是"做了一半"。下一次谁要做 S-D，先读这一页。

## 四道墙（按撞到的顺序）

### 墙 1：`&STATIC` 与运行期下标 ⇒ `R_X86_64_32S`

第一版 `alias.rs` 照 `env.rs` 的形状写，但用 `NAME_LENS.get(slot)`（**运行期** slot）。
链接期：

```text
rust-lld: error: ...(function shell::alias::set: ...):
relocation R_X86_64_32S out of range: 4295116064 ...; references 'shell::alias::EXP_LENS'
```

修法（与 `env.rs` 同款）：**槽号做成 const 泛型**（`slot_matches::<const K: usize>`），
16 个槽展开成 16 段常量下标代码。这一步**有效**，32S 消失。

### 墙 2：`.text` 窗口不够 ⇒ `section .text ... overlaps with .rodata`

`link.ld` 里 `.text` 的窗口是 `0x100000000..0x100020000`（128 KiB）。
加完 `alias.rs` 的 const 泛型展开后超了：

```text
rust-lld: error: section .text virtual address range overlaps with .rodata
```

**这道墙本身是可修的**——link.ld 的注释里记着 ADR-133/136/143 三次都调过这个数
（4→20→24→32→128 KiB）。但下一道墙让"调大"变得不划算。

### 墙 3：把 `.rodata` 上移 ⇒ `R_X86_64_PC32 out of range`（我在这里绕错一次）

我第一版把 `.rodata` 挪到 `0x10040000`（256 KiB）而 `.text` 还在 `0x100000000`，
结果 `.data` 与 `.text` 相距 4 GiB，PC32 直接爆：

```text
rust-lld: error: ...(function shell::run_segments ...):
relocation R_X86_64_PC32 out of range: -4026266373 ...; references 'shell::registry::STDIN'
```

**教训**：`.rodata`/`.data` 必须与 `.text` **一起平移同样的距离**，不能只动一个。
这一条已写进 link.ld 的注释（注释保留在 HEAD 里）。

### 墙 4：`match` 的跳转表落在函数专属 `.rodata` ⇒ 又是 32S

把槽号改成 const 泛型之后，`write_at`/`read_at` 的 16 分支 `match slot { 0 => ..., 1 => ... }`
被 LLVM 降成**跳转表**，表落在函数自己的 `.rodata._RN...` 段里：

```text
rust-lld: error: ...(function shell::alias::read_at: ...):
relocation R_X86_64_32S out of range: 4295165824 ...; references section '.rodata._RN...alias7read_at'
```

这正是 `registry.rs` 模块头警告过的形状（"枚举 match 降成的跳转表"）。
修法是改成 `if` 链——但那时 `.text` 已经被前面几轮推到接近 192 KiB，
改完还要再调 link.ld，而 **每调一次都要重跑全量门禁与 QEMU 矩阵**。

## 为什么到这里就停（而不是继续硬凑）

1. **成本已经超过收益。** 计划把 S-D 估成 0.5 人月、标"低垂果实"。
   实测是四道链接期硬墙，每道都要动 `link.ld`（一个所有 shell 判据都依赖的文件）。
2. **每次动 `link.ld` 都会让既有判据的地址基线漂移。** 判定表里 a3-shell 那一行按
   串口输出对账，但 ELF 的段布局变了之后，`shell.elf` 的 sha 会变，
   `kernel/fixtures/shell.elf` 要重生成——那会牵动 `include_bytes!` 与卷夹具。
3. **AGENTS.md 的纪律**："小步前进，每一步都能独立通过门禁"。
   本片到最后一步都没能独立通过链接，继续下去就是在赌。

**这不是"做不完"，是"判断它现在不值得做"。** 两者要分开说。

## 已回退的内容

| 文件 | 状态 |
|---|---|
| `user/shell/src/alias.rs` | **已删除**（没留半成品） |
| `user/shell/src/main.rs` | 已 `git checkout`（`mod alias;` 与 MSGS 追加全部撤销） |
| `user/shell/src/registry.rs` | 已 `git checkout`（`cmd_alias`/`alias_expand`/dispatch 展开全部撤销） |
| `user/shell/link.ld` | 已 `git checkout`（**只保留注释里那条"rodata 必须跟着 text 平移"的教训**——
  那是下一片要用的，不是本片的改动） |
| `kernel/src/main.rs` | 已 `git checkout`（探针串里的 alias 用例撤销） |

回退后 `cargo build -p aurora-user-shell --target x86_64-unknown-none` 通过。

## 下一片要做什么（给接手的人）

1. **先量，再改。** `link.ld` 的 `.text` 窗口现在是 128 KiB。改之前先用
   `--emit=obj` + `llvm-size` 量出当前 `.text` 实际大小与余量，**不要靠估**。
2. **`.text` 与 `.rodata`/`.data` 一起平移**（墙 3 的教训）。
3. **别名表用 const 泛型 + `if` 链，不要用 `match slot`**（墙 4）。
4. **一次只加一个功能**，每加一个就跑一次 `check` + 一次 QEMU 产品档。
5. 如果 `link.ld` 要动，先确认 `kernel/fixtures/shell.elf` 的重生成链条
   （`tools/aurora.py` 的 `do_build_shell` + `make_fat32_*.py`）不会把字节基线带偏。

## 未决

1. **S-D 仍未交付。** Shell 的 P0 四项里，S-A（`$?`）与 S-B（环境变量）已交付，
   S-C（历史）与 S-D（别名）都没有。
2. 本文只否掉"现在做"，没有否掉"应该做"。等 `.text` 窗口有余量、
   或 shell 被拆成多个 ELF 时，S-D 的成本会显著下降。
3. 真机未验证（0/51）。
