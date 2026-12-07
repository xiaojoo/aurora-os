/* **ADR-406**：WP-6 L0 推理探针的链接脚本。
 * 约束与 user/sseprobe/link.ld 同源（来自内核侧解析器 kernel/src/elf.rs）：
 *   1) e_type = ET_EXEC；
 *   2) 段落在 [USER_VA_BASE, USER_VA_TOP)；
 *   3) 每段 p_vaddr 与 p_offset 对 4 KiB 同余，不允许 W+X 同段。
 *
 * **基址与其它产物错开**：hello 0x100000000、probe 0x100080000、
 * sseprobe 0x1000c0000。这里从 0x1000e0000起。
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
  /* **ADR-407**：基址由编译器参数决定 —— 同一份源要能链出两份基址不同的容器。 */
  . = DEFINED(MLPROBE_BASE) ? MLPROBE_BASE : 0x1000e0000;

  .text ALIGN(4K) : {
    *(.text.unlikely .text.unlikely.*)
    *(.text .text.*)
  } :text

  . = DEFINED(MLPROBE_BASE) ? MLPROBE_BASE + 0x1000 : 0x1000e1000;
  .rodata ALIGN(4K) : {
    *(.rodata .rodata.*)
    *(.rdata)
  } :rodata

  . = DEFINED(MLPROBE_BASE) ? MLPROBE_BASE + 0x2000 : 0x1000e2000;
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
