//! File tag editing. Audio bytes are streamed; only bounded metadata is retained.
use lofty::{
    config::ParseOptions,
    file::{FileType, TaggedFile, TaggedFileExt},
    prelude::*,
    probe::Probe,
    tag::{ItemKey, Tag},
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

mod stream;
#[cfg(test)]
mod tests;

pub const MAX_COVER_BYTES: usize = 5 * 1024 * 1024;
const MAX_TAG_BYTES: usize = 16 * 1024 * 1024;
const MAX_FALLBACK_FILE_BYTES: u64 = 32 * 1024 * 1024;
pub const MAX_BATCH: usize = 200;

/// None preserves a field; Some("") explicitly clears it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fields {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub genre: String,
    pub year: String,
    pub track: String,
    pub disc: String,
    pub lyrics: String,
}

/// Stable identity shared by tag validation, container writes and editors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Field {
    Title,
    Artist,
    Album,
    AlbumArtist,
    Genre,
    Year,
    Track,
    Disc,
    Lyrics,
}
impl Field {
    pub const ALL: [Self; 9] = [
        Self::Title,
        Self::Artist,
        Self::Album,
        Self::AlbumArtist,
        Self::Genre,
        Self::Year,
        Self::Track,
        Self::Disc,
        Self::Lyrics,
    ];
    pub const fn index(self) -> usize {
        self as usize
    }
    pub fn number_limit(self) -> Option<u32> {
        match self {
            Self::Year | Self::Track => Some(9999),
            Self::Disc => Some(999),
            Self::Title
            | Self::Artist
            | Self::Album
            | Self::AlbumArtist
            | Self::Genre
            | Self::Lyrics => None,
        }
    }
    pub fn text_limit(self) -> usize {
        if self == Self::Lyrics {
            256 * 1024
        } else {
            4096
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Title => "标题",
            Self::Artist => "艺人",
            Self::Album => "专辑",
            Self::AlbumArtist => "专辑艺人",
            Self::Genre => "流派",
            Self::Year => "年份",
            Self::Track => "音轨",
            Self::Disc => "碟号",
            Self::Lyrics => "歌词",
        }
    }
    fn key(self) -> ItemKey {
        match self {
            Self::Title => ItemKey::TrackTitle,
            Self::Artist => ItemKey::TrackArtist,
            Self::Album => ItemKey::AlbumTitle,
            Self::AlbumArtist => ItemKey::AlbumArtist,
            Self::Genre => ItemKey::Genre,
            Self::Year => ItemKey::RecordingDate,
            Self::Track => ItemKey::TrackNumber,
            Self::Disc => ItemKey::DiscNumber,
            Self::Lyrics => ItemKey::Lyrics,
        }
    }
}

impl Fields {
    pub fn values(&self) -> [&str; 9] {
        [
            &self.title,
            &self.artist,
            &self.album,
            &self.album_artist,
            &self.genre,
            &self.year,
            &self.track,
            &self.disc,
            &self.lyrics,
        ]
    }
    pub fn from_values(values: [String; 9]) -> Self {
        let [
            title,
            artist,
            album,
            album_artist,
            genre,
            year,
            track,
            disc,
            lyrics,
        ] = values;
        Self {
            title,
            artist,
            album,
            album_artist,
            genre,
            year,
            track,
            disc,
            lyrics,
        }
    }
    fn from_tag(tag: &Tag) -> Self {
        Self::from_values(std::array::from_fn(|i| match Field::ALL[i] {
            Field::Year => tag.year().map(|v| v.to_string()).unwrap_or_default(),
            Field::Track => tag.track().map(|v| v.to_string()).unwrap_or_default(),
            Field::Disc => tag.disk().map(|v| v.to_string()).unwrap_or_default(),
            _ => tag
                .get_string(&Field::ALL[i].key())
                .unwrap_or_default()
                .to_owned(),
        }))
    }
}

