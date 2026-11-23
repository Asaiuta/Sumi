const originalInvoke = ipcRenderer.invoke.bind(ipcRenderer);
window.electron.process = {
  platform: "win32",
  versions: { electron: "38.0.0", chrome: "132.0.0.0", node: "22.0.0", v8: "13.2.0" },
};
const probeSignedIn = probeAccount === "signed-in";
const probeOrigin = location.origin;
const probeAsset = (name) => `${probeOrigin}/__visual_probe/covers/${name}`;
const coverNames = ["night-journal.svg", "coastal-signal.svg", "after-rain.svg", "autumn-letter.svg"];
const artists = [
  { id: 1, name: "林雨声", avatar: probeAsset("avatar.svg") },
  { id: 2, name: "蒋长风", avatar: probeAsset("coastal-signal.svg") },
  { id: 3, name: "许南星", avatar: probeAsset("autumn-letter.svg") },
];
const albums = [
  { id: 801, name: "夜行手记", artist: artists[0], cover: probeAsset(coverNames[0]) },
  { id: 802, name: "潮汐之间", artist: artists[1], cover: probeAsset(coverNames[1]) },
  { id: 803, name: "晴天以后", artist: artists[0], cover: probeAsset(coverNames[2]) },
  { id: 804, name: "秋日信笺", artist: artists[2], cover: probeAsset(coverNames[3]) },
];
const songRows = [
  [101, "晚风吹过旧唱片", 0, 228000],
  [102, "凌晨两点的路灯", 0, 213000],
  [103, "回家后再说", 0, 196000],
  [104, "潮汐之间", 1, 241000],
  [105, "把海留在窗边", 1, 207000],
  [106, "晴天以后", 2, 224000],
  [107, "晒过的白衬衫", 2, 201000],
  [108, "秋日信笺", 3, 236000],
  [109, "街角的旧书店", 3, 219000],
];
const rawSongs = songRows.map(([id, name, albumIndex, duration], index) => {
  const album = albums[albumIndex];
  const artist = album.artist;
  return {
    id,
    name,
    dt: duration,
    ar: [{ id: artist.id, name: artist.name }],
    al: { id: album.id, name: album.name, picUrl: album.cover },
    h: { br: 320000, sr: 44100, size: 8400000 + index * 72000, fid: id, vd: 0 },
    fee: 0,
    cd: "1",
    no: index + 1,
  };
});
const bySongId = new Map(rawSongs.map((song) => [String(song.id), song]));
const toLocalTrack = (song, index) => ({
  id: String(song.id),
  source: "local",
  path: `D:\\AudioPlayer Fixture\\${song.al.name}\\${String(index + 1).padStart(2, "0")} - ${song.name}.flac`,
  title: song.name,
  artists: song.ar.map((artist) => ({ id: String(artist.id), name: artist.name })),
  album: {
    id: String(song.al.id),
    name: song.al.name,
    cover: song.al.picUrl,
    artist: song.ar.map((artist) => artist.name).join(" / "),
    trackCount: 2,
    year: 2025,
  },
  duration: song.dt,
  cover: song.al.picUrl,
  coverOriginal: song.al.picUrl,
  fileSize: song.h.size,
  mtime: Date.now() - index * 86400000,
  ctime: Date.now() - 120 * 86400000,
  quality: { sampleRate: 44100, channels: 2, bitsPerSample: 16, bitRate: 320000, codec: "FLAC" },
  favorite: index < 4,
});
const localTracks = rawSongs.map(toLocalTrack);
const historyEntries = [
  { track: localTracks[0], playedAt: Date.now() - 300000 },
  { track: localTracks[4], playedAt: Date.now() - 1800000 },
  { track: localTracks[7], playedAt: Date.now() - 7200000 },
  { track: localTracks[2], playedAt: Date.now() - 86400000 },
];
const userPlaylists = [
  {
    id: 77,
    name: "我喜欢的音乐",
    coverImgUrl: albums[0].cover,
    description: "最近反复播放的几首歌。",
    trackCount: 5,
    creator: fixtureProfile,
  },
  {
    id: 78,
    name: "城市慢行",
    coverImgUrl: albums[1].cover,
    description: "适合夜间步行的一组旋律。",
    trackCount: 4,
    creator: fixtureProfile,
  },
  {
    id: 79,
    name: "周末留白",
    coverImgUrl: albums[3].cover,
    description: "留给周末下午的轻音乐。",
    trackCount: 3,
    creator: fixtureProfile,
  },
];
const downloadTasks = [
  {
    taskId: "visual-download-active",
    status: "downloading",
    track: localTracks[0],
    qualityLevel: "lossless",
    received: 5242880,
    total: 8400000,
    createdAt: Date.now() - 84000,
  },
  {
    taskId: "visual-download-done",
    status: "done",
    track: localTracks[3],
    qualityLevel: "hq",
    received: 7200000,
    total: 7200000,
    filePath: localTracks[3].path,
    createdAt: Date.now() - 172800000,
    finishedAt: Date.now() - 171000000,
  },
];
const playlistSongs = (playlistId) => {
  const offset = playlistId === "78" ? 3 : playlistId === "79" ? 6 : 0;
  return [0, 1, 2, 3, 4].map((index) => rawSongs[(offset + index) % rawSongs.length]);
};
const rawArtists = artists.map((artist) => ({
  id: artist.id,
  name: artist.name,
  picUrl: artist.avatar,
  img1v1Url: artist.avatar,
  albumSize: 2,
}));
const rawAlbums = albums.map((album, index) => ({
  id: album.id,
  name: album.name,
  picUrl: album.cover,
  artists: [{ id: album.artist.id, name: album.artist.name }],
  size: index % 2 === 0 ? 3 : 2,
  publishTime: new Date(2025, 8 - index, 12).getTime(),
}));
const fixtureServer = {
  id: "visual-fixture",
  name: "Local Music Fixture",
  type: "navidrome",
  url: "http://fixture.invalid",
  username: "fixture",
  hasPassword: true,
  revision: 1,
  mediaRevision: 1,
  lastConnected: Date.now(),
};
const streamingSongs = localTracks.slice(0, 7).map((track) => ({
  ...track,
  id: `${fixtureServer.id}:${track.id}`,
  source: "streaming",
  serverId: fixtureServer.id,
  originalId: track.id,
  serverRevision: fixtureServer.mediaRevision,
  favorite: Number(track.id) < 105,
}));
const streamingAlbums = albums.map((album) => ({
  id: `${fixtureServer.id}:${album.id}`,
  serverId: fixtureServer.id,
  name: album.name,
  cover: album.cover,
  artist: album.artist.name,
  trackCount: rawSongs.filter((song) => String(song.al.id) === String(album.id)).length,
}));
const streamingArtists = artists.map((artist) => ({
  id: `${fixtureServer.id}:${artist.id}`,
  serverId: fixtureServer.id,
  name: artist.name,
  avatar: artist.avatar,
  albumCount: albums.filter((album) => album.artist.id === artist.id).length,
}));
const streamingPlaylists = userPlaylists.map((playlist) => ({
  id: `${fixtureServer.id}:${playlist.id}`,
  serverId: fixtureServer.id,
  name: playlist.name,
  cover: playlist.coverImgUrl,
  description: playlist.description,
  trackCount: playlist.trackCount,
  owner: fixtureProfile.nickname,
}));

