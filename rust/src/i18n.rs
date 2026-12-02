//! Строки интерфейса на русском и английском.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Ru,
    En,
}

use std::sync::atomic::{AtomicU8, Ordering};

static CURRENT: AtomicU8 = AtomicU8::new(1);

/// Язык лога и фоновых задач: интерфейс выставляет его при старте и при смене языка.
/// По умолчанию — русский, как в Python-версии.
pub fn set_current(lang: Lang) {
    CURRENT.store(u8::from(lang.is_ru()), Ordering::Relaxed);
}

pub fn current() -> Lang {
    if CURRENT.load(Ordering::Relaxed) == 1 {
        Lang::Ru
    } else {
        Lang::En
    }
}

/// Строка на текущем языке лога: `t("Добавлено", "Added")`.
pub fn t(ru: &'static str, en: &'static str) -> &'static str {
    if current().is_ru() { ru } else { en }
}

impl Lang {
    /// "ru" / "en" / "auto"; авто — английский, как в свежей установке Python-версии.
    pub fn from_setting(value: &str) -> Lang {
        match value.trim().to_lowercase().as_str() {
            "ru" => Lang::Ru,
            _ => Lang::En,
        }
    }

    pub fn is_ru(self) -> bool {
        self == Lang::Ru
    }
}

#[derive(Clone, Copy)]
pub struct Labels {
    pub overview: &'static str,
    pub download: &'static str,
    pub workflows: &'static str,
    pub download_list: &'static str,
    pub manual_fix: &'static str,
    pub replace_live: &'static str,
    pub workflows_hint: &'static str,
    pub settings: &'static str,
    pub fix_covers: &'static str,
    pub covers_hint: &'static str,
    pub enrich: &'static str,
    pub refresh: &'static str,
    pub rename_template: &'static str,
    pub rename_hint: &'static str,
    pub gain_target: &'static str,
    pub gain_hint: &'static str,
    pub find_candidates: &'static str,
    pub no_selection: &'static str,
    pub candidates_empty: &'static str,
    pub log: &'static str,
    pub clear: &'static str,
    pub links: &'static str,
    pub links_hint: &'static str,
    pub start_download: &'static str,
    pub busy: &'static str,
    pub music_folder: &'static str,
    pub music_folder_hint: &'static str,
    pub saved: &'static str,
    pub ytdlp_missing: &'static str,
    pub library: &'static str,
    pub library_hint: &'static str,
    pub library_search: &'static str,
    pub library_empty: &'static str,
    pub library_apply: &'static str,
    pub library_delete: &'static str,
    pub library_delete_confirm: &'static str,
    pub library_year: &'static str,
    pub library_track: &'static str,
    pub field_title: &'static str,
    pub field_artist: &'static str,
    pub field_album: &'static str,
    pub field_albumartist: &'static str,
    pub field_genre: &'static str,
    pub eject: &'static str,
    pub stop: &'static str,
    pub stopping: &'static str,
}