#[derive(Clone, Debug, Default)]
pub enum CoverChange {
    #[default]
    Keep,
    Remove,
    Replace(Arc<[u8]>),
}

#[derive(Clone, Debug, Default)]
pub struct Patch {
    pub fields: [Option<String>; 9],
    pub cover: CoverChange,
}

impl Patch {
    pub fn is_empty(&self) -> bool {
        self.fields.iter().all(Option::is_none) && matches!(self.cover, CoverChange::Keep)
    }
    pub fn validate(&self) -> Result<(), String> {
        for (index, value) in self.fields.iter().enumerate() {
            let Some(value) = value else { continue };
            let field = Field::ALL[index];
            let max = field.text_limit();
            if value.len() > max || value.contains('\0') {
                return Err(format!(
                    "{} exceeds the text limit or contains NUL",
                    Field::ALL[index].label()
                ));
            }
            if let Some(maximum) = field.number_limit().filter(|_| !value.is_empty()) {
                let number = value
                    .parse::<u32>()
                    .map_err(|_| format!("{} must be an integer", Field::ALL[index].label()))?;
                if number == 0 || number > maximum {
                    return Err(format!(
                        "{} must be between 1 and {maximum}; leave empty to clear",
                        Field::ALL[index].label()
                    ));
                }
            }
        }
        if let CoverChange::Replace(bytes) = &self.cover {
            validate_cover(bytes)?;
        }
        Ok(())
    }
}

pub fn validate_cover(bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() || bytes.len() > MAX_COVER_BYTES {
        return Err("Cover must be a JPEG or PNG no larger than 5 MiB".into());
    }
    let picture = lofty::picture::Picture::from_reader(&mut io::Cursor::new(bytes))
        .map_err(|e| e.to_string())?;
    if !matches!(
        picture.mime_type(),
        Some(lofty::picture::MimeType::Jpeg | lofty::picture::MimeType::Png)
    ) {
        return Err("Cover must be JPEG or PNG".into());
    }
    // Parse dimensions before any decoded raster allocation.
    let reader = image::ImageReader::new(io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let (width, height) = reader
        .into_dimensions()
        .map_err(|e| format!("Invalid cover: {e}"))?;
    if width == 0
        || height == 0
        || width > 8192
        || height > 8192
        || u64::from(width) * u64::from(height) > 16_000_000
    {
        return Err("Cover exceeds 8192 pixels per edge or 16 megapixels".into());
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub size: u64,
    pub modified: SystemTime,
    identity: (u64, u64),
}
impl Version {
    pub fn read(path: &Path) -> Result<Self, String> {
        let metadata = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err("Only regular local files can be edited".into());
        }
        Ok(Self {
            size: metadata.len(),
            modified: metadata.modified().map_err(|e| e.to_string())?,
            identity: file_identity(path)?,
        })
    }
    pub fn verify(&self, path: &Path) -> Result<(), String> {
        if *self != Self::read(path)? {
            return Err("File changed; reopen the editor before saving".into());
        }
        Ok(())
    }
}

fn file_identity(path: &Path) -> Result<(u64, u64), String> {
    #[cfg(windows)]
    {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_FLAG_OPEN_REPARSE_POINT, GetFileInformationByHandle,
        };
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map_err(|e| e.to_string())?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: file owns the live handle; info is a writable API output.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error().to_string());
        }
        if info.dwFileAttributes & 0x400 != 0 || info.nNumberOfLinks > 1 {
            return Err("Linked files cannot be edited".into());
        }
        Ok((
            u64::from(info.dwVolumeSerialNumber),
            u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
        ))
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = fs::metadata(path).map_err(|e| e.to_string())?;
        if metadata.nlink() > 1 {
            return Err("Linked files cannot be edited".into());
        }
        Ok((metadata.dev(), metadata.ino()))
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = path;
        Ok((0, 0))
    }
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub media_id: String,
    pub path: PathBuf,
    pub version: Version,
    pub format: String,
    pub fields: Fields,
    pub cover: Option<Arc<[u8]>>,
}

