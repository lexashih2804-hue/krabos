ENTRY(_start)

SECTIONS {
    . = 0x0;

    .text ALIGN(4096) : {
        *(.text.entry)
        *(.text .text.*)
    }

    .rodata ALIGN(4096) : {
        *(.rodata .rodata.*)
    }

    .data ALIGN(4096) : {
        *(.data .data.*)
    }

    .dynamic ALIGN(4096) : {
        *(.dynamic)
    }

    .rela.dyn ALIGN(8) : {
        *(.rela.dyn)
    }

    .got ALIGN(8) : {
        *(.got .got.plt)
    }

    .bss ALIGN(4096) : {
        __bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(4096);
        __bss_end = .;
    }

    /DISCARD/ : {
        *(.eh_frame*)
        *(.comment)
        *(.note.*)
    }
}
