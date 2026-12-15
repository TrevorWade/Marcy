use rusqlite::Connection;

pub fn initialize_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "
        PRAGMA journal_mode = WAL;
        PRAGMA foreign_keys = ON;
        PRAGMA synchronous = NORMAL;

        CREATE TABLE IF NOT EXISTS folders (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            uri_or_path TEXT NOT NULL UNIQUE,
            name TEXT NOT NULL,
            kind TEXT NOT NULL CHECK (kind IN ('music', 'audiobook')),
            last_scanned_at INTEGER,
            custom_art_hash TEXT
        );

        CREATE TABLE IF NOT EXISTS tracks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            folder_id INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
            uri TEXT NOT NULL UNIQUE,
            file_name TEXT NOT NULL,
            media_type TEXT NOT NULL CHECK (media_type IN ('music', 'audiobook')),
            title TEXT NOT NULL,
            artist TEXT NOT NULL,
            album_artist TEXT NOT NULL,
            album TEXT NOT NULL,
            track_no INTEGER,
            disc_no INTEGER,
            duration_ms INTEGER NOT NULL DEFAULT 0,
            art_hash TEXT,
            mtime INTEGER NOT NULL DEFAULT 0,
            size_bytes INTEGER NOT NULL DEFAULT 0,
            lrc_uri TEXT,
            last_played_at INTEGER
        );

        CREATE TABLE IF NOT EXISTS chapters (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
            chapter_index INTEGER NOT NULL,
            title TEXT NOT NULL,
            start_ms INTEGER NOT NULL,
            end_ms INTEGER NOT NULL,
            UNIQUE(track_id, chapter_index)
        );

        CREATE TABLE IF NOT EXISTS audiobook_progress (
            track_id INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
            position_ms INTEGER NOT NULL DEFAULT 0,
            chapter_index INTEGER NOT NULL DEFAULT 0,
            playback_speed REAL NOT NULL DEFAULT 1.0,
            updated_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS bookmarks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
            position_ms INTEGER NOT NULL,
            note TEXT NOT NULL DEFAULT '',
            created_at INTEGER NOT NULL
        );

        CREATE VIRTUAL TABLE IF NOT EXISTS search_fts USING fts5(
            entity_type,
            entity_id UNINDEXED,
            title,
            subtitle,
            album,
            tokenize = 'unicode61 remove_diacritics 2'
        );

        CREATE INDEX IF NOT EXISTS idx_tracks_folder ON tracks(folder_id);
        CREATE INDEX IF NOT EXISTS idx_tracks_media_type ON tracks(media_type);
        CREATE INDEX IF NOT EXISTS idx_tracks_artist ON tracks(artist);
        CREATE INDEX IF NOT EXISTS idx_tracks_album ON tracks(album, album_artist);
        CREATE INDEX IF NOT EXISTS idx_chapters_track ON chapters(track_id, chapter_index);
        CREATE INDEX IF NOT EXISTS idx_bookmarks_track ON bookmarks(track_id, position_ms);

        CREATE TABLE IF NOT EXISTS queue_meta (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            current_track_json TEXT,
            current_position_ms INTEGER NOT NULL DEFAULT 0,
            shuffle_enabled INTEGER NOT NULL DEFAULT 0,
            repeat_mode TEXT NOT NULL DEFAULT 'off',
            context_label TEXT NOT NULL DEFAULT '',
            updated_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS queue_items (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            section TEXT NOT NULL CHECK (section IN ('history', 'user_queue', 'context_queue', 'original_order')),
            position INTEGER NOT NULL,
            track_json TEXT NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_queue_items_section ON queue_items(section, position);

        CREATE TABLE IF NOT EXISTS audio_settings (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            eq_enabled INTEGER NOT NULL DEFAULT 0,
            eq_preamp_db REAL NOT NULL DEFAULT 0.0,
            eq_bands_json TEXT NOT NULL DEFAULT '[0,0,0,0,0,0,0,0,0,0]',
            active_eq_preset TEXT,
            crossfade_ms INTEGER NOT NULL DEFAULT 0,
            music_speed REAL NOT NULL DEFAULT 1.0,
            updated_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS eq_presets (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL UNIQUE,
            preamp_db REAL NOT NULL DEFAULT 0.0,
            bands_json TEXT NOT NULL,
            created_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS lyrics_cache (
            track_uri TEXT PRIMARY KEY,
            source TEXT NOT NULL,
            synced_lrc TEXT,
            plain_lyrics TEXT,
            instrumental INTEGER NOT NULL DEFAULT 0,
            offset_ms INTEGER NOT NULL DEFAULT 0,
            fetched_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS importer_settings (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            download_root TEXT NOT NULL DEFAULT '',
            audio_format TEXT NOT NULL DEFAULT 'mp3',
            spotify_client_id TEXT NOT NULL DEFAULT '',
            spotify_client_secret TEXT NOT NULL DEFAULT '',
            updated_at INTEGER NOT NULL DEFAULT 0
        );

        CREATE TABLE IF NOT EXISTS spotify_imports (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            folder_id INTEGER NOT NULL UNIQUE REFERENCES folders(id) ON DELETE CASCADE,
            canonical_key TEXT NOT NULL UNIQUE,
            spotify_url TEXT NOT NULL,
            kind TEXT NOT NULL,
            title TEXT NOT NULL,
            thumbnail_url TEXT,
            last_synced_at INTEGER,
            last_added_count INTEGER NOT NULL DEFAULT 0,
            last_skipped_count INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_spotify_imports_key ON spotify_imports(canonical_key);
        ",
    )?;

    // Idempotent column migration for existing SQLite databases created before custom folder covers.
    let _ = conn.execute("ALTER TABLE folders ADD COLUMN custom_art_hash TEXT", []);
    Ok(())
}
