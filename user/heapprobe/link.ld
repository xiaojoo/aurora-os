/* **ADR-529**：堆探针的链接脚本。
 *
 * 与 `auicalc` 同一形状——它那一份已实测可用。
 *
 * **为什么要 `.slots`**：堆探针要把两个读数（堆基址、已用字节）
 * 交给内核。而串口输出需要 console 句柄，那句柄要经 `si_va` 取——
 * 而 `spawn_user` 的第三参传 0 时根本拿不到。**共享内存槽是这里正确的交通道。**
 */

OUTPUT_FORMAT(elf64-x86-64)
OUTPUT_ARCH(i386:x86-64)
ENTRY(_start)

PHDRS {
  text   PT_LOAD FLAGS(5);
  rodata PT_LOAD FLAGS(4);
  data   PT_LOAD FLAGS(6);
}

SECTIONS {
  . = 0x100000000;
  .text ALIGN(4K) : { *(.text.unlikely .text.unlikely.*) *(.text .text.*) } :text
  .rodata ALIGN(4K) : { *(.rodata .rodata.*) *(.rdata) } :rodata
  /* `.slots` 放 data 段最前，第一个 8 字节是哨兵魔数——与 auicalc 同一做法。 */
  . = 0x100080000;
  .slots ALIGN(4K) : {
    KEEP(*(.slots .slots.*))
  } :data
  .data ALIGN(4K) : { *(.data .data.*) } :data
  .bss ALIGN(4K) : { *(.bss .bss.*) *(COMMON) } :data
  /DISCARD/ : { *(.comment) *(.eh_frame .eh_frame.*) *(.note .note.*) *(.gcc_except_table) }
}
