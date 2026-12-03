# ADR-337：initrd 只读根与 /init 产品启动（S2）

状态：已采纳（2026-12-03，证据 run-20646 / run-20648 / run-20649）
关联：ADR-260（cpio newc 只读挂载对象）、ADR-075（StartupInfo 角色表）、
ADR-276（PATH/独立 ELF/完整 argv，同属 S2）、BACKLOG §605 之后的 S2 条
里程碑：S2「产品启动链」

> 写作纪律：已采纳 ADR 与有测试证据的事实优先于本文的目标设计；发现冲突先记差异。
> 每条结论标「实测」或「推断」。

## 背景

S2 的收尾缺口一直是「`/init` initrd 产品启动」。在此之前**所有**产品会话的 init
都是内核镜像里 `include_bytes!` 嵌进去的那份 `shell.elf`（`ktests::common::SHELL_ELF`）。
那意味着「产品启动」这条链只证明了「内核能把自带的一份 ELF 起起来」，
**没有**证明「内核能从引导介质交来的只读根里取程序并执行」。这两件事的差别不是
风格：前者在真实系统里根本不存在（内核镜像不该塞用户空间程序）。

本次开工时工作树里躺着一份**半成品**（未提交、未跑门禁）：`limine.rs` 有模块响应、
`main.rs` 有 `stage_initrd`、`initramfs.rs` 有挂载对象，但：

1. `handle.rs` 里被引用的 `grant_initrd_dir` **根本不存在**，整仓 grep 零命中
   ⇒ `--features s2-initrd` 编不过（实测）。
2. 打补丁的脚本把 `stage_init_user` 的 `#[cfg(feature = "handles")]` 复制了一份，
   于是默认档出现两个同名 `stage_init_user` ⇒ 默认构建 50 个错误（实测）。
3. `read_initrd` 按 `limine_file.string`（即 `module_string`/cmdline）去找模块，
   而我们一个 `module_string` 都没写 ⇒ 命中条件**永远不成立**。这不是「有时找不到」，
   是「结构上必然找不到」。
4. `stage_initrd` 直接 `from_raw_parts` 模块地址，**没有先验 HHDM 是否真的盖住了它**。

## 决策

**决定做**：`s2-initrd` 只读根 + `/init` 从 Limine 模块装载。**决定不做**（本片）：
把 initrd 接进 shell 的**文件命名空间**（`ROLE_NS_ROOT` 那一刀）。

### 1. 模块识别按 path 的 basename，不按 cmdline

`limine_file` 有 `path`（`boot():/boot/INITRD.CPI`）与 `string`（module_string）。
`string` 在我们这里恒空。判据取 **basename 的大小写折叠比较**：

- 不认全路径：前缀 `boot():` 里带资源名与分区名，换引导介质（网络/光驱）就变；
  拿前缀比等于把判据绑在「这次是怎么引导的」上。
- 上限 256 字节：`path` 是 NUL 结尾串、没有长度字段；不设上限就是把一个**不可信指针**
  的长度交给它自己说。读到上限还没见 NUL 按不匹配处理（宁可拒不读越界）。

### 2. 模块必须先证「HHDM 真盖住了」，再解引用

本内核的 `map_top` 只按 memmap 的 `usable`/`boot_reclaimable` 算，而 Limine 把模块
放进 `KERNEL_AND_MODULES`。rev>=4 的 bootloader 会把它铺进 HHDM，但**那是 bootloader
的行为，不是本内核的保证**。所以 `stage_initrd` 先 `is_mapped(va)` 与
`is_mapped(va_end)` 双端验证；不成立就 `boot_invalid`，不猜。

### 3. `/init` 缺了要拒启，不能「跑个空 init」

三层独立检查，各自 `boot_invalid`：`mount_module` 失败（BadMagic/Truncated…）、
`open("/init")` 失败、`open("/etc/config")` 失败。「包坏了」与「包好但缺关键文件」
是两种形状，都要拒。

### 4. `ExecutableAndModules` 取哪一条：按**镜像跨度**判，不按 memmap 顺序

这是本片**实测撞出来的真缺陷**，不是理论风险。挂上 `module_path` 之后 memmap 里出现
**两条** `ExecutableAndModules`：内核镜像 + initrd 模块。哪条在前由 Limine 的分配顺序
决定。两次实测：

- `base=0x165e9000 len=0x17e4000`（内核在前）⇒ 正常启动 `run-20644`；
- `base=0x165ba000 len=0x25000`（模块在前）⇒ `exec_region_phys_base` 取到模块基址 ⇒
  整张镜像按错误物理基址映射 ⇒ 切页表后**无声挂死**（串口最后一行停在
  `mm: switching`，无异常、无 panic，判定 `NOBOOT`）。

修法：`exec_region_phys_base(img_span)`，取 `length >= img_span` 的那一条；
**两条都满足就返回 `None`**（失败关闭，不猜）。`img_span = img_hi - img_lo`，
两次实测与内核那条的长度逐字节相等。

### 5. 接口增量（本次改 `module-interfaces.toml` 的理由）