fixtureProfile.avatarUrl = probeAsset("avatar.svg");
fixtureProfile.signature = "顺着歌单慢慢听";
fixtureConfig.system = { ...fixtureConfig.system, onboardingCompleted: true, agreedAgreementVersion: 3 };
fixtureConfig.appearance = { ...fixtureConfig.appearance, theme: "light", reducedMotion: true };

window.fixtureEmit = (channel, data) => {
  for (const listener of fixtureListeners.get(channel) || []) listener(null, data);
};
window.fixtureDataManifest = {
  id: "splayer-visual-fixture-v1",
  source: "local deterministic fixtures",
  account: probeAccount,
  tracks: rawSongs.length,
  artists: artists.length,
  albums: albums.length,
  playlists: userPlaylists.length,
};
window.fixturePendingCount = 0;
window.fixtureLastSettledAt = performance.now();

const seedFixtureStorage = () => new Promise((resolve, reject) => {
  const stores = ["history", "library", "data-cache", "user-cache", "localforage", "local-forage-detect-blob-support"];
  const open = (version) => {
    const request = version ? indexedDB.open("splayer", version) : indexedDB.open("splayer");
    request.onupgradeneeded = () => {
      for (const name of stores) {
        if (!request.result.objectStoreNames.contains(name)) request.result.createObjectStore(name);
      }
    };
    request.onerror = () => reject(request.error);
    request.onsuccess = () => {
      const database = request.result;
      const missing = stores.some((name) => !database.objectStoreNames.contains(name));
      if (missing) {
        const nextVersion = database.version + 1;
        database.close();
        open(nextVersion);
        return;
      }
      const transaction = database.transaction(["history", "library", "data-cache", "user-cache"], "readwrite");
    const put = (store, key, value) => transaction.objectStore(store).put(value, key);
    const today = new Date(Date.now() - 6 * 60 * 60 * 1000).toDateString();
    put("history", "entries", historyEntries);
    put("library", "tracks", localTracks);
    put("library", "liked-ids", localTracks.slice(0, 4).map((track) => track.id));
    put("data-cache", `daily-recommend-archive:${fixtureProfile.userId}`, [
      { date: today, tracks: rawSongs.slice(0, 6).map((song, index) => toLocalTrack(song, index)) },
    ]);
    put("user-cache", "liked-song-ids", {
      userId: fixtureProfile.userId,
      ids: localTracks.slice(0, 5).map((track) => track.id),
      cachedAt: Date.now(),
    });
    put("user-cache", "playlists", {
      userId: fixtureProfile.userId,
      playlists: userPlaylists,
      cachedAt: Date.now(),
    });
    put("user-cache", "liked-playlist", {
      playlistId: "77",
      tracks: localTracks.slice(0, 5),
      trackIds: localTracks.slice(0, 5).map((track) => track.id),
      cachedAt: Date.now(),
    });
    put("user-cache", "cloud-tracks", {
      userId: fixtureProfile.userId,
      tracks: localTracks.slice(4, 7).map((track) => ({ ...track, cloud: true })),
      count: 3,
      size: 24100000,
      maxSize: 1073741824,
      cachedAt: Date.now(),
    });
      transaction.oncomplete = () => {
        database.close();
        resolve();
      };
      transaction.onerror = () => reject(transaction.error);
      transaction.onabort = () => reject(transaction.error);
    };
  };
  open();
});

