# ADR-370：S-C 产品档的两个真缺陷与一个档位缺口

状态：**提议**（2026-12-06；内核侧修复已实测，产品档仍缺一个交互档）
关联：ADR-369/369a（S-C 的实现记录）、ADR-357（链接期障碍）；
`kernel/src/sched/user.rs`、`kernel/src/main.rs`、`tools/aurora.py`。

> 写作纪律：每条结论标【实测】。本文记录**归因过程**，因为三次红都指向不同的根因。

## 1 三个根因（按发现顺序）

### 1.1 `ESP_BUF = 1024` 跟不上 `limine.conf` 的 1610 字节

**不是**我的改动引入的，是我在 ADR-358 里给 `boot/limine.conf` 加注释造成的：
文件从 1002 涨到 1610，越过写死的 `ESP_BUF = 1024`。

【实测】`t_vfs_ro_esp` 报 `vfs-ro: 不成立 ESP LIMINE.CON 期望超出缓冲 成因=路径或名字过长`。
**这条红看起来像盘坏了，其实是测试自己的容量没跟上内容。**

修法：`const ESP_BUF: usize = LIMINE_CONF.len() + 256;` —— 按实际内容算，内容再涨时自动跟上。

### 1.2 加载器按 2 的幂切块，却不检查是否超过 `MAX_AS_MAP_PAGES`

**这是加载器的真缺陷。** `load_into` 里：

```rust
let order = (pages - k).ilog2() as u8;   // 33 页 => order=5 => 32 页一块
```

而 `map_shared` 有：

```rust
if frames.is_empty() || frames.len() > MAX_AS_MAP_PAGES {   // 16
    return Err(MmError::InvalidAddress);
}
```

=> 32 > 16 => `InvalidAddress`。

【实测】shell 涨到 132 KiB（`memsz=0x204ee`，33 页）后，
`init-user: load_into 失败 内存层拒绝（其它错误码） [Mm::InvalidAddress]`。

**为什么难查**：`describe_load` 把 `Mm(_)` 归并成一句话「内存层拒绝（其它错误码）」——
**那句话无法归因**，正是 ADR-166 决策 2 要禁的形状。我加 `debug_load()` 打出具体变体名才定位。

修法：块大小同时受两个上限约束：

```rust
let max_order = (mm::MAX_AS_MAP_PAGES as u64).ilog2() as u8;
let want = (pages - k).ilog2() as u8;
let order = if want > max_order { max_order } else { want };
```

**注意**：`load()` 与 `load_into()` 各有一份这个循环，两处都要改（本轮第一遍只改了前者，红还在）。

### 1.3 `pic` 让 shell 从 152 KB 涨到 911 KB

【实测】`pic` 生成的 GOT/重定位 section 达 76 万字节，而两个 PT_LOAD 只占 150 KB。
加载器按文件大小走，于是被拒。

修法：加 `-C link-arg=--strip-all` => **157440 字节**（比原 152560 只大 5 KB）。

## 2 三个链接期结论（ADR-369a 的补充）

- `relocation-model=static` 是 32S 的**真正根因**（强制绝对寻址 + 镜像在 4 GiB 之上）；
- `pic` 必须配 `-no-pie`，否则产出 `ET_DYN`，加载器不收；
- `pic` 必须配 `--strip-all`，否则文件膨胀 6 倍、加载器内存层拒绝。

## 3 **档位缺口：`a3-shell` 是脚本模式，不吃串口**

【实测】`kernel/src/main.rs:2185` 的 `A3_CMD` 是硬编码命令串，通过 `set_thread_arg` 传给 shell。
**shell 在 `a3-shell` 档走 argv 模式，根本不读串口** => 串口注入的 `echo SCA` 到不了它。

所以 S-C 的产品档**不可能**在 `a3-shell` 上做。要一个**交互档**：

| 需求 | 说明 |
|---|---|
| 新特性 | 例如 `shell-interactive`：`a3-shell` 的初始化路径，但**不传 argv** |
| shell 侧 | 已经有交互模式（`main.rs:280` 注释说交互与脚本共用 `run_segments`），不用改 |
| 判据 | 现有 `check_shell_history` 可用（锚点已改成命令输出） |

**这是新增特性，按工作协议要先裁决。** 本文只是把缺口写清楚，不擅自开档。

## 4 实测读数

| 项 | 读数 |
|---|---|
| `t_vfs_ro_esp` | 修 1.1 后 `-> ok`（`run-22078`） |
| shell 加载 | 修 1.2 后 `load_into 失败` **消失**，`段=2 页=38 entry=0x10001b2e0`（`run-22085`） |
| shell 真的跑起来 | ✅ 日志里有 `x86_64` / `meminfo` / `nslookup` / `write` / `dmesg` 的真实输出 |
| 串口注入 | ❌ 到不了 shell（§3 的档位缺口） |
| `check` | 32/32 |

## 5 未决

1. **交互档没开**（§3），S-C 产品档判据仍无证据。
2. `check_shell_history` 的锚点已从提示符改成命令输出（提示符无换行、日志按行缓冲，实测零命中），
   但**改完没跑过**（因为档位缺口）。
3. `-C relocation-model=pic` 对其它用户程序是否适用没试；`NOTIFY_RUSTFLAGS = SHELL_RUSTFLAGS`
   也跟着变了，**没单独验证**。
4. 真机 0/51。
