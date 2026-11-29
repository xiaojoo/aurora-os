/* Aurora fixed-image linker script.
 * Base is mm::USER_VA_BASE (4 GiB); the complete image stays below
 * USER_MMAP_BASE (4 GiB + 1 MiB). Each PT_LOAD is page-congruent and W^X.
 */
OUTPUT_FORMAT(elf64-x86-64)
OUTPUT_ARCH(i386:x86-64)
ENTRY(_start)

PHDRS
{
  text   PT_LOAD FLAGS(5); /* PF_R | PF_X */
  rodata PT_LOAD FLAGS(4); /* PF_R */
  data   PT_LOAD FLAGS(6); /* PF_R | PF_W */
  stack  PT_GNU_STACK FLAGS(6); /* explicit non-executable stack */
}

SECTIONS
{
  . = 0x100000000;
  .text ALIGN(0x1000) : {
    *(.init .init.*)
    *(.text.unlikely .text.unlikely.*)
    *(.text .text.*)
    *(.fini .fini.*)
  } :text
  . = ALIGN(0x1000);
  .rodata ALIGN(0x1000) : {
    *(.rodata .rodata.*)
    *(.rdata .rdata.*)
    *(.gnu.linkonce.r.*)
  } :rodata
  . = ALIGN(0x1000);
  .data ALIGN(0x1000) : {
    *(.init_array .init_array.*)
    *(.fini_array .fini_array.*)
    *(.data .data.*)
    *(.got .got.*)
  } :data
  . = ALIGN(0x1000);
  .bss ALIGN(0x1000) : {
    PROVIDE(__bss_start = .);
    *(.bss .bss.*)
    *(COMMON)
    PROVIDE(__bss_end = .);
  } :data
  /DISCARD/ : {
    *(.comment)
    *(.note .note.*)
    *(.eh_frame .eh_frame.*)
    *(.eh_frame_hdr)
    *(.gcc_except_table .gcc_except_table.*)
    *(.tm_clone_table)
  }
}
