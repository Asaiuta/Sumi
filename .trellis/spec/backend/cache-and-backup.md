# Cache and backup

## Live cache operations

`AppServices::cache()` exposes `CacheService::usage()` and `clear(ClearCache)` on the bounded blocking queue. `CacheUsage` is a snapshot; measurement is read-only. Diagnostics do not own cache mutations. The desktop requests a snapshot on entry, refresh or completion of a clear. Count only direct regular files in provider audio directories, `remote-covers`, `motion-cover`, the online-lyrics root, and its owned `amll-ttml` directory; do not recurse. Reject linked directories and skip linked files. Local embedded cover art and the analysis database are outside these categories.

For a clear, the cache service acquires the download pause when clearing provider audio, cancels admitted jobs and waits for their writers, then takes the exclusive cache epoch guard shared with lyric publishers, TTML cache writers, remote-cover writers, and motion-cover writers. It advances the lyric epoch before lyric deletion; a fetch that started before the clear may finish its network work, but its later disk write is rejected. Writers hold the shared guard only across cache filesystem work, never network I/O. Remote-cover saves and `ClearCache::RemoteCovers` serialize on the same exclusive guard via `cover_cache_epoch` (with bounded mtime LRU trimming); a remote-cover clear advances `cover_cache_epoch` without advancing lyric or motion epochs. Motion-cover saves, clears, and limit changes serialize on the same exclusive guard: a clear advances the motion epoch before deletion, while a MotionCovers-only clear does not advance the lyric epoch; limit changes update the setting and trim under the guard. A save validates its captured motion epoch and trims using the current limit while holding the guard. AMLL cache reads, writes, sync-to-disk and bounded directory pruning run on the blocking pool, not an async executor worker. `ClearCache::Ttml` removes files in `online-lyrics/amll-ttml` and selected direct lyric entries whose format is TTML. `ClearCache::Lyrics` includes that directory and all direct files in `online-lyrics`. `ClearCache::Matches` removes direct lyric entries with a matched provider identity and AMLL `search-*.json` entries, while retaining unrelated ID-based TTML cache files. Usage reports selected TTML and matched/search bytes independently for their clear controls. `SharedState::with_unused_source` owns the load → preload lock order and current/pending source checks, keeping file deletion protected. Cache traversal does not access player slots or publication locks. Measure retained bytes after deletion while writers remain paused. All directory I/O runs outside the audio callback.

`cache::clear_offline` is used only during startup preparation, before runtime writers and playback exist. It shares the managed-directory boundary and removes only empty managed directories after deleting their direct files, processing nested directories before their parents.

## Desktop startup

`maintenance::stage` writes one bounded `pending-maintenance.json`. `AppRuntime::launch_prepared` acquires the profile lease before `maintenance::prepare` and starts services only after preparation succeeds. Validate a restore before staging and again before applying it. On a partial failure, propagate the error and keep the pending action for retry. Delete the pending action last.

For a directory change, validate the target at selection and again on startup. Claim external directories with an exclusive owner marker bound to the canonical profile path. Clean managed files in the old root. Keep the local cover directory under the profile. Persist only custom roots in `cache-location.json`. Return the runtime's ordinary profile-relative default path after reset so the settings view recognizes it on Windows.

`application::maintenance` owns offline audio/online settings restoration and
reset, database files plus SQLite sidecars, managed cache data and local cover
cleanup. The desktop owns its pending intent, preferences/history/window state
and cache-location/owner markers. Call offline maintenance only inside startup's
profile lease before services begin. Keep pending intents after any partial failure.

## Backup format

The portable v3 document contains `format`, `version`, `preferences`, `audio`, `online` and `search_history`. Accept version 3 only. Clear the machine-local wallpaper path on both export and restore. Cap the serialized document at 512 KiB. `PortableSettings` owns the audio allowlist, audio/online validation and merge onto the receiving machine's settings. Device ID, target sample rate, exclusive mode, accounts and media source credentials stay local.

`preferences.json` must deserialize the complete current preference shape.
The supported Preview.3 document is completed once during startup before
`JsonStore` opens it. The migration fills only fields introduced after
Preview.3, preserves existing values, and leaves no backup or compatibility
reader. Other missing fields reject the document, and `JsonStore` logs the error
and starts from `Preferences::default()`. Emit `track_sorts` even when empty so
the current shape remains round-trippable without missing-field defaults.

Reset removes desktop, audio and online settings on restart. Clear data requires two confirmations and also clears the profile databases, search history, window state, managed caches and local cover art. External music and unrelated files stay in place.

## Regression checks

- `maintenance_survives_service_restart_and_clears_only_profile_data` exercises cache-directory relocation, an exported backup, a retained account and a subsequent clear.
- `backup_reset_restore_preserves_machine_fields_and_retries_partial_writes` checks validation and interrupted restore. `unwritable_empty_directory_rejected_before_staging` exercises a real Windows ACL.
- `cache_clear_preserves_playback_preload_seek_and_replay` uses local provider-cache files and a real output device. The native settings collector checks totals against its on-disk fixture after cancel, category clear and clear all.
