"""Эталонный дамп iTunesDB через pygpod для сверки с Rust-парсером.

    python rust/ipod_oracle.py <iTunesDB> <oracle.json>

Пишет JSON с тем, что разобрал pygpod на уровне записей: версию базы, все треки
(заголовок mhit + строки из mhod) и плейлисты (mhyp + mhip). Rust-тест
`ipod::db::tests::matches_pygpod_oracle` сравнивает дамп со своим разбором.

pygpod нужен только для проверки: рабочий код Rust от него не зависит.
"""

from __future__ import annotations

import json
import sys
import warnings
from pathlib import Path

warnings.filterwarnings("ignore")

from pygpod.db.parser import parse_itunesdb  # noqa: E402


def mhod(record, mhod_type: int):
    value = record.get_mhod(mhod_type)
    return value


def track_dump(record) -> dict:
    f = record.fields
    return {
        "dbid": f.get("dbid", 0),
        "track_id": f.get("track_id", 0),
        "title": mhod(record, 1),
        "artist": mhod(record, 4),
        "album": mhod(record, 3),
        "albumartist": mhod(record, 22),
        "genre": mhod(record, 5),
        "composer": mhod(record, 12),
        "comment": mhod(record, 8),
        "grouping": mhod(record, 13),
        "filetype": mhod(record, 6),
        "ipod_path": mhod(record, 2),
        "year": f.get("year", 0),
        "track_number": f.get("track_number", 0),
        "total_tracks": f.get("total_tracks", 0),
        "cd_number": f.get("cd_number", 0),
        "total_cds": f.get("total_cds", 0),
        "file_size": f.get("file_size", 0),
        "duration_ms": f.get("tracklen", 0),
        "bitrate": f.get("bitrate", 0),
        "sample_rate": f.get("samplerate", 0),
        "media_type": f.get("media_type", 0),
        "artwork_count": f.get("artwork_count", 0),
        "artwork_size": f.get("artwork_size", 0),
        "has_artwork": f.get("has_artwork", 0),
    }


def playlist_dump(record) -> dict:
    f = record.fields
    return {
        "name": mhod(record, 1),
        "playlist_id": f.get("playlist_id", 0),
        "playlist_type": f.get("playlist_type", 0),
        "track_ids": [
            child.fields.get("track_id", 0)
            for child in record.children
            if child.magic == b"mhip"
        ],
    }


def main() -> int:
    if len(sys.argv) != 3:
        print(__doc__)
        return 2
    source, target = Path(sys.argv[1]), Path(sys.argv[2])
    root = parse_itunesdb(source.read_bytes(), damage=[])

    tracks: list[dict] = []
    playlists: list[dict] = []
    for section in root.children:
        section_type = section.fields.get("mhsd_type")
        for listing in section.children:
            if section_type == 1 and listing.magic == b"mhlt":
                tracks.extend(track_dump(item) for item in listing.children)
            elif section_type == 2 and listing.magic == b"mhlp":
                playlists.extend(playlist_dump(item) for item in listing.children)

    payload = {
        "db_version": root.fields.get("db_version", 0),
        "platform": root.fields.get("platform", 0),
        "tracks": tracks,
        "playlists": playlists,
    }
    target.write_text(json.dumps(payload, ensure_ascii=False), encoding="utf-8")
    print(f"треков: {len(tracks)}, плейлистов: {len(playlists)} → {target}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