window.fixtureSeedReady = seedFixtureStorage().catch((error) => {
  window.fixtureErrors.push(`fixture storage seed failed: ${error}`);
  throw error;
});

const response = (body) => ({ ok: true, status: 200, body });
const playlistBody = (id, name, tracks) => {
  const cover = id === "78" ? albums[1].cover : id === "79" ? albums[3].cover : albums[0].cover;
  return {
    code: 200,
    playlist: {
      id: Number(id),
      name,
      description: `${name} · 本地视觉夹具歌单`,
      coverImgUrl: cover,
      trackCount: tracks.length,
      creator: fixtureProfile,
      tracks,
      trackIds: tracks.map((song) => ({ id: song.id })),
    },
  };
};

const neteaseFixture = (name, params = {}) => {
  if (name === "login_status") {
    return {
      code: 200,
      data: {
        account: probeSignedIn ? { id: fixtureProfile.userId } : { anonimous: true },
        profile: probeSignedIn ? fixtureProfile : null,
      },
    };
  }
  if (name === "login_qr_key") return { code: 200, data: { unikey: "local-visual-probe-key" } };
  if (name === "login_qr_check") return { code: 801 };
  if (name === "recommend_songs") return { code: 200, data: { dailySongs: rawSongs.slice(0, 6) } };
  if (name === "recommend_resource") {
    return {
      code: 200,
      recommend: [albums[0], albums[1], albums[2]].map((album, index) => ({
        id: 900 + index,
        name: [`夜晚散步清单`, `沿海公路`, `开窗的早晨`][index],
        picUrl: album.cover,
        copywriter: "为你挑选",
        trackCount: 18 + index * 3,
      })),
    };
  }
  if (name === "personalized") {
    return {
      code: 200,
      result: [albums[2], albums[3], albums[0]].map((album, index) => ({
        id: 910 + index,
        name: [`晴日轻听`, `写给秋天`, `回家路上`][index],
        picUrl: album.cover,
        copywriter: "每日推荐",
        trackCount: 14 + index,
      })),
    };
  }
  if (name === "playlist_detail") {
    const id = String(params.id ?? 77);
    const item = userPlaylists.find((playlist) => String(playlist.id) === id);
    const fallback = [`夜色雷达`, `会员推荐`, `时光收藏`][Number(id) % 3];
    const tracks = playlistSongs(id);
    return playlistBody(id, item?.name ?? fallback, tracks);
  }
  if (name === "top_artists") return { code: 200, artists: rawArtists };
  if (name === "album_new") return { code: 200, albums: rawAlbums };
  if (name === "artists") {
    const artist = rawArtists.find((entry) => String(entry.id) === String(params.id)) ?? rawArtists[0];
    const hotSongs = rawSongs.filter((song) => song.ar[0].id === artist.id);
    return { code: 200, artist, hotSongs };
  }
  if (name === "artist_album") {
    const artist = rawArtists.find((entry) => String(entry.id) === String(params.id)) ?? rawArtists[0];
    return { code: 200, hotAlbums: rawAlbums.filter((album) => album.artists[0].id === artist.id) };
  }
  if (name === "artist_songs") {
    const artist = rawArtists.find((entry) => String(entry.id) === String(params.id)) ?? rawArtists[0];
    return { code: 200, songs: rawSongs.filter((song) => song.ar[0].id === artist.id), more: false };
  }
  if (name === "album") {
    const album = rawAlbums.find((entry) => String(entry.id) === String(params.id)) ?? rawAlbums[0];
    return {
      code: 200,
      album: { ...album, description: `${album.name} 的试听与曲目详情。` },
      songs: rawSongs.filter((song) => String(song.al.id) === String(album.id)),
    };
  }
  if (name === "song_detail") {
    const ids = String(params.ids ?? "").split(",");
    return { code: 200, songs: ids.map((id) => bySongId.get(id)).filter(Boolean) };
  }
  if (name === "user_playlist") return { code: 200, playlist: userPlaylists, more: false };
  if (name === "likelist") return { code: 200, ids: localTracks.slice(0, 5).map((track) => Number(track.id)) };
  if (name === "user_subcount") {
    return { code: 200, createdPlaylistCount: 2, subPlaylistCount: 1, artistCount: artists.length };
  }
  if (name === "album_sublist") return { code: 200, data: rawAlbums.slice(0, 3), hasMore: false };
  if (name === "artist_sublist") return { code: 200, data: rawArtists.slice(0, 2), hasMore: false };
  if (name === "user_level") return { code: 200, data: { level: 12 } };
  if (name === "user_cloud") {
    const cloudSongs = rawSongs.slice(4, 7);
    return {
      code: 200,
      data: cloudSongs.map((song) => ({ songId: song.id, fileName: `${song.name}.flac`, fileSize: 8200000, simpleSong: song })),
      count: cloudSongs.length,
      size: 24100000,
      maxSize: 1073741824,
      hasMore: false,
    };
  }
  if (name === "cloudsearch" || name === "search") {
    const keyword = String(params.keywords ?? params.keyword ?? "").toLowerCase();
    const songs = rawSongs.filter((song) => `${song.name}${song.ar[0].name}${song.al.name}`.toLowerCase().includes(keyword));
    return { code: 200, result: { songs, songCount: songs.length, hasMore: false } };
  }
  if (name === "search_suggest" || name === "search_default") {
    return { code: 200, result: { allMatch: rawSongs.slice(0, 4).map((song) => ({ keyword: song.name, type: 1 })) } };
  }
  if (name === "comment_new") return { code: 200, data: [], total: 0, more: false };
  if (name === "personal_fm") return { code: 200, data: rawSongs.slice(2, 7) };
  if (name === "playmode_intelligence") return { code: 200, data: rawSongs.slice(1, 5).map((songInfo) => ({ songInfo })) };
  return { code: 200, data: [], ids: [], playlist: [], artists: [], albums: [], recommend: [], result: [] };
};