pub fn read(media_id: String, path: PathBuf) -> Result<Snapshot, String> {
    let version = Version::read(&path)?;
    let tagged = read_tags(&path)?;
    check_writable(tagged.file_type(), version.size)?;
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag());
    let fields = tag.map(Fields::from_tag).unwrap_or_default();
    let cover = tag
        .and_then(|tag| tag.pictures().first())
        .map(|p| Arc::from(p.data()));
    version.verify(&path)?;
    Ok(Snapshot {
        media_id,
        path,
        version,
        format: format!("{:?}", tagged.file_type()),
        fields,
        cover,
    })
}

struct BudgetReader {
    file: File,
    remaining: usize,
}
impl Read for BudgetReader {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        if self.remaining == 0 {
            return Err(io::Error::other("Metadata exceeds 16 MiB read budget"));
        }
        let len = bytes.len().min(self.remaining);
        let read = self.file.read(&mut bytes[..len])?;
        self.remaining -= read;
        Ok(read)
    }
}
impl Seek for BudgetReader {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.file.seek(position)
    }
}
fn read_tags(path: &Path) -> Result<TaggedFile, String> {
    let reader = BudgetReader {
        file: File::open(path).map_err(|e| e.to_string())?,
        remaining: MAX_TAG_BYTES,
    };
    let mut tagged = Probe::new(reader)
        .guess_file_type()
        .map_err(|e| e.to_string())?
        .options(ParseOptions::new().read_properties(false))
        .read()
        .map_err(|e| format!("Read tags: {e}"))?;
    // APE exposes embedded artwork as binary tag items, unlike other Lofty
    // formats. Normalize it once so Keep/Remove/Replace share the same path.
    if let Some(tag) = tagged.tag_mut(lofty::tag::TagType::Ape) {
        let pictures: Vec<_> = tag
            .items()
            .filter_map(|item| {
                let ItemKey::Unknown(key) = item.key() else {
                    return None;
                };
                if !key.to_ascii_lowercase().starts_with("cover art (") {
                    return None;
                }
                let lofty::tag::ItemValue::Binary(bytes) = item.value() else {
                    return None;
                };
                Some(
                    lofty::picture::Picture::from_ape_bytes(key, bytes)
                        .map(|picture| (item.key().clone(), picture))
                        .map_err(|e| e.to_string()),
                )
            })
            .collect::<Result<_, _>>()?;
        for (key, picture) in pictures {
            tag.remove_key(&key);
            tag.push_picture(picture);
        }
    }
    Ok(tagged)
}

fn check_writable(kind: FileType, size: u64) -> Result<(), String> {
    if matches!(kind, FileType::Custom(_)) {
        return Err("This container does not support editing".into());
    }
    if !matches!(
        kind,
        FileType::Wav
            | FileType::Aiff
            | FileType::Flac
            | FileType::Mpeg
            | FileType::Aac
            | FileType::Ape
            | FileType::WavPack
            | FileType::Mpc
    ) && size > MAX_FALLBACK_FILE_BYTES
    {
        return Err("This container currently supports tag editing up to 32 MiB".into());
    }
    Ok(())
}

