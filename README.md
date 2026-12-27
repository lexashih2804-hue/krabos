# KrabOS 0.2

Минимальная bare-metal операционная система на чистом Rust (`no_std`) без сторонних крейтов — со своим UEFI-загрузчиком, графическим установщиком (GPT + FAT32), двойной буферизацией, оконным интерфейсом без терминала и собственными драйверами.

## Возможности

- **Собственный UEFI-установщик** (`crates/installer`) — находит пустой виртуальный диск через `BlockIo`, даёт задать `hostname`, `username`, тему и таймаут загрузки, создаёт GPT (Protective MBR + primary/backup заголовки + CRC32) и FAT32 ESP, записывает `\EFI\BOOT\BOOTX64.EFI`, `\OS\KERNEL.BIN`, `\OS\OS.CFG`, `\README.TXT` с проверкой обратным чтением.
- **Собственный UEFI-загрузчик** (`crates/bootloader`) — графическое меню загрузки, парсинг ELF64 PIE и `R_X86_64_RELATIVE`-релокаций, сбор карты памяти/GOP/ACPI RSDP, `ExitBootServices()`.
- **Ядро `x86_64-unknown-none`** (`crates/kernel`) — свой стек `128 КиБ`, GDT, 4-уровневый identity map (`2 MiB` pages), IDT (графический экран kernel panic для исключений `0..21`), 8259 PIC (`IRQ0/1/2/12`), PIT `100 Гц`.
- **Свои драйверы:**
  - `PCI` (`0xCF8`/`0xCFC`) — сканирование шины, включение Bus Master DMA и MMIO
  - `CMOS RTC` (`0x70`/`0x71`) — реальные дата и время
  - `PS/2 Keyboard` (`IRQ1`) и `PS/2 Mouse` (`IRQ12`)
  - `AHCI SATA DMA` — `IDENTIFY DEVICE`, `READ DMA EXT`, `WRITE DMA EXT`
  - `GPT + FAT32` (чтение/запись, `crates/common/src/fat32.rs`)
- **Графический рабочий стол (без терминала):** двойная буферизация (`~4,2 МБ` ОЗУ вместе со всеми драйверами и `4 МБ` бэкбуфером), иконки, панель задач, перетаскиваемые перекрывающиеся окна и 6 приложений: `Files`, `Notes`, `Devices`, `Monitor`, `Settings`, `Snake`.

## Структура

```text
crates/
  common/       UEFI ABI, GOP-графика, шрифт 8x8, OS.CFG, GPT/FAT32 (форматирование и чтение/запись)
  kernel/       bare-metal ядро x86_64, драйверы (pci, rtc, mouse, ahci), оконный GUI
  bootloader/   UEFI-загрузчик (BOOTX64.EFI)
  installer/    UEFI-установщик с вшитыми bootloader.efi и kernel.bin
scripts/
  build.py      тесты, сборка всех таргетов, генерация EFI ISO и VMware ВМ
```

## Сборка

Требуются:
- Rust с таргетами `x86_64-unknown-uefi` и `x86_64-unknown-none`
- Python 3
- `xorriso` (путь задаётся в `scripts/build.py`)
- VMware Workstation (`vmware-vdiskmanager.exe`, опционально для автоподготовки `.vmdk`/`.vmx`)

```bash
python scripts/build.py
```

Тесты библиотеки (CRC32, `OS.CFG`, разметка GPT + FAT32, запись/перемонтирование FAT32):

```bash
cargo test -p common --features std
```

## Известные ограничения

- Поддержка железа ориентирована на VMware / стандартный AHCI + PS/2 + UEFI GOP (драйверов сети, звука и USB пока нет).
- Установщик полностью перезаписывает выбранный диск — запускай только на пустом виртуальном диске.
