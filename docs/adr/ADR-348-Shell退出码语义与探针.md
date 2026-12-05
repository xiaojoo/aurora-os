# ADR-348：Shell 退出码 `$?` 的语义与探针

状态：**已采纳**（2026-12-05 使用者裁决；QEMU 实测两轮，第一轮**证明第一版实现是错的**）
关联：服务器版开发文档 WP-? 的 Shell 部分；`docs/design/Shell企业级现代化专项方案-整理稿.md` §3；
ADR-131（shell 的 argv / `sh -c` 通道）；ADR-155（管道与脚本模式共用 `run_segments`）；
`user/shell/src/main.rs`、`user/shell/src/registry.rs`、`kernel/src/main.rs` 的 `A3_CMD_*`。

> 写作纪律：每条结论标「实测」或「推断」。本文的每一条判据都有 **QEMU 串口读数**。

## 背景

Shell 需要 `$?`。`docs/design/Shell企业级现代化专项方案-整理稿.md` §3 把它列为 P0 第一项，
理由是"任何自动化脚本 / 健康检查都依赖它判断命令成败"。

现状（实测）：`dispatch` 返回 `bool`，语义是"要不要继续主循环"（`exit` 靠它返回 false）。
**这个 bool 不是成败语义**，两者混用会让 `exit` 变成"失败"。

## 决策

1. `ShellState` 加**两个** `Cell<u8>`：
   - `last_status`：**正在跑的这一条**命令的状态；
   - `prev_status`：**上一条**命令的状态，`$?` 读的就是它。
2. `dispatch` 入口调 `begin_command()`：把 `last_status` 挪进 `prev_status`，再把 `last_status` 清 0。
3. 各处理函数只写 `last_status`（失败置 1）；`$?` 只读 `prev_status`。
4. 未知命令算失败（1）；授权闸门 `allow()` 拒绝算失败（一处覆盖 20 多条命令）。
5. `cmd_run` 把子进程退出码写进 `last_status`，用 `min(255)` 截断（不用 wrapping——"退出码 300"
   更像异常而不是成功；这个口径写死在注释里，不留给下一个人猜）。
6. `cmd_echo` 支持 `$?`：逐段扫、命中处断开输出、其余字节**原样**（`echo a  b` 的双空格仍保留）。

**为什么必须两个字段（这是实测撞出来的，不是设计洁癖）**

第一版只有一个 `last_status`：入口清 0、失败分支置 1。`$?` 读 `last_status`。
QEMU 探针读数（`run-21969`，ELF `2ae84ef23ef6`）：

~~~text
s1=0    s2=0    s3=0    s4=0    a0b
~~~

**五格里错两格**：`cat /NOPE` 之后的 `s2` 应该是 1，`nosuchcmd` 之后的 `s4` 应该是 1。
根因：`echo` 自己也是命令、也要走 `dispatch`，它一进 dispatch 就把上一条留下的 1 擦成 0，
然后再读——**读的永远是自己刚清掉的 0**。

这不是"实现里有个小 bug"，是**语义没想清楚**：`$?` 从来不是"当前命令的状态"，
而是"上一条命令的状态"。两个字段是对这个语义的直接编码，不是补丁。

## 探针（可复跑）

`kernel/src/main.rs` 里新增 `A3_CMD_EXITCODE`，**不改 `A3_CMD` 一个字节**
（a3-shell 那一行的判据是按 A3_CMD 的完整输出对账的，动它等于改既有判据）。
特性 `exitcode-probe = ["a3-shell"]`。

~~~text
ls; echo s1=$?; cat /NOPE; echo s2=$?; uname; echo s3=$?; nosuchcmd; echo s4=$?; echo a$?b
~~~

复跑：`python tools/aurora.py run --features exitcode-probe,fat32-probe`

## 验收与负样本

| 判据 | 串口锚点 | 负样本（怎么造这个错） |
|---|---|---|
| ① 成功命令后 0 | `s1=0` | 成功路径也写 1 ⇒ 红 |
| ② 失败命令后非 0 | `s2=1` | 删掉 `cmd_cat` 错误分支的 `set_status(1)` ⇒ 读到上一条的 0 |
| ③ 分段独立（不残留） | `s3=0` | 只在入口清、不做 prev/last 分离 ⇒ ③④ 同时错（**这就是第一版**） |
| ④ 未知命令算失败 | `s4=1` | 删掉 dispatch unknown 臂的 `set_status(1)` ⇒ 读到 0 |
| ⑤ `$?` 拼接位也替换 | `a0b` | 只在 `rest == "$?"` 时替换 ⇒ 打出字面 `a$?b` |

**实测读数（`run-21970`，ELF `569b8296692c`）**：

~~~text
s1=0    s2=1    s3=0    s4=1    a0b
~~~

五格全对，`判定=PASS qemu_rc=33`。

## 影响

- 正：`$?` 可用了，且是 POSIX 语义（上一条命令的状态）。
- 负：`ShellState` 多一个字段；`dispatch` 入口多一次 `begin_command()`（两次 `Cell` 读写，无锁、无分配）。
- 对既有判据：**零影响**。`A3_CMD` 一个字节没动，a3-shell 那一行的输出不变。

## 未决

1. `$?` 的**范围**：现在只覆盖内置命令 + 外部命令的退出码 + 未知命令 + 授权拒绝。
   **管道**（`a | b`）目前取的是最后一段的状态——那是 POSIX 口径，但没有专门用例钉住。
2. `$?` 在**脚本模式**（`;` 分段）里已工作（探针就是脚本模式跑的），但**交互模式**没有单独验
   （交互要 QMP 注入按键，成本高）。记为未验证。
3. `set -e` / `&&` / `||` 都不做——那是脚本控制流（P2），要另一片。
