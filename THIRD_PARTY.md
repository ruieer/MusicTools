# Сторонние компоненты

Собранный Python-версия `MusicTools.exe` включает перечисленные компоненты; исходники и лицензии — по ссылкам.
Зависимости Rust-версии приведены в отдельном разделе ниже.

| Компонент | Назначение | Лицензия |
|---|---|---|
| [ffmpeg / ffprobe](https://www.gyan.dev/ffmpeg/builds/) | перекодировка, громкость, обложки | GPL v3 (сборка essentials) |
| [yt-dlp](https://github.com/yt-dlp/yt-dlp) | скачивание с YouTube и SoundCloud | Unlicense |
| [pygpod](https://github.com/Bionded/pygpod) | чтение и запись базы iPod | LGPL-2.1-or-later |
| [CustomTkinter](https://github.com/TomSchimansky/CustomTkinter) | интерфейс | MIT |
| [mutagen](https://mutagen.readthedocs.io/) | теги и обложки | GPL-2.0-or-later |
| [Pillow](https://python-pillow.org/) | обработка изображений | HPND |
| [requests](https://requests.readthedocs.io/) | HTTP | Apache-2.0 |
| [rapidfuzz](https://github.com/rapidfuzz/RapidFuzz) | нечёткое сравнение названий | MIT |

ffmpeg распространяется отдельным бинарником: исходный код — https://ffmpeg.org/download.html.

## Rust-версия

| Компонент | Назначение | Лицензия |
|---|---|---|
| [eframe / egui](https://github.com/emilk/egui) | окно и графический интерфейс | MIT OR Apache-2.0 |
| [image](https://github.com/image-rs/image) | декодирование и обработка обложек | MIT OR Apache-2.0 |
| [lofty](https://github.com/rust-lofty/lofty) | чтение и запись аудиотегов | MIT OR Apache-2.0 |
| [ureq](https://github.com/ggez/ureq) | HTTP-запросы к сервисам метаданных | MIT OR Apache-2.0 |
| [serde](https://github.com/serde-rs/serde) / [serde_json](https://github.com/serde-rs/json) | сериализация настроек и разбор ответов API | MIT OR Apache-2.0 |
| [unicode-casefold](https://github.com/lfairy/unicode-casefold) | сортировочные ключи медиатеки iPod | MIT OR Apache-2.0 |
| [unicode-normalization](https://github.com/unicode-rs/unicode-normalization) | нормализация сортировочных ключей | MIT OR Apache-2.0 OR Unicode-3.0 |

Таблица моделей iPod в `rust/src/ipod/models.rs` портирована из `pygpod 0.2.3`
(`pygpod/device/models.py`, LGPL-2.1-or-later).

Изображение iPod nano 2G в `rust/assets/ipod_nano2g.png` взято с Wikimedia Commons:
[2G Nano iPod.svg](https://commons.wikimedia.org/wiki/File:2G_Nano_iPod.svg), авторы **House** и **Eduloqui**,
лицензия [CC BY-SA 3.0](https://creativecommons.org/licenses/by-sa/3.0/).
