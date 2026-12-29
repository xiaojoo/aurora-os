OUTPUT_FORMAT(elf64-x86-64)
OUTPUT_ARCH(i386:x86-64)
ENTRY(_start)

PHDRS {
  text   PT_LOAD FLAGS(5);
  rodata PT_LOAD FLAGS(4);
  data   PT_LOAD FLAGS(6);
}

SECTIONS {
  . = 0x100090000;
  .text ALIGN(4K) : { *(.text.unlikely .text.unlikely.*) *(.text .text.*) } :text
  . = ALIGN(4K);
  .rodata ALIGN(4K) : { *(.rodata .rodata.*) *(.rdata) } :rodata
  . = ALIGN(4K);
  .slots ALIGN(4K) : { KEEP(*(.slots .slots.*)) } :data
  .data ALIGN(4K) : { *(.data .data.*) } :data
  .bss ALIGN(4K) : { *(.bss .bss.*) *(COMMON) } :data
  /DISCARD/ : { *(.comment) *(.eh_frame .eh_frame.*) *(.note .note.*) *(.gcc_except_table) }
}