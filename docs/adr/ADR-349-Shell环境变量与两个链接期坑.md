# ADR-349：Shell 环境变量（`$NAME` / `export` / `unset`）与它的两个链接期坑

状态：**已采纳**（2026-12-06 使用者裁决；QEMU 实测三轮，前两轮各暴露一个真缺陷）
关联：ADR-348（`$?`，同一个展开器）；`docs/design/Shell企业级现代化专项方案-整理稿.md` §4；
`user/shell/src/env.rs`（新）、`registry.rs`、`main.rs`；
`docs/security/unsafe-whitelist.toml` 的 `[crate.aurora-user-shell]`（本片**没有**新增 unsafe 条目以外的豁免）；
`docs/design/user-ELF跨树字节稳定性-修复方案.md`（同一类 `R_X86_64_32S` 事故）。

> 写作纪律：每条结论标「实测」或「推断」。本文的每一条判据都有 **QEMU 串口读数**。

## 背景

`docs/design/Shell企业级现代化专项方案-整理稿.md` §4 把环境变量列为 P0 第二项：
没有它，`PATH`、配置传递这些运维脚本的基本假设都不成立。

Aurora shell 的约束（实测）：**无堆**（`no_std` 二进制，没有 `global_allocator`），
**用户栈只有一页**（内核 `user::load_into` 给 2 页窗口、低那页当 guard ⇒ 可用 4080 B），
而最深调用路径 `_start → run_segments → run_one_redirected → dispatch → cmd_part → put_u64`
已吃到约 4000/4080。

## 决策

1. **定长表 + 原子格**，放 `.bss`：`ENV_MAX=16`、`ENV_NAME_LEN=16`、`ENV_VALUE_LEN=32`。
   不用 `static mut`、不用裸指针做读写 —— 每格一个 `AtomicU8`（名字/值各一个 `AtomicU64` 按字读），
   因为 `static` 要求 `Sync` 而 `Cell` 不是 `Sync`。代价是逐字 load/store，对本负载可忽略。
   容量口径见 `env.rs` 模块头：一条 128 B 的行最多写约 11 条 `export A=1;`，16 条是跨行累积的合理上界。
2. **表不能进 `ShellState`**：表放进栈上的结构体会把一页栈直接打穿
   （BACKLOG §403 记过同形状：top 的行数组 320 B 就打穿过）。
3. **展开流式**：`env::expand_with(line, status, lookup, &mut emit)` 不写输出缓冲，
   只把"原样段 / 变量值"逐段交给调用方。`cmd_echo` 直接把段写控制台。
   这样展开**不占栈**，也天然保住 `echo a  b` 的双空格逐字节语义。
4. `$?` 与 `$NAME` **走同一个扫描器**（ADR-348 的 `$?` 已并入）。两套扫描意味着两套边界判断，
   迟早分家。
5. `export NAME=VALUE` 成功**无输出**（Unix 惯例）；`unset NAME` 同理。
   失败按 `EnvError` 四个变体各一条消息，且 `$?` 置 1。
6. **未定义变量展开为空串**（与 bash 一致），不报错、不中断。

## 两个链接期坑（都是实测，不是推测）

### 坑 1：`env::ENV` 被直接取址 ⇒ `R_X86_64_32S`

第一版 `registry.rs` 里写的是 `env::ENV.set(...)` / `env::ENV.get(...)`。链接期：

~~~text
rust-lld: error: ...(function shell::registry::cmd_export ...):
relocation R_X86_64_32S out of range: 4295114776 ...; references 'shell::env::ENV'
~~~

`4295114776 = 0x100000000 + 偏移`，正是 `user/shell/link.ld` 的镜像基址。
**这与 ADR-347 是同一类事故**（那里是 `parse_unit` 的 `.rodata`，这里是 `ENV` 的地址），
但触发方式不同：这次是**把一个 static 的地址当值取**。

