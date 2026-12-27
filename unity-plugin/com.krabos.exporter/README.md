# KrabOS Unity Exporter (`com.krabos.exporter`)

Плагин для Unity Editor, который экспортирует 2D/платформер-сцены в бинарный формат **`.KBG` (`KRABGAM1` v1)** — он запускается **нативно** внутри приложения **KrabPlay** в **KrabOS 0.4**.

> Важно: сам рантайм Unity (`UnityEngine`, C# IL2CPP/Mono, PhysX, шейдеры) в 150-килобайтном `no_std`-ядре не запускается. Плагин использует Unity как удобный **визуальный редактор уровней и сцен** и выгружает компактный `.KBG`-пакет для движка `KrabPlay` внутри KrabOS.

## Установка в Unity
1. Открой свой проект в Unity (`2020.3+`).
2. `Window → Package Manager → + → Add package from disk...`
3. Выбери `unity-plugin/com.krabos.exporter/package.json`.

## Как сделать игру под KrabOS
1. Расставь объекты в сцене (2D/3D кубы, спрайты).
2. Накинь на них компонент **`KrabOsEntity`** (выбери `Solid`, `Player`, `Coin`, `Hazard`, `Goal`, `Decor` и цвет) либо используй теги Unity (`Player`, `Coin`, `Hazard`, `Goal`, `Solid`).
3. Открой **`Window → KrabOS → Export Game (.KBG)`**, задай название, режим (`Platformer` / `Top-Down`) и границы сцены.
4. Нажми **`Export Active Scene -> .KBG`** — получишь файл `GAME.KBG` (`48 + N*16` байт).
5. Помести `.KBG` на FAT32-раздел диска KrabOS (`ESP:\OS\` или `DATA:\`), открой **`Files`** в KrabOS и кликни по файлу — игра сразу запустится в **`KrabPlay`**!