fn apply(tag: &mut Tag, patch: &Patch) -> Result<(), String> {
    for (index, value) in patch.fields.iter().enumerate() {
        let Some(value) = value else { continue };
        tag.remove_key(&Field::ALL[index].key());
        // Avoid aliases reintroducing a cleared value during subsequent reads.
        if Field::ALL[index] == Field::Year {
            tag.remove_key(&ItemKey::Year);
        }
        if Field::ALL[index] == Field::Lyrics {
            for alias in [
                "LYRICS",
                "UNSYNCEDLYRICS",
                "UNSYNCED LYRICS",
                "UNSYNCHRONISEDLYRICS",
                "UNSYNCHRONIZEDLYRICS",
                "SYNCEDLYRICS",
            ] {
                tag.remove_key(&ItemKey::Unknown(alias.into()));
            }
        }
        if !value.is_empty() {
            // Lofty's accessors choose the format-specific numeric key (APE
            // uses Year; ID3/MP4/Vorbis use their recording-date equivalent).
            match Field::ALL[index] {
                Field::Year => tag.set_year(value.parse().map_err(|_| "Invalid year")?),
                Field::Track => tag.set_track(value.parse().map_err(|_| "Invalid track")?),
                Field::Disc => tag.set_disk(value.parse().map_err(|_| "Invalid disc")?),
                _ => {
                    tag.insert_text(Field::ALL[index].key().clone(), value.clone());
                }
            }
        }
    }
    match &patch.cover {
        CoverChange::Keep => {}
        CoverChange::Remove | CoverChange::Replace(_) => {
            while !tag.pictures().is_empty() {
                tag.remove_picture(0);
            }
            if let CoverChange::Replace(bytes) = &patch.cover {
                let mut picture =
                    lofty::picture::Picture::from_reader(&mut io::Cursor::new(bytes.as_ref()))
                        .map_err(|e| e.to_string())?;
                picture.set_pic_type(lofty::picture::PictureType::CoverFront);
                tag.push_picture(picture);
            }
        }
    }
    Ok(())
}

/// An owned sibling temporary. Drop cleans failed/cancelled writes only.
pub(crate) struct Prepared {
    path: PathBuf,
    // On Windows keep ancestor directories in place until atomic replacement.
    _directories: Vec<File>,
    pub original: Snapshot,
    pub updated: Snapshot,
}
impl Drop for Prepared {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub(crate) fn prepare(
    original: Snapshot,
    patch: &Patch,
    check: impl Fn() -> Result<(), String>,
) -> Result<Prepared, String> {
    patch.validate()?;
    original.version.verify(&original.path)?;
    if fs::metadata(&original.path)
        .map_err(|e| e.to_string())?
        .permissions()
        .readonly()
    {
        return Err("File is read-only".into());
    }
    let mut tagged = read_tags(&original.path)?;
    check_writable(tagged.file_type(), original.version.size)?;
    let kind = tagged.file_type();
    let primary = kind.primary_tag_type();
    if tagged.tag(primary).is_none() {
        // A new primary tag must not hide kept values from an older tag (for
        // example an MP3 containing only ID3v1 before this edit).
        let mut tag = Tag::new(primary);
        let seed = Patch {
            fields: std::array::from_fn(|i| Some(original.fields.values()[i].to_owned())),
            cover: original
                .cover
                .as_ref()
                .map_or(CoverChange::Keep, |b| CoverChange::Replace(b.clone())),
        };
        apply(&mut tag, &seed)?;
        tagged.insert_tag(tag);
    }
    let tag_types: Vec<_> = tagged.tags().iter().map(Tag::tag_type).collect();
    for tag_type in tag_types {
        if let Some(tag) = tagged.tag_mut(tag_type) {
            apply(tag, patch)?;
        }
    }
    let parent = original
        .path
        .parent()
        .ok_or("File has no parent directory")?;
    let directories = pin_directories(parent)?;
    let path = parent.join(format!(".sumi-tags-{:016x}.tmp", rand::random::<u64>()));
    let mut output = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| format!("Create tag temporary: {e}"))?;
    let mut prepared = Prepared {
        path,
        _directories: directories,
        updated: original.clone(),
        original,
    };
    check()?;
    let mut input = File::open(&prepared.original.path).map_err(|e| e.to_string())?;
    stream::write(&mut input, &mut output, &tagged, &check)?;
    output
        .flush()
        .and_then(|_| output.sync_all())
        .map_err(|e| format!("Flush edited file: {e}"))?;
    drop(output);
    let actual = read(prepared.original.media_id.clone(), prepared.path.clone())?;
    for (i, wanted) in patch.fields.iter().enumerate() {
        if let Some(wanted) = wanted {
            let actual = actual.fields.values()[i];
            let equal = if Field::ALL[i].number_limit().is_some() && !wanted.is_empty() {
                wanted.parse::<u32>().ok() == actual.parse::<u32>().ok()
            } else {
                wanted == actual
            };
            if !equal {
                return Err(format!(
                    "Container could not preserve {}",
                    Field::ALL[i].label()
                ));
            }
        } else if actual.fields.values()[i] != prepared.original.fields.values()[i] {
            return Err(format!(
                "Container changed an untouched field: {}",
                Field::ALL[i].label()
            ));
        }
    }
    match &patch.cover {
        CoverChange::Keep if actual.cover != prepared.original.cover => {
            return Err("Container changed untouched artwork".into());
        }
        CoverChange::Remove if actual.cover.is_some() => {
            return Err("Container did not remove artwork".into());
        }
        CoverChange::Replace(bytes) if actual.cover.as_deref() != Some(bytes.as_ref()) => {
            return Err("Container did not preserve replacement artwork".into());
        }
        _ => {}
    }
    prepared.updated = actual;
    prepared.original.version.verify(&prepared.original.path)?;
    check()?;
    Ok(prepared)
}

