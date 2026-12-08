/* **ADR-477**：计算器程序的链接脚本（手册 §10.7）。
 *
 * 三条约束都来自内核侧的解析器（kernel/src/elf.rs），不是风格偏好：
 *   1) `e_type = ET_EXEC`：M4-2 还没有重定位器，ET_DYN 会被明确拒绝；
 *   2) 段地址必须落在**低半区**（< 2^47），自称内核地址的容器一律 NotUserRange；
 *      并且必须落在内核加载器的窗口里（`mm::USER_VA_BASE = 4 GiB` 起，本脚本正好从那里起链）——
 *      窗口之外、低半区之内的地址会被 `SegmentOutsideWindow` 拒绝；
 *   3) 每个段的 `p_vaddr` 与 `p_offset` 必须对 4 KiB 同余（MisalignedSegment），
 *      所以每一段都单独 ALIGN(4K) 起步，且不允许 W+X 同段（WxViolation）。
 *
 * .slots 放在 data 段的最前面，并且第一个 8 字节是哨兵魔数：内核用例靠魔数
 * 确认"它以为的槽位地址"就是真的槽位地址，而不是靠"我记得链接脚本是这么排的"。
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

  .text ALIGN(4K) : {
    *(.text.unlikely .text.unlikely.*)
    *(.text .text.*)
  } :text

  /* **ADR-501**：加了 aui 五个 crate 之后 `.text` 超过了 4 KiB，
   * 而 `.rodata` 原来被写死在 `0x100001000` ⇒ 两段重叠 ⇒ 链接失败：
   *   rust-lld: error: section .text virtual address range overlaps with .rodata
   *
   * 现在把 `.rodata` 放到 **64 KiB** 处。这一项对应的隔离不靠「它估计够不够」，
   * 而靠链接器自己报错：下次再涨过 64 KiB 它会再报一次。 */
  /* **ADR-501：加了 aui 五个 crate 之后，三个隐形约束浮出来了：**
   *
   * 1) `.text` 超过了原来的 4 KiB ⇒ 与 `.rodata` 重叠；
   * 2) `.rodata` 变大 ⇒ 与 `.slots` 重叠；
   * 3) 把 `.slots` 挪远之后，`R_X86_64_32S` 重定位超出 ±2 GiB ——
   *    因为 `-C relocation-model=static` 用 32 位绝对寻址，两段相距不能太远。
   *
   * 所以布局改成「**四段相邻、各自 256 KiB 预留**」。
   * 预留量不是拍脑袋：下次哪一段涨破，链接器会再报一次 overlaps，
   * 而不是静默出一个错的镜像。 */
  . = 0x100000000;
  .text ALIGN(4K) : {
    *(.text.unlikely .text.unlikely.*)
    *(.text .text.*)
  } :text

  . = 0x100040000;
  .rodata ALIGN(4K) : {
    *(.rodata .rodata.*)
    *(.rdata)
  } :rodata

  /* **ADR-617：`.slots` 从 0x100080000 挪到 0x100100000。**
   *
   * 实测：`.rodata` 从 0x100040000 起，而 `.slots` 在 0x100080000 ——
   * 两者相距 256 KiB。加完三棵树（ADR-606/607/608）后 `.rodata` 超过了它，
   * 于是 `section .rodata virtual address range overlaps with .slots`。
   *
   * 这正是 ADR-501 那条注释预言的：「下次再涨过它会再报一次」。
   * 现在给它 768 KiB（0x100040000 → 0x100100000）。
   *
   * 为什么可以安全挪：内核测试靠 **program header** 定位 `.slots`，
   * 不写死地址（`kernel/src/ktests/diag/auicalc.rs:39`）。
   * 而 `pic` 重定位让两段相距不再受 ±2 GiB 限制。 */
  . = 0x100100000;
  .slots ALIGN(4K) : {
    KEEP(*(.slots .slots.*))
  } :data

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