`filesystem::initramfs` 新增 `mount_module` / `root` 两个被 `main` 在产品路径上
引用的公开函数（外加已有的 `active`/`open_file`/`dir_offset` 一并登记）。
这是 `check-interface-change` 要求「先有 ADR」的那类改动。

## 备选方案

- **把 `/init` 嵌进内核镜像（现状）**：不选。那是本片要证伪的那个形状。
- **让内核按 `string` 匹配模块**：不选。我们没写 `module_string`，恒空；且 cmdline 是
  「给模块的参数」，不是「模块的身份」。
- **在 `read_initrd` 里接受任意第一条 `ExecutableAndModules`**：不选，实测无声挂死。
- **直接做 `ROLE_NS_ROOT`（让 shell 看见 initrd）**：本片不做。那需要在 `handle.rs`
  增加一整套 VFS 后端（`ObjRef::InitrdFile/InitrdDir`、`CellCur`、`SeekCursor`、
  `HandleDirState`、读写提交、dup 共享游标…约 9 处交叉点），而它与「init 从哪来」
  是两件事。半成品工作树里那半截 `grant_initrd_dir` 正是把两件事混在一起的产物；
  本片把它**撤回**，不让一个编不过的接口留在树里冒充「已实现」。

## 影响

正面：`/init` 真的从引导介质来；内核镜像里不再需要那份用户 ELF 才能产品启动；
`exec_region_phys_base` 的静默挂死被根因修掉（任何将来多一条 `ExecutableAndModules`
的机器都受这条保护）。

负面/代价：
- 镜像生成器多一步（cpio 必须在 shell.elf 定稿之后生成，否则打进上一份）。
- ESP 多一个 149,504 字节的模块；FAT16 根目录条目观测值 3 → 仍是 3（模块放 `boot/`）。
- `t_vfs_ro_esp` 的期望值要按特性分叉（ESP 上那份 `limine.conf` 比 `boot/limine.conf`
  多一行）。这一条本身就是**第二台仪器**：逐字节列出期望尾串，写错一个空格就红。

## 验收与负样本

正向（`run-20646`，elf `a90addb12abb`）：
`s2-initrd: root=ro entries=6 init_size=148472 init_sha=9f3d6449591cb892
config_size=13 config_sha=7e7d26ac42bf7f8a ⇒ true`；
`ktests: total=179 passed=179 failed=0`；`verdict: PASS`（33）。

**第二台仪器**：宿主机侧 `initrd_fixture_facts()`（`tools/aurora.py`）自己走一遍 newc
记录，从**同一份 `kernel/fixtures/initramfs-product.cpio`** 算出 entries/init_sha/
config_sha，与串口逐格比。两边对不上 ⇒ `CONTENT-MISMATCH`。
（复核：宿主独立算得 `init_sha=9f3d6449591cb892`，与内核逐字节一致。）

负样本（**宿主机侧注入，不是 cargo 特性**——特性名会进 `-C metadata`，
改掉 crate disambiguator ⇒ 负样本就不再是正向那一跑的同一个 ELF）：

- `fault-initrd-bad-magic`：`run-20648` ⇒ `mount rejected BadMagic` +
  `boot-invalid: bad initrd module`，判定 **BOOT-INVALID(37)**。
- `fault-initrd-drop-init`：`run-20649` ⇒ `打不开 /init NotFound` +
  `boot-invalid: initrd missing /init`，判定 **BOOT-INVALID(37)**。

两条证人的判据都**点名**要那一种拒因 + 要 `boot-invalid` 出现。只看「内核没起来」
是无意义的绿——任何别的失败也让内核起不来。

## 迁移与回滚

- 默认档（无 `s2-initrd`）逐字节不变：`stage_init_image()` 的 `not(s2-initrd)`
  分支原样返回 `SHELL_ELF`；`limine_conf()` 只在带该特性时追加一行。
- 回滚条件：若将来 `ROLE_NS_ROOT` 落地并改变 initrd 的挂载模型，本 ADR 的
  「模块识别 / HHDM 验证 / 拒启三格」仍然成立，只有「`/init` 从哪 open」那一句要重看。
- `exec_region_phys_base` 的修改**不可回滚**：回到「取第一条」就是回到实测的无声挂死。

## 未决

1. **`ROLE_NS_ROOT` 未实现**：shell 的文件命名空间仍是 FAT 根，**看不见 initrd**。
   本片的串口取证里，A3 启动命令因此只跑 `uname; arch`（证 shell 活着、身份来自内核），
   **不**写 `file /init` —— 那会让 shell 去 FAT 根找，打出 `file: empty`，
   读数看起来像「initrd 没挂上」，实际是「shell 本来就看不见它」。这是本片刻意不跨的
   一步，不是遗漏。
2. **真机未验证**：HHDM 覆盖、模块落点、Limine 在真机固件下的 `module_path` 行为
   都只在 QEMU/OVMF 上验过。
3. **多模块**：`read_initrd` 只找 basename 匹配的那一条；多个同名模块时取第一条命中，
   `module_count` 上限 64。没有「多个 initrd 合并」的语义。
4. **压缩模块**：Limine 11.4.1 对 internal module 的压缩已 `panic`（源码原文
   `Compressed internal modules no longer supported`），我们不用 internal module，
   但也没有对压缩 cpio 的支持。
