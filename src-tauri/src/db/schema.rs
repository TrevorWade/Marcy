//! SQLite schema definition and ordered `PRAGMA user_version` migrations for Marcy.
//!
//! Called exclusively by `Database::open` and `Database::open_in_memory` in `db/mod.rs`.
//! Every table definition in the initial DDL batch is written with `IF NOT EXISTS` and
//! reflects the latest schema (v4), while the subsequent `user_version` blocks upgrade
//! pre-existing databases created under older app versions.
//!
//! Critical invariants:
//! - `foreign_keys = ON` must remain enabled on every connection so deleting a folder or
//!   track cascades cleanly through `tracks`, `chapters`, `audiobook_progress`, `bookmarks`,
//!   `spotify_imports`, `favorites`, and `user_playlist_tracks`.
//! - Migrations are strictly ordered (v0 -> v1 -> v2 -> v3 -> v4) and idempotent so an
//!   interrupted or repeated startup safely converges on `user_version = 4`.
//! - Singleton settings/state tables (`queue_meta`, `audio_settings`, `importer_settings`)
//!   enforce `CHECK (id = 1)` so upserts target a single canonical row.

use std::collections::HashSet;

use rusqlite::Connection;

/// Configures connection PRAGMAs, creates missing tables/indexes, and runs pending
/// `PRAGMA user_version` migrations up to schema version 4.
///
/// PRAGMAs applied on every open:
/// - `journal_mode = WAL`: allows concurrent readers alongside writers and improves crash recovery.
/// - `foreign_keys = ON`: enforces `ON DELETE CASCADE` integrity across library and playlist tables.
/// - `synchronous = NORMAL`: safe with WAL while avoiding an fsync on every small write.
/// - `busy_timeout = 5000`: waits up to 5000 ms for transient SQLite locks before failing.
///
/// Returns any SQLite error encountered during DDL execution or migration; callers treat
/// this as fatal to opening the database.
pub fn initialize_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "
        PRAGMA journal_mode = WAL;
        PRAGMA foreign_keys = ON;
        PRAGMA synchronous = NORMAL;
        PRAGMA busy_timeout = 5000;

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
            last_played_at INTEGER,
            series TEXT,
            series_index REAL,
            subtitle TEXT,
            parent_dir TEXT,
            media_type_override TEXT CHECK (media_type_override IS NULL OR media_type_override IN ('music', 'audiobook')),
            metadata_version INTEGER NOT NULL DEFAULT 0,
            scanned_folder_kind TEXT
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
        CREATE INDEX IF NOT EXISTS idx_tracks_last_played ON tracks(media_type, last_played_at DESC);
        CREATE INDEX IF NOT EXISTS idx_audiobook_progress_updated ON audiobook_progress(updated_at DESC);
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
            folder_id INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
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
        CREATE INDEX IF NOT EXISTS idx_spotify_imports_folder ON spotify_imports(folder_id);

        CREATE TABLE IF NOT EXISTS favorites (
            track_id INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_favorites_created ON favorites(created_at DESC);

        CREATE TABLE IF NOT EXISTS user_playlists (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            description TEXT NOT NULL DEFAULT '',
            custom_art_hash TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS user_playlist_tracks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            playlist_id INTEGER NOT NULL REFERENCES user_playlists(id) ON DELETE CASCADE,
            track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
            position INTEGER NOT NULL,
            added_at INTEGER NOT NULL,
            UNIQUE(playlist_id, track_id)
        );
        CREATE INDEX IF NOT EXISTS idx_user_playlist_tracks_order ON user_playlist_tracks(playlist_id, position ASC);
        ",
    )?;

    // Schema migrations are checked against `PRAGMA user_version` rather than table presence
    // alone, so each upgrade step runs once and leaves older installs at version 4.
    let user_version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;

    // v0 -> v1: Add `folders.custom_art_hash` for user-supplied folder/playlist cover art
    // while preserving existing folder rows.
    if user_version < 1 {
        let mut stmt = conn.prepare("PRAGMA table_info(folders)")?;
        let has_custom_art = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .iter()
            .any(|name| name == "custom_art_hash");
        // Finalize the PRAGMA reader before issuing ALTER TABLE on the same connection.
        drop(stmt);

        if !has_custom_art {
            conn.execute("ALTER TABLE folders ADD COLUMN custom_art_hash TEXT", [])?;
        }
        conn.pragma_update(None, "user_version", 1i64)?;
    }

    // v1 -> v2: Drop the legacy `UNIQUE` constraint on `spotify_imports.folder_id` so multiple
    // imported singles can share one destination folder while `canonical_key` stays unique.
    if user_version < 2 {
        let create_sql: Option<String> = conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'spotify_imports'",
                [],
                |row| row.get(0),
            )
            .ok();

        // Collapse whitespace before matching so formatting variations in sqlite_master DDL
        // still detect the old inline UNIQUE constraint.
        let needs_rebuild = create_sql
            .as_deref()
            .map(|sql| {
                let normalized = sql
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .to_ascii_lowercase();
                normalized.contains("folder_id integer not null unique")
            })
            .unwrap_or(false);

        if needs_rebuild {
            // SQLite cannot drop a column-level UNIQUE constraint with ALTER TABLE; rebuild
            // atomically via a staging table and copy all existing rows intact.
            let tx = conn.unchecked_transaction()?;
            tx.execute_batch(
                "
                CREATE TABLE spotify_imports_v2 (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    folder_id INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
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
                INSERT INTO spotify_imports_v2 (
                    id, folder_id, canonical_key, spotify_url, kind, title, thumbnail_url,
                    last_synced_at, last_added_count, last_skipped_count, created_at
                )
                SELECT
                    id, folder_id, canonical_key, spotify_url, kind, title, thumbnail_url,
                    last_synced_at, last_added_count, last_skipped_count, created_at
                FROM spotify_imports;
                DROP TABLE spotify_imports;
                ALTER TABLE spotify_imports_v2 RENAME TO spotify_imports;
                CREATE INDEX IF NOT EXISTS idx_spotify_imports_key ON spotify_imports(canonical_key);
                CREATE INDEX IF NOT EXISTS idx_spotify_imports_folder ON spotify_imports(folder_id);
                ",
            )?;
            tx.commit()?;
        }

        conn.pragma_update(None, "user_version", 2i64)?;
    }

    // v2 -> v3: Add Liked Songs (`favorites`) and editable playlists (`user_playlists`,
    // `user_playlist_tracks` ordered by `position ASC`).
    if user_version < 3 {
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS favorites (
                track_id INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
                created_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_favorites_created ON favorites(created_at DESC);

            CREATE TABLE IF NOT EXISTS user_playlists (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                custom_art_hash TEXT,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS user_playlist_tracks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                playlist_id INTEGER NOT NULL REFERENCES user_playlists(id) ON DELETE CASCADE,
                track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
                position INTEGER NOT NULL,
                added_at INTEGER NOT NULL,
                UNIQUE(playlist_id, track_id)
            );
            CREATE INDEX IF NOT EXISTS idx_user_playlist_tracks_order ON user_playlist_tracks(playlist_id, position ASC);
            ",
        )?;
        conn.pragma_update(None, "user_version", 3i64)?;
    }

    // v3 -> v4: Add audiobook series/subtitle metadata, folder parent directory, manual
    // media_type override, metadata_version, scanned_folder_kind, and series index.
    if user_version < 4 {
        let existing_cols: HashSet<String> = {
            let mut stmt = conn.prepare("PRAGMA table_info(tracks)")?;
            let cols = stmt
                .query_map([], |row| row.get::<_, String>(1))?
                .collect::<rusqlite::Result<HashSet<_>>>()?;
            cols
        };

        let migrations = [
            ("series", "ALTER TABLE tracks ADD COLUMN series TEXT"),
            ("series_index", "ALTER TABLE tracks ADD COLUMN series_index REAL"),
            ("subtitle", "ALTER TABLE tracks ADD COLUMN subtitle TEXT"),
            ("parent_dir", "ALTER TABLE tracks ADD COLUMN parent_dir TEXT"),
            (
                "media_type_override",
                "ALTER TABLE tracks ADD COLUMN media_type_override TEXT CHECK (media_type_override IS NULL OR media_type_override IN ('music', 'audiobook'))",
            ),
            (
                "metadata_version",
                "ALTER TABLE tracks ADD COLUMN metadata_version INTEGER NOT NULL DEFAULT 0",
            ),
            (
                "scanned_folder_kind",
                "ALTER TABLE tracks ADD COLUMN scanned_folder_kind TEXT",
            ),
        ];

        for (col, sql) in migrations {
            if !existing_cols.contains(col) {
                conn.execute(sql, [])?;
            }
        }

        // Created after ALTER TABLE so upgrading v3 DBs never hit "no such column: series".
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_tracks_series ON tracks(media_type, series COLLATE NOCASE, series_index);",
            [],
        )?;
        conn.pragma_update(None, "user_version", 4i64)?;
    }

    Ok(())
}