修法：**不要把表做成一个被取址的 `struct static`**。最终实现改成模块级的
`static NAME_LENS: [AtomicU8; N]` / `static VALUE_LENS` / `static USED`（都是**数组/标量**，
不是"一个含数组的结构体"），读写走自由函数 `env::set/get/unset`，函数体里只做
`NAME_LENS.get(i)` 这类**索引**访问，不出现 `&ENV` 这种"把整个结构体的地址当值取"。

试过但**放弃**的方案：加一个 `env_base()` 用 RIP 相对 `lea` 取 `ENV` 的地址
（照抄 `main.rs` 的 `msgs_base()`）。它能让链接过，但它把"表是一个对象"这个形状钉死了，
并且新增一处 unsafe；模块级 static + 索引访问既过链接、又一处 unsafe 都不加。
**"能链上"不等于"这是对的做法"**——后者才是这条要记的。

### 坑 2：探针串带换行 ⇒ 命令名被截断

第二版探针串用 Rust 的多行字节串写，字面里带 `\n`。脚本模式**按 `;` 分段、不按换行分段**，
于是 `Parsed::cmd` 在换行处截断。实测读数：

~~~text
export FOO=bar
unknown command: 
export (try help)
~~~

命令名变成空串、`export` 成了参数。**五格环境变量判据全废，而且看起来像"export 没实现"。**
探针串必须写成单行。

## 验收与负样本

| 判据 | 串口锚点（`run-21972`） | 负样本（怎么造这个错） |
|---|---|---|
| ⑥ `export` 后能读回 | `e1=[bar]` | `get` 永远返回 `None` ⇒ 输出 `[]` |
| ⑦ 未定义展开成空串 | `e2=[]` | 未定义时回退成字面 `$NOPE` ⇒ 输出 `[$NOPE]` |
| ⑧ 空值合法 | `e3=[]` | 把 `value.is_empty()` 当错误 ⇒ `e3` 前会有错误行且 `$?` 变 1 |
| ⑨ 超长名被拒 | `e4=1` | 把 `name.len() > ENV_NAME_LEN` 的检查删掉 ⇒ `e4=0`（静默接受） |
| ⑩ 超长值被拒 | `e5=1` | 同上，删 `value.len()` 检查 ⇒ `e5=0` |
| ⑪ `$?` 与 `$NAME` 共存 | `e6=1`、`e7=[1]` | 展开器只认一种 `$` 形态 ⇒ `e7` 变成 `[$A]` |

**实测读数**（`run-21972`，`判定=PASS qemu_rc=33`）：

~~~text
e1=[bar]  e2=[]  e3=[]  e4=1  e5=1  e6=1  e7=[1]
~~~

## 影响

- 正：`$NAME` / `export` / `unset` 可用；`$?` 与它共用一个扫描器。
- 负：多几个 `static`（约 1.5 KiB 的 `.bss`）；**没有新增任何 unsafe**
  （`env.rs` 全文零 `unsafe`，`check-unsafe` 的 census 仍是 804 处）。
- 对既有判据：`A3_CMD` 一个字节没动，a3-shell 那一行不变。

## 未决

1. **交互模式未验证**：探针是脚本模式跑的；交互要 QMP 注入按键，成本高。
2. **引号内不做转义**：`echo "$FOO"` 与 `echo $FOO` 今天行为相同（都会展开）。
   bash 在单引号内不展开，本实现**不做**这个区分——要做得先给 parser 加引号状态。
3. **`export NAME`（不带 `=`）不支持**：如实报 usage，不假装成功。
4. **表满 16 条**：`ENV_MAX=16` 的依据写在 `env.rs` 模块头（一条 128 B 的行最多写 11 条
   `export A=1;`，16 条是跨多行累积的合理上界）。超了返回 `TableFull` 并置 `$?`=1，不静默丢弃。
5. **`$NAME` 不参与 `dispatch` 的命令词**：今天只展开 `echo` 的 `rest`。
   要让 `$CMD` 当命令名执行，需要另一片（并且要处理"展开后重解析"的边界）。