const libraryFixture = (channel, args) => {
  if (channel === "library:getTracks") return { success: true, data: localTracks };
  if (channel === "library:getScanDirs") return { success: true, data: ["D:\\AudioPlayer Fixture"] };
  if (channel === "library:getTrackCount") return { success: true, data: localTracks.length };
  if (channel === "library:getRandomTrack") return { success: true, data: localTracks[0] };
  if (channel === "library:getRandomTracks") return { success: true, data: localTracks.slice(0, Number(args[0] ?? 50)) };
  if (channel === "library:getArtists") {
    return {
      success: true,
      data: artists.map((artist) => ({ name: artist.name, trackCount: localTracks.filter((track) => track.artists[0].name === artist.name).length, cover: artist.avatar })),
    };
  }
  if (channel === "library:getAlbums") {
    return {
      success: true,
      data: albums.map((album) => ({ name: album.name, artist: album.artist.name, cover: album.cover, trackCount: localTracks.filter((track) => track.album.name === album.name).length })),
    };
  }
  if (channel === "library:getArtistTracks") {
    return { success: true, data: localTracks.filter((track) => track.artists[0].name === args[0]) };
  }
  if (channel === "library:getAlbumTracks") {
    return { success: true, data: localTracks.filter((track) => track.album.name === args[0]) };
  }
  if (channel === "library:getTracksByIds") {
    const ids = new Set((args[0] ?? []).map(String));
    return { success: true, data: localTracks.filter((track) => ids.has(track.id)) };
  }
  if (channel === "library:searchTracks") {
    const query = String(args[0] ?? "").toLowerCase();
    return { success: true, data: localTracks.filter((track) => `${track.title}${track.artists[0].name}${track.album.name}`.toLowerCase().includes(query)) };
  }
  if (channel === "library:prefetchArtistAvatars") {
    return { success: true, data: Object.fromEntries(artists.map((artist) => [artist.name.trim().toLowerCase(), artist.avatar])) };
  }
  if (channel === "library:fetchArtistAvatar") {
    return { success: true, data: artists.find((artist) => artist.name === args[0])?.avatar };
  }
  if (channel === "library:isScanning") return { success: true, data: false };
  if (channel === "library:scan") return { success: false, error: "fixture scan is disabled" };
  if (channel === "library:addScanDir") return { success: false, error: "fixture directory is read-only" };
  if (channel.startsWith("library:")) return { success: true, data: null };
};

