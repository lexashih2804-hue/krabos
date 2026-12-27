# KrabOS 0.3 Aurora

Минимальная bare-metal операционная система на чистом Rust (`no_std`) без сторонних крейтов — со своим UEFI-загрузчиком, 5-шаговым графическим установщиком (GPT + FAT32, мультираздел), дизайном в стиле Fluent/Aurora glassmorphism, встроенным шрифтом EN/RU и собственными драйверами.

## Возможности

- **Собственный 5-шаговый UEFI-установщик** (`crates/installer`) — язык (`Русский` / `English`), часовой пояс `UTC-12..+14`, профиль запуска (`Рабочий стол` / `Минимум`), имя ПК/пользователя, живая смена Aurora-темы, список дисков с меткой `[GPT]`/`[EMPTY]`, схема **1 раздел ESP** или **2 раздела GPT (`KRABOS_ESP` + `KRAB_DATA` FAT32)** с визуальной картой разделов, ползунками размеров и проверкой CRC32.
- **Собственный UEFI-загрузчик** (`crates/bootloader`) — стеклянное меню Aurora с языком/темой из `OS.CFG`, парсинг ELF64 PIE и `R_X86_64_RELATIVE`-релокаций, сбор карты памяти/GOP/ACPI RSDP, `ExitBootServices()`.
- **Ядро `x86_64-unknown-none`** (`crates/kernel`) — свой стек `128 КиБ`, GDT, 4-уровневый identity map (`2 MiB` pages), IDT (panic-экран для исключений `0..21`), 8259 PIC (`IRQ0/1/2/12`), PIT `100 Гц`.
- **Свои драйверы:**
  - `PCI` (`0xCF8`/`0xCFC`) — сканирование шины, включение Bus Master DMA и MMIO
  - `CMOS RTC` (`0x70`/`0x71`) — реальные дата и время
  - `PS/2 Keyboard` (`IRQ1`), `PS/2 Mouse` (`IRQ12`) и **VMware `vmmouse`** (`0x5658`, бесшовный абсолютный курсор)
  - `AHCI SATA DMA` — `IDENTIFY DEVICE`, `READ DMA EXT`, `WRITE DMA EXT`
  - `GPT + FAT32` (чтение/запись, `crates/common/src/fat32.rs`)
- **Рабочий стол Aurora (без терминала):** процедурные обои без бандинга, матовое стекло, мягкие тени, плавающий центральный док с переключателем `EN`/`RU`, меню «Пуск», перекрывающиеся окна (свернуть / развернуть / закрыть / перетащить) и 6 приложений: `Files`, `Notes`, `Devices`, `Monitor`, `Settings`, `Snake`.

## Структура

```text
crates/
  common/       UEFI ABI, glassmorphism GFX, шрифт 8x8 EN/RU, OS.CFG, GPT/FAT32 (формат + R/W)
  kernel/       bare-metal ядро x86_64, драйверы (pci, rtc, mouse+vmmouse, ahci), Aurora GUI
  bootloader/   UEFI-загрузчик Aurora (BOOTX64.EFI)
  installer/    5-шаговый UEFI-установщик с вшитыми bootloader.efi и kernel.bin
scripts/
  build.py      тесты, сборка всех таргетов, генерация krabos-v0.3.iso и VMware ВМ
```

## Сборка и тесты

```bash
cargo test -p common --features std
python scripts/build.py
```

Требуются Rust с таргетами `x86_64-unknown-uefi` и `x86_64-unknown-none`, Python 3 и `xorriso` (путь настраивается в `scripts/build.py`).

## Известные ограничения

- Ориентировано на VMware / стандартный AHCI + PS/2 + UEFI GOP (драйверов сети, звука и USB пока нет).
- Второй раздел `KRAB_DATA` создаётся и проверяется при установке, но в приложении `Files` пока монтируется только `ESP`.
- Установщик полностью перезаписывает выбранный диск — запускай только на пустом виртуальном диске.
