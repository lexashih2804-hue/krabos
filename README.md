# KrabOS 0.6 Aurora

Минимальная bare-metal операционная система на чистом Rust (`no_std`) без сторонних крейтов — со своим UEFI-загрузчиком, графическим установщиком с **поддержкой мыши** и редактором разделов GPT/FAT32, дизайном Aurora glassmorphism, встроенным шрифтом + печатью EN/RU, собственными драйверами, встроенным софтом и **плагином для Unity**.

## Возможности

- **UEFI-установщик с мышью и боковой панелью шагов** (`crates/installer`) — бесшовная мышь VMware `vmmouse` прямо в мастере установки, язык (`Русский` / `English`), часовой пояс, профиль запуска, имя ПК/пользователя, живая Aurora-тема, выбор диска с индикатором таблицы (`GPT: N parts` / `MBR` / `EMPTY`).
  - **Редактор разметки дисков:** пресеты `Single ESP`, `Standard` (ESP + DATA), `Safe + Recovery` (ESP + RECOVERY + DATA), изменение размера каждого раздела (`-` / `+`, клик по размеру — занять всё свободное место), добавление до 5 разделов (`+ DATA`, `+ RECOVERY`, при нехватке места автоматически сжимаются крупнейшие разделы), удаление, пропорциональная карта диска со свободным местом, полная или быстрая проверка после записи.
  - **Гибкая разметка GPT/FAT32:** до 5 разделов с выравниванием по 1 MiB, protective MBR, основной и резервный GPT с CRC32; ESP (`KRABOS_ESP`), несколько пользовательских FAT32-разделов (`KRAB_DATA`, `KRAB_DATA2`, …) и раздел восстановления `KRAB_REC` с копиями `BOOTX64.EFI`, `KERNEL.BIN`, `OS.CFG`, `RECOVERY.TXT`. Итог разметки сохраняется в `OS.CFG` (`esp_mb`, `data_mb`, `recovery_mb`, `parts`).
- **UEFI-загрузчик** (`crates/bootloader`) — стеклянное меню Aurora, ELF64 PIE + `R_X86_64_RELATIVE`, `ExitBootServices()`.
- **Ядро `x86_64-unknown-none`** (`crates/kernel`) — стек `128 КиБ`, GDT, 4-уровневый identity map, IDT (panic-экран), PIC (`IRQ0/1/2/12`), PIT `100 Гц`.
- **Свои драйверы:** `PCI`, `CMOS RTC`, `PS/2 Keyboard (IRQ1)`, `PS/2 Mouse (IRQ12)`, **VMware `vmmouse` (`0x5658`)**, `AHCI SATA DMA`, `GPT + FAT32 R/W` (разделы `ESP` и `DATA`).
- **Рабочий стол Aurora (без терминала):**
  - **ПКМ-меню по рабочему столу**, плавающий центральный док, меню «Пуск» (`3×3`), окна со скруглением (`—` / `□` / `×`), печать на **RU/EN** в Блокноте.
  - **9 встроенных приложений:** `Files` (`ESP`/`DATA` + запуск `.KBG`), `Блокнот` (RU/EN, вкладки, счётчик символов/строк, сохранение на диск), `Devices`, `Monitor`, `Settings`, `Snake`, **`Калькулятор`**, **`Paint`**, **`KrabPlay`** (нативный движок `.KBG`-игр с предзагруженной `DEMO.KBG`).
- **Плагин для Unity (`unity-plugin/com.krabos.exporter`)** — UPM-пакет для Unity Editor (`Window → KrabOS → Export Game (.KBG)`), экспортирующий 2D/платформер-сцены в бинарный формат `.KBG` (`KRABGAM1` v1) для запуска в **KrabPlay**.

## Сборка и тесты

```bash
cargo test -p common --features std
python scripts/build.py
```

## Secure Boot (цифровая подпись)

`scripts/build.py` автоматически подписывает `BOOTX64.EFI` и `INSTALLER.EFI` (Authenticode, SHA-256 + RSA-2048) ключом из `keys/` (создаётся при первой сборке, в git не попадает). Установщик вшивает уже подписанный загрузчик, поэтому после установки `\EFI\BOOT\BOOTX64.EFI` тоже подписан.

- Материалы для загрузки в `db`: `dist/secureboot/KrabOS.cer`, `KrabOS.esl`, `README.txt`.
- Прошивка доверяет только сертификатам из своей базы `db`: загрузи `KrabOS.cer` в Secure Boot → Key Management → Enroll key from file (или `KrabOS.esl` через `KeyTool.efi` / `efi-updatevar` в Setup Mode). Заводские ключи Microsoft можно оставить — Windows продолжит грузиться.
- Подпись своим сертификатом: `KRABOS_SIGN_KEY=... KRABOS_SIGN_CERT=... python scripts/build.py` (PEM).
- Проверка: `python scripts/krabos_sign.py --verify dist/BOOTX64.EFI dist/INSTALLER.EFI`.

## Известные ограничения

- Драйверы ориентированы на VMware / стандартный AHCI + PS/2 + UEFI GOP (сети, звука и USB пока нет).
- Плагин Unity использует Unity как редактор сцен/уровней и экспортирует `.KBG`-пакет; сам рантайм Unity (`UnityEngine`, C#, PhysX) в `no_std`-ядре не запускается.
- Установщик полностью перезаписывает выбранный диск — запускай только на пустом виртуальном диске.
- Ядро автоматически монтирует `ESP` (C:) и первый `DATA` (D:); дополнительные `DATA`-разделы и `RECOVERY` создаются и форматируются в FAT32, но в GUI ядра не монтируются. Раздел `RECOVERY` хранит резервные копии файлов, автоматического восстановления из него пока нет.