const statsFixture = (channel, args) => {
  if (channel === "stats:getStatsSummary") {
    return { weekListenedMs: 48600000, lastWeekListenedMs: 42100000, totalListenedMs: 720000000, weekFavoriteAdds: 3, streakDays: 6 };
  }
  if (channel === "stats:getTopTracks") {
    return localTracks.slice(0, Number(args[0] ?? 10)).map((track, index) => ({ track, playCount: 12 - index }));
  }
  if (channel === "stats:getRecentTracks") return historyEntries.map((entry) => entry.track).slice(0, Number(args[0] ?? 10));
  if (channel === "stats:getLibraryStats") {
    return { trackCount: localTracks.length, albumCount: albums.length, artistCount: artists.length, totalDurationMs: localTracks.reduce((sum, track) => sum + track.duration, 0), totalFileSize: localTracks.reduce((sum, track) => sum + track.fileSize, 0), codecs: [{ codec: "FLAC", count: localTracks.length }] };
  }
  if (channel === "stats:getPlayHistoryDaily") {
    return Array.from({ length: 14 }, (_, index) => ({ day: new Date(Date.now() - (13 - index) * 86400000).toISOString().slice(0, 10), playCount: index % 4 + 1 }));
  }
  if (channel === "stats:getPlayHistoryHourly") return Array.from({ length: 24 }, (_, hour) => ({ hour, playCount: hour % 5 }));
  if (channel === "stats:getTopAlbums") return albums.slice(0, Number(args[0] ?? 10)).map((album, index) => ({ track: localTracks.find((track) => track.album.name === album.name), playCount: 20 - index }));
  if (channel === "stats:getTopArtists") return artists.slice(0, Number(args[0] ?? 10)).map((artist, index) => ({ artist, track: localTracks.find((track) => track.artists[0].name === artist.name), playCount: 18 - index }));
};

