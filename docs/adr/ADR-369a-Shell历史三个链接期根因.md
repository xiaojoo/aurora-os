# ADR-369a 补记：三个链接期根因与产品档未通

状态：**提议**（2026-12-06；宿主侧 16/16 通过、`check 32/32`；**产品档未通**）
关联：ADR-369（本文补它的实现记录）、ADR-357（链接期障碍的原始记录）；
`user/shell-core/`、`user/shell/link.ld`、`tools/aurora.py`。

> 写作纪律：每条结论标【实测】。**本文最重要的部分是 §4：产品档没通，不许写成通了。**

## 1 做成了什么

- 新 crate `user/shell-core`：`History`（环形缓冲 + 游标）+ `EscParser`（转义序列状态机）；
- **16 条宿主测试，0.00s 跑完**；
- **3 个负样本实测变红**：`up` 回绕 ⇒ H2 红；去重删掉 ⇒ H5 红；`ESC` 不归位 ⇒ E4 红。

宿主测试是这一片的**主要产出**：它把「每条判据都要起 QEMU」变成了「毫秒级」。

## 2 三个链接期根因（都实测过）

### 2.1 `.text` 窗口不够（老问题，第三次撞）

加历史逻辑后 `.text` 结束在 `0x1000200C3`，**刚好越过** `0x100020000` ⇒
`section .text virtual address range overlaps with .rodata`。
32 KiB → 48 KiB，`.rodata`/`.data` **同步平移 16 KiB**（ADR-357 教训②）。

### 2.2 `relocation-model=static` 是 32S 的**真正根因**

这是本轮最大的发现。`SHELL_RUSTFLAGS` 里写着 `-C relocation-model=static`，
它**强制绝对寻址**；而镜像在 4 GiB 之上（`USER_VA_BASE = 0x100000000`），
`R_X86_64_32S` 只能寻址 ±2 GiB ⇒ 任何对 `.rodata` 的引用必然撑爆。

【实测】改之前：`relocation R_X86_64_32S out of range: 4295097064 ... references section .rodata._start`。
改成 `-C relocation-model=pic` 之后**链接通过**。

**ADR-357 的教训③（「不要用 match」）只是症状缓解，不是根因。**
本轮试过把 `_start` 里的 `match` 改成 `if` 链，**报错地址一字不变**（`0x100011C68`）——
证明那个 32S 不是某个 `match` 造成的，而是整个模型造成的。

### 2.3 `pic` 会产出 `ET_DYN`，加载器不收

【实测】加 `pic` 后 `e_type=3`（`ET_DYN`），而内核 `elf::parse` 只收 `ET_EXEC`（`e_type=2`）。
加载后内核态 `#PF`：`rip=0xffffffff8001eee3 cr2=0x0 cpu_cpl=0`。

修法：再加 `-C link-arg=-no-pie`。之后 `e_type=2`、链接通过。

## 3 接线

- `user/shell/src/main.rs`：输入循环里先过 `EscParser`，`Up`/`Down` 调 `recall()`；
- `erase_line()`：回填前擦掉旧行（**不擦的话屏幕与 `line` 缓冲区不一致**，正是 S-C 负样本的形状）；
- 提交时 `hist.push()`（空行/重复由 `push` 自己挡）。

## 4 **产品档没通**（如实写）

`--features a3-shell,shell-history-probe` 的判定是 **FAIL**，原因：

```text
[FAIL] t_vfs_ro_esp -> failed
```

而且串口里**没有** `aurora@os:~$ ` 提示符 —— shell 根本没跑起来。

也就是说：**注入序列一步都没执行**，S-C 的产品档判据（`check_shell_history`）
连「注入没走完」都还没机会报。

**所以 S-C 今天只有宿主侧的证据，没有产品档的证据。**
宿主测试证的是「游标逻辑对」；产品档要证的是「箭头键真的驱动了它」。**后者没证。**

## 5 未决

1. **产品档为什么没通**：`t_vfs_ro_esp` 在 `a3-shell,shell-history-probe` 组合下失败，
   而 shell 没跑起来。要么是特性组合改变了镜像布局，要么是 shell 加载失败。**未归因。**
2. `check_shell_history` 的判据没被真跑过一次，**它自己会不会咬也未知**。
3. `-C relocation-model=pic` 对**其它用户程序**是否也适用、是否该统一，**没试**。
   本轮只改了 `SHELL_RUSTFLAGS`，而 `NOTIFY_RUSTFLAGS = SHELL_RUSTFLAGS` 也跟着变了 ——
   这一条**没有单独验证**。
4. 真机 0/51。
