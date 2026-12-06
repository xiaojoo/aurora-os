/* S5c：串口 shell 的链接脚本。约束与 user/hello/link.ld 逐条相同（都来自 kernel/src/elf.rs）：
 *   1) ET_EXEC（没有重定位器，ET_DYN 会被拒）；
 *   2) 段地址落在低半区且在内核加载器窗口里（mm::USER_VA_BASE = 4 GiB 起）；
 *   3) 每段 p_vaddr 与 p_offset 对 4 KiB 同余，且不允许 W+X 同段。
 * 与 hello 的差别：①**没有 .slots 哨兵段**——shell 的结果走控制台，不走内存信箱，
 * 所以不需要"内核按固定偏移读回"那套契约；②**.text 留 20 KiB**（hello 只留 4 KiB）——
 * shell 的代码比 hello 大：第一版按 4 KiB 排直接撞 `section .text virtual address range
 * overlaps with .rodata`（S5c 实测）；ADR-133 的 `top`（排序 + 帧打印 + sleep）再涨
 * ~2.5 KiB，提到 20 KiB。ADR-136/137 的 lspci/uptime 再涨 ~2 KiB，
 * 20 KiB 又不够（本轮实测：dispatch 的 32S 重定位 out of range），提到 24 KiB。
 * ADR-143 的 ping（点分十进制解析 + 两次收发循环）再涨 ~2 KiB，24 KiB 又不够
 * （本轮实测：.text 结束 0x100006xxx > .rodata 起点），提到 32 KiB。
 *
 * **ADR-357 的教训（下一片做别名时会用到，本轮代码已回退但教训保留）**：
 * ① `.text` 窗口不够时报 `section .text virtual address range overlaps with .rodata`；
 * ② 把 `.rodata` 上移时必须**与 `.text` 平移同样的距离**——只动一个会让 `.data`
 *    离 `.text` 超过 ±2 GiB，报 `R_X86_64_PC32 out of range`（本轮实测踩过一次：
 *    我把 .rodata 挪到 0x10040000 而 .text 还在 0x100000000，距离 4 GiB，PC32 直接爆）；
 * ③ 槽号分发**不要用 `match slot`**——16 分支会被降成跳转表落在函数专属 `.rodata`，
 *    又变成 32S 重定位；用 `if` 链。
 *
 * **ADR-369 再涨（本轮实测）**：命令历史 + 转义序列解析接进来之后 `.text` 结束在
 * `0x1000200C3`，**刚好越过** `0x100020000` ⇒ 又是同一条 `overlaps with .rodata`。
 * 32 KiB -> 48 KiB，`.rodata`/`.data` **同步平移 16 KiB**（教训②：只动一个会让距离
 * 超过 ±2 GiB 报 PC32 out of range）。
 *
 * 段仍各自 ALIGN(4K)，窗口约束不变。
 */

OUTPUT_FORMAT(elf64-x86-64)
OUTPUT_ARCH(i386:x86-64)
ENTRY(_start)

PHDRS {
  text   PT_LOAD FLAGS(5);   /* R+X */
  rodata PT_LOAD FLAGS(4);   /* R   */
  data   PT_LOAD FLAGS(6);   /* R+W */
}

SECTIONS {
  . = 0x100000000;

  /* **ADR-369**：`.rodata` 并进 text 段（同一个 PT_LOAD）。
   *
   * 为什么：整个镜像在 4 GiB 之上（`USER_VA_BASE = 0x100000000`），而
   * `R_X86_64_32S` 只能寻址 ±2 GiB。只要 `.rodata` 是**独立段**，链接器就会用
   * 绝对地址引用它（跳转表、函数指针表、`.map(...)` 的匿名常量），于是必然报
   * `relocation R_X86_64_32S out of range: 4295163904`。
   *
   * 并进 text 段之后，同一段内的引用走 **RIP 相对**，不产生 32S。
   * 代价：`.rodata` 变成 R+X（可执行）——本程序是单用户 shell，不加载不可信代码，
   * 这个代价可接受；W^X 的约束针对 `.data`（仍是 RW），那一条不变。
   */
  .text ALIGN(4K) : {
    *(.text.unlikely .text.unlikely.*)
    *(.text .text.*)
    /* **必须用通配 `.rodata*`**：函数专属的 section 名是 `.rodata._start`
     * 这种形状，`.rodata.*` 在部分链接器版本上匹配不到（本轮实测：加了这条
     * 通配之后 `.rodata._start` 才真的并进来）。 */
    *(.rodata*)
    *(.rdata*)
  } :text

  . = 0x100030000;
  .data ALIGN(4K) : {
    *(.data .data.*)
  } :data

  .bss ALIGN(4K) : {
    PROVIDE(__bss_start = .);
    *(.bss .bss.*)
    *(COMMON)
  } :data

  /DISCARD/ : {
    *(.comment)
    *(.eh_frame .eh_frame.*)
    *(.note .note.*)
    *(.gcc_except_table)
  }
}