const streamingFixture = (channel, args) => {
  if (channel === "streaming:loadServers") return { servers: [fixtureServer], activeServerId: fixtureServer.id };
  if (channel === "streaming:connect") return { ok: true, server: fixtureServer };
  if (channel === "streaming:setActiveServer") return undefined;
  if (channel === "streaming:sync") return false;
  if (channel === "streaming:getSnapshot") {
    return { songs: streamingSongs, albums: streamingAlbums, artists: streamingArtists, playlists: streamingPlaylists };
  }
  if (channel === "streaming:getAlbumSongs") {
    return streamingSongs.filter((track) => track.album?.id === args[1] || track.album?.name === albums[0].name);
  }
  if (channel === "streaming:getArtistSongs") {
    return streamingSongs.filter((track) => track.artists[0]?.id === args[1] || track.artists[0]?.name === artists[0].name);
  }
  if (channel === "streaming:getArtistAlbums") return streamingAlbums.filter((album) => album.artist === artists[0].name);
  if (channel === "streaming:getPlaylistSongs") return streamingSongs.slice(0, 5);
  if (channel === "streaming:getFavorite") return true;
  if (channel === "streaming:setFavorite") return Boolean(args[2]);
  if (channel === "streaming:search") {
    const query = String(args[1] ?? "").toLowerCase();
    return {
      songs: streamingSongs.filter((track) => `${track.title}${track.artists[0].name}`.toLowerCase().includes(query)),
      albums: streamingAlbums.filter((album) => album.name.toLowerCase().includes(query)),
      artists: streamingArtists.filter((artist) => artist.name.toLowerCase().includes(query)),
    };
  }
  if (channel.startsWith("streaming:")) return undefined;
};

const fixtureLyrics = [
  { words: [{ word: "晚风", startTime: 0, endTime: 900 }, { word: "穿过", startTime: 900, endTime: 1800 }, { word: "旧唱片", startTime: 1800, endTime: 3300 }], translatedLyric: "The night wind crosses an old record", romanLyric: "", startTime: 0, endTime: 3500, isBG: false, isDuet: false },
  { words: [{ word: "路灯", startTime: 3600, endTime: 4700 }, { word: "把影子", startTime: 4700, endTime: 5800 }, { word: "拉长", startTime: 5800, endTime: 7200 }], translatedLyric: "Streetlights lengthen every shadow", romanLyric: "", startTime: 3600, endTime: 7400, isBG: false, isDuet: false },
  { words: [{ word: "如果", startTime: 7500, endTime: 8400 }, { word: "明天", startTime: 8400, endTime: 9300 }, { word: "还下雨", startTime: 9300, endTime: 10800 }], translatedLyric: "If it rains again tomorrow", romanLyric: "", startTime: 7500, endTime: 11000, isBG: false, isDuet: false },
];