pub fn labels(lang: Lang) -> Labels {
    match lang {
        Lang::Ru => Labels {
            overview: "Обзор",
            download: "Загрузка",
            workflows: "Сценарии",
            download_list: "Скачать список current_list.txt",
            manual_fix: "Ручной разбор (уверенные кандидаты)",
            replace_live: "Download/Replace по links.txt",
            workflows_hint: "Список: current_list.txt или my_music_list.txt. Замена: строки URL | Artist - Title и URL => Artist - Title в links.txt. Ручной разбор не открывает браузер и применяет только увертные совпадения.",
            settings: "Настройки",
            fix_covers: "Исправить обложки",
            covers_hint: "Каждому m4a/mp3 в папке музыки — обложка выбранного размера; однотонные полосы по краям срезаются, картинка растягивается в квадрат.",
            enrich: "Обновить теги и обложки (сеть)",
            refresh: "Обновить список",
            rename_template: "Шаблон имени",
            rename_hint: "Поля: {artist}, {title}, {album}, {year}, {genre}. Запрещённые символы заменяются, совпадения получают номер в скобках.",
            gain_target: "Цель громкости, LUFS",
            gain_hint: "Замер по EBU R128 через ffmpeg loudnorm; при нормализации файл один раз перекодируется, оригинал — в gain_backup.",
            find_candidates: "Найти кандидатов",
            no_selection: "Выберите файл в списке слева.",
            candidates_empty: "Кандидатов нет: нажмите «Найти кандидатов» или у файла нет исполнителя и названия.",
            log: "Лог",
            clear: "Очистить",
            links: "Ссылки (по одной в строке)",
            links_hint: "Ссылки YouTube и SoundCloud. Скачивает yt-dlp, дорожку перекодирует ffmpeg.",
            start_download: "Скачать",
            busy: "Выполняется…",
            music_folder: "Папка музыки",
            music_folder_hint: "Пусто — папка music рядом с программой",
            saved: "Настройки сохранены",
            ytdlp_missing: "yt-dlp не найден: положите yt-dlp.exe в tools\\bin или bin",
            library: "Медиатека iPod",
            library_hint: "Правка меняет только iTunesDB; аудиофайлы не перезаписываются. Ctrl+клик добавляет трек к выбору.",
            library_search: "Поиск",
            library_empty: "Найдите iPod и обновите список треков.",
            library_apply: "Применить изменения",
            library_delete: "Удалить выбранные",
            library_delete_confirm: "Удалить треки с iPod?",
            library_year: "Год",
            library_track: "№ трека",
            field_title: "Название",
            field_artist: "Исполнитель",
            field_album: "Альбом",
            field_albumartist: "Исполнитель альбома",
            field_genre: "Жанр",
            eject: "Извлечь iPod",
            stop: "Остановить",
            stopping: "Остановка…",
        },
        Lang::En => Labels {
            overview: "Overview",
            download: "Download",
            workflows: "Workflows",
            download_list: "Download current_list.txt",
            manual_fix: "Manual review (confident matches)",
            replace_live: "Download/Replace from links.txt",
            workflows_hint: "List: current_list.txt or my_music_list.txt. Replacement: URL | Artist - Title and URL => Artist - Title lines in links.txt. Manual review does not open a browser and applies only confident matches.",
            settings: "Settings",
            fix_covers: "Fix covers",
            covers_hint: "Every m4a/mp3 in the music folder gets a cover of the chosen size; uniform bars are trimmed and the image is stretched into a square.",
            enrich: "Refresh tags and covers (network)",
            refresh: "Refresh list",
            rename_template: "Name template",
            rename_hint: "Fields: {artist}, {title}, {album}, {year}, {genre}. Illegal characters are replaced, duplicates get a number in brackets.",
            gain_target: "Loudness target, LUFS",
            gain_hint: "EBU R128 measurement through ffmpeg loudnorm; normalising re-encodes once and keeps the original in gain_backup.",
            find_candidates: "Find candidates",
            no_selection: "Pick a file in the list on the left.",
            candidates_empty: "No candidates: press “Find candidates”, or the file has no artist and title.",
            log: "Log",
            clear: "Clear",
            links: "Links (one per line)",
            links_hint: "YouTube and SoundCloud links. Downloaded by yt-dlp, converted with ffmpeg.",
            start_download: "Download",
            busy: "Running…",
            music_folder: "Music folder",
            music_folder_hint: "Empty — the music folder next to the app",
            saved: "Settings saved",
            ytdlp_missing: "yt-dlp not found: put yt-dlp.exe into tools\\bin or bin",
            library: "iPod Library",
            library_hint: "Editing changes iTunesDB only; audio files are not rewritten. Ctrl+click adds a track to the selection.",
            library_search: "Search",
            library_empty: "Find an iPod and refresh the track list.",
            library_apply: "Apply changes",
            library_delete: "Delete selected",
            library_delete_confirm: "Delete tracks from the iPod?",
            library_year: "Year",
            library_track: "Track no.",
            field_title: "Title",
            field_artist: "Artist",
            field_album: "Album",
            field_albumartist: "Album artist",
            field_genre: "Genre",
            eject: "Eject iPod",
            stop: "Stop",
            stopping: "Stopping…",
        },
    }
}