fn pin_directories(parent: &Path) -> Result<Vec<File>, String> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        parent
            .ancestors()
            .map(|path| {
                let directory = OpenOptions::new()
                    .access_mode(FILE_READ_ATTRIBUTES)
                    .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                    .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                    .open(path)
                    .map_err(|e| format!("Lock parent directory: {e}"))?;
                if directory
                    .metadata()
                    .map_err(|e| e.to_string())?
                    .file_attributes()
                    & 0x400
                    != 0
                {
                    return Err("Linked directories cannot be edited".into());
                }
                Ok(directory)
            })
            .collect()
    }
    #[cfg(not(windows))]
    {
        let _ = parent;
        Ok(Vec::new())
    }
}

impl Prepared {
    /// Check actual OS delete-sharing after asynchronous decoder retirement.
    /// This bounded wait runs off the control lane and outside the DB lock.
    pub(crate) fn wait_replaceable(
        &self,
        check: impl Fn() -> Result<(), String>,
    ) -> Result<(), String> {
        #[cfg(windows)]
        {
            use std::{
                os::windows::fs::OpenOptionsExt,
                time::{Duration, Instant},
            };
            use windows_sys::Win32::Storage::FileSystem::{
                DELETE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
            };
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                check()?;
                let probe = |path: &Path| {
                    OpenOptions::new()
                        .access_mode(DELETE)
                        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
                        .open(path)
                };
                // Antivirus/indexers may briefly hold either file after the
                // prepared sibling is flushed. Both participate in ReplaceFile.
                match probe(&self.original.path).and_then(|_| probe(&self.path)) {
                    Ok(_) => return Ok(()),
                    Err(error) if error.raw_os_error() == Some(32) && Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(20))
                    }
                    Err(error) => {
                        return Err(format!("File is unavailable for replacement: {error}"));
                    }
                }
            }
        }
        #[cfg(not(windows))]
        check()
    }
    pub(crate) fn replace(&self) -> Result<(), String> {
        self.original.version.verify(&self.original.path)?;
        fs::set_permissions(
            &self.path,
            fs::metadata(&self.original.path)
                .map_err(|e| e.to_string())?
                .permissions(),
        )
        .map_err(|e| e.to_string())?;
        crate::atomic_file::replace(&self.path, &self.original.path)
            .map_err(|e| format!("Replace file (it may be in use): {e}"))?;
        Ok(())
    }
    #[cfg(test)]
    fn commit(self) -> Result<Snapshot, String> {
        self.replace()?;
        read(self.original.media_id.clone(), self.original.path.clone())
    }
}