window.fixtureNowPlayingSnapshot = () => ({
  track: window.__visualProbeFixtureState === "playback" ? localTracks[0] : null,
  lyric: window.__visualProbeFixtureState === "playback" ? fixtureLyrics : [],
  source: window.__visualProbeFixtureState === "playback" ? { source: "online", format: "yrc", platform: "netease", wordTimed: true } : null,
  position: window.__visualProbeFixtureState === "playback" ? 4300 : 0,
  playing: false,
  state: window.__visualProbeFixtureState === "playback" ? "paused" : "idle",
  speed: 1,
  lyricOffsetMs: 0,
  sendTimestamp: Date.now(),
});

const invokeFixture = async (channel, args) => {
  if (channel === "apis:call" && args[0] === "netease") return response(neteaseFixture(args[1], args[2] ?? {}));
  if (channel === "config:get" && args[0] === "dynamicIsland") {
    return {
      scale: 1,
      fontWeight: 500,
      fontFamily: "",
      wordByWord: true,
      transition: "smooth",
      playedColor: "rgba(255, 255, 255, 1)",
      unplayedColor: "rgba(255, 255, 255, 0.5)",
      backgroundColor: "rgba(0, 0, 0, 1)",
      alwaysOnTop: true,
      snapCentered: true,
      notchFusion: false,
      nonOcclusive: false,
      doubleLine: true,
      showTranslation: true,
      useCSSDrag: false,
    };
  }
  if (channel === "dynamicIsland:getMode") return "snapped";
  if (channel === "config:get" && args[0] === "desktopLyric") {
    return {
      fontSize: 24,
      fontWeight: 600,
      fontFamily: "",
      showTranslation: true,
      doubleLine: true,
      align: "center",
      wordByWord: true,
      playedColor: "#ffffff",
      unplayedColor: "#7d7d7d",
      strokeColor: "rgba(0, 0, 0, 0.5)",
      backgroundMask: false,
      backgroundMaskColor: "rgba(0, 0, 0, 0.3)",
      alwaysShowSongInfo: false,
      limitBounds: false,
      animation: false,
      alwaysOnTop: true,
      locked: false,
      useCSSDrag: false,
    };
  }
  if (channel === "config:get" && args[0] === "taskbarLyric") {
    return {
      position: "auto",
      autoMaxWidth: true,
      autoAdjustOccupiedSpace: false,
      maxWidth: 400,
      leftMargin: 0,
      rightMargin: 0,
      colorMode: "taskbar",
      showBackground: false,
      doubleLine: true,
      showTranslation: true,
      showCover: true,
      wordByWord: true,
      fontSize: 14,
      fontWeight: 400,
      fontFamily: "",
    };
  }
  if (channel.startsWith("library:")) return libraryFixture(channel, args);
  if (channel.startsWith("stats:")) return statsFixture(channel, args);
  if (channel.startsWith("download:")) {
    if (channel === "download:list") return downloadTasks;
    if (channel === "download:lookup") return null;
    if (channel === "download:getDir") return "D:\\AudioPlayer Fixture\\Downloads";
    return undefined;
  }
  if (channel.startsWith("streaming:")) return streamingFixture(channel, args);
  if (channel === "nowPlaying:requestSnapshot") return window.fixtureNowPlayingSnapshot();
  return originalInvoke(channel, ...args);
};

ipcRenderer.invoke = async (channel, ...args) => {
  window.fixturePendingCount += 1;
  try {
    window.fixtureCalls.push({ channel, args });
    return await invokeFixture(channel, args);
  } finally {
    window.fixturePendingCount -= 1;
    window.fixtureLastSettledAt = performance.now();
  }
};
