//! Reading archive formats: building an [`Index`] and opening one entry's bytes. Everything
//! here is blocking and runs on `spawn_blocking`; every read checks the cancellation token.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use super::index::{Index, Locator, RawEntry, RawKind};
use crate::{ArchiveFormat, VfsError};

/// Wraps a reader: counts bytes into `count` and fails once `cancel` fires, so a long
/// decompression stops within one buffer of the cancel.
pub(crate) struct Watched<R> {
    pub inner: R,
    pub count: Option<Arc<AtomicU64>>,
    pub cancel: CancellationToken,
}

impl<R: Read> Read for Watched<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.is_cancelled() {
            return Err(io::Error::other(Cancelled));
        }
        let n = self.inner.read(buf)?;
        if let Some(c) = &self.count {
            c.fetch_add(n as u64, Ordering::Relaxed);
        }
        Ok(n)
    }
}

impl<R: Seek> Seek for Watched<R> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }
}

#[derive(Debug)]
struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("cancelled")
    }
}

impl std::error::Error for Cancelled {}

pub(crate) fn map_io(e: io::Error, cancel: &CancellationToken) -> VfsError {
    if cancel.is_cancelled() {
        return VfsError::Cancelled;
    }
    match e.kind() {
        io::ErrorKind::NotFound => VfsError::NotFound,
        io::ErrorKind::PermissionDenied => VfsError::PermissionDenied { hint: None },
        _ => VfsError::Other(format!("can't read the archive: {e}").into()),
    }
}

fn map_zip(e: zip::result::ZipError, cancel: &CancellationToken) -> VfsError {
    match e {
        zip::result::ZipError::Io(e) => map_io(e, cancel),
        other if cancel.is_cancelled() => {
            let _ = other;
            VfsError::Cancelled
        }
        other => VfsError::Other(format!("can't read the zip archive: {other}").into()),
    }
}

fn map_7z(e: sevenz_rust2::Error, cancel: &CancellationToken) -> VfsError {
    use sevenz_rust2::Error as E;
    match e {
        _ if cancel.is_cancelled() => VfsError::Cancelled,
        E::PasswordRequired => VfsError::PASSWORD_REQUIRED,
        E::MaybeBadPassword(_) => VfsError::WRONG_PASSWORD,
        E::Io(e, _) | E::FileOpen(e, _) => map_io(e, cancel),
        other => VfsError::Other(format!("can't read the 7z archive: {other}").into()),
    }
}

/// A freshly built index, plus what reading entries needs later: the zip reader that built
/// it, or the parsed 7z header.
pub(crate) struct Scanned {
    pub index: Index,
    pub zip: Option<zip::ZipArchive<File>>,
    pub sevenz: Option<sevenz_rust2::Archive>,
}

/// The password of an encrypted archive, held only in memory and wiped when dropped.
pub(crate) type Secret = Zeroizing<String>;

pub(crate) fn scan(
    path: &Path,
    format: ArchiveFormat,
    password: Option<&Secret>,
    progress: &Arc<AtomicU64>,
    cancel: &CancellationToken,
) -> Result<Scanned, VfsError> {
    let file = File::open(path).map_err(|e| VfsError::from_io(e, path))?;
    match format {
        ArchiveFormat::Zip => scan_zip(file, password, progress, cancel),
        ArchiveFormat::SevenZ => scan_7z(file, password, progress, cancel),
        ArchiveFormat::Tar => {
            let reader = Watched { inner: file, count: Some(progress.clone()), cancel: cancel.clone() };
            let mut ar = tar::Archive::new(reader);
            let entries = ar.entries_with_seek().map_err(|e| map_io(e, cancel))?;
            scan_tar(entries, cancel)
        }
        ArchiveFormat::TarGz | ArchiveFormat::TarZst => {
            let counted = Watched {
                inner: BufReader::with_capacity(1 << 20, file),
                count: Some(progress.clone()),
                cancel: cancel.clone(),
            };
            let decoded = decoder(format, counted).map_err(|e| map_io(e, cancel))?;
            let mut ar = tar::Archive::new(decoded);
            let entries = ar.entries().map_err(|e| map_io(e, cancel))?;
            scan_tar(entries, cancel)
        }
    }
}

fn decoder<R: Read + Send + 'static>(format: ArchiveFormat, r: R) -> io::Result<Box<dyn Read + Send>> {
    Ok(match format {
        ArchiveFormat::TarGz => Box::new(flate2::read::MultiGzDecoder::new(BufReader::new(r))),
        ArchiveFormat::TarZst => Box::new(zstd::stream::read::Decoder::new(r)?),
        _ => Box::new(r),
    })
}

fn scan_tar<R: Read>(entries: tar::Entries<'_, R>, cancel: &CancellationToken) -> Result<Scanned, VfsError> {
    let mut index = Index::new();
    for entry in entries {
        let entry = entry.map_err(|e| map_io(e, cancel))?;
        let header = entry.header();
        let ty = header.entry_type();
        use tar::EntryType as T;
        if matches!(ty, T::XGlobalHeader | T::XHeader | T::GNULongName | T::GNULongLink) {
            continue;
        }
        let name = entry.path_bytes();
        let link = entry.link_name_bytes();
        let modified = header.mtime().ok().map(|s| SystemTime::UNIX_EPOCH + Duration::from_secs(s));
        let mode = header.mode().ok();
        let kind = match ty {
            T::Regular | T::Continuous => RawKind::File,
            T::Directory => RawKind::Dir,
            T::Symlink => RawKind::Symlink { target: link.as_deref().unwrap_or_default() },
            T::Link => RawKind::HardLink { target: link.as_deref().unwrap_or_default() },
            _ => RawKind::Other,
        };
        let is_file = matches!(kind, RawKind::File);
        index.add(RawEntry {
            name: &name,
            kind,
            size: entry.size(),
            modified,
            mode,
            loc: if is_file { Locator::Tar { offset: entry.raw_file_position() } } else { Locator::None },
        })?;
    }
    index.validate_symlinks()?;
    Ok(Scanned { index, zip: None, sevenz: None })
}

/// Whether entry `i` of a zip is encrypted.
fn zip_encrypted(zip: &zip::ZipArchive<File>, i: usize, cancel: &CancellationToken) -> Result<bool, VfsError> {
    Ok(zip.by_index_data(i).map_err(|e| map_zip(e, cancel))?.encrypted())
}

/// Opens entry `i`, decrypting it when it is encrypted.
fn zip_entry<'a>(
    zip: &'a mut zip::ZipArchive<File>,
    i: usize,
    password: Option<&Secret>,
    cancel: &CancellationToken,
) -> Result<zip::read::ZipFile<'a, File>, VfsError> {
    let opened = if zip_encrypted(zip, i, cancel)? {
        let pw = password.ok_or(VfsError::PASSWORD_REQUIRED)?;
        zip.by_index_decrypt(i, pw.as_bytes())
    } else {
        zip.by_index(i)
    };
    opened.map_err(|e| match e {
        zip::result::ZipError::InvalidPassword => VfsError::WRONG_PASSWORD,
        other => map_zip(other, cancel),
    })
}

/// Checks a zip password on one encrypted entry. AES zips carry a password check; ZipCrypto
/// only a one-byte one, so the start of the entry is decompressed too (a wrong key turns it
/// into garbage that fails to inflate or fails the CRC).
fn verify_zip_password(
    zip: &mut zip::ZipArchive<File>,
    i: usize,
    password: &Secret,
    cancel: &CancellationToken,
) -> Result<(), VfsError> {
    let mut entry = zip_entry(zip, i, Some(password), cancel)?;
    let mut buf = vec![0u8; 64 * 1024];
    let full = entry.size() <= buf.len() as u64;
    let read = if full { io::copy(&mut entry, &mut io::sink()).map(|_| ()) } else { entry.read(&mut buf).map(|_| ()) };
    read.map_err(|_| if cancel.is_cancelled() { VfsError::Cancelled } else { VfsError::WRONG_PASSWORD })
}

fn scan_zip(
    file: File,
    password: Option<&Secret>,
    progress: &Arc<AtomicU64>,
    cancel: &CancellationToken,
) -> Result<Scanned, VfsError> {
    let mut zip = zip::ZipArchive::new(file).map_err(|e| map_zip(e, cancel))?;
    // The smallest encrypted entry checks the password before anything is listed.
    let mut smallest: Option<(u64, usize)> = None;
    for i in 0..zip.len() {
        let e = zip.by_index_data(i).map_err(|e| map_zip(e, cancel))?;
        if e.encrypted() && !e.is_dir() && smallest.is_none_or(|(size, _)| e.size() < size) {
            smallest = Some((e.size(), i));
        }
    }
    if let Some((_, i)) = smallest {
        verify_zip_password(&mut zip, i, password.ok_or(VfsError::PASSWORD_REQUIRED)?, cancel)?;
    }
    let mut index = Index::new();
    for i in 0..zip.len() {
        if i % 1024 == 0 && cancel.is_cancelled() {
            return Err(VfsError::Cancelled);
        }
        let (name, is_dir, is_symlink, size, modified, mode) = {
            let e = zip.by_index_data(i).map_err(|e| map_zip(e, cancel))?;
            (
                e.name_raw().to_vec(),
                e.is_dir(),
                e.is_symlink(),
                e.size(),
                e.last_modified().and_then(zip_time),
                e.unix_mode(),
            )
        };
        let target = if is_symlink {
            let mut f = zip_entry(&mut zip, i, password, cancel)?;
            let mut t = Vec::new();
            f.by_ref().take(4096).read_to_end(&mut t).map_err(|e| map_io(e, cancel))?;
            Some(t)
        } else {
            None
        };
        let kind = match &target {
            Some(t) => RawKind::Symlink { target: t },
            None if is_dir => RawKind::Dir,
            None => RawKind::File,
        };
        index.add(RawEntry { name: &name, kind, size, modified, mode, loc: Locator::Zip(i) })?;
        progress.store(i as u64 + 1, Ordering::Relaxed);
    }
    index.validate_symlinks()?;
    Ok(Scanned { index, zip: Some(zip), sevenz: None })
}

fn seven_password(password: Option<&Secret>) -> sevenz_rust2::Password {
    password.map_or_else(sevenz_rust2::Password::empty, |p| sevenz_rust2::Password::new(p))
}

/// 7z: reads the header (decrypting it when the archive hides its file names), then checks
/// the password on the smallest encrypted block.
fn scan_7z(
    mut file: File,
    password: Option<&Secret>,
    progress: &Arc<AtomicU64>,
    cancel: &CancellationToken,
) -> Result<Scanned, VfsError> {
    let archive = match sevenz_rust2::Archive::read(&mut file, &sevenz_rust2::Password::empty()) {
        Ok(a) => a,
        Err(sevenz_rust2::Error::PasswordRequired) => {
            let pw = password.ok_or(VfsError::PASSWORD_REQUIRED)?;
            file.seek(SeekFrom::Start(0)).map_err(|e| map_io(e, cancel))?;
            sevenz_rust2::Archive::read(&mut file, &seven_password(Some(pw))).map_err(|e| match e {
                sevenz_rust2::Error::Io(..) | sevenz_rust2::Error::FileOpen(..) => map_7z(e, cancel),
                _ if cancel.is_cancelled() => VfsError::Cancelled,
                // With an encrypted header, a wrong key yields a header that doesn't parse.
                _ => VfsError::WRONG_PASSWORD,
            })?
        }
        Err(e) => return Err(map_7z(e, cancel)),
    };
    let encrypted = (0..archive.files.len())
        .filter(|&i| archive.is_file_encrypted(i) && archive.files[i].has_stream)
        .min_by_key(|&i| archive.stream_map.file_block_index[i].map(|b| archive.blocks[b].get_unpack_size()));
    if let Some(i) = encrypted {
        let pw = seven_password(Some(password.ok_or(VfsError::PASSWORD_REQUIRED)?));
        let block = archive.stream_map.file_block_index[i].ok_or(VfsError::Unsupported)?;
        let mut checked = false;
        let mut buf = vec![0u8; 64 * 1024];
        sevenz_rust2::BlockDecoder::new(1, block, &archive, &pw, &mut file)
            .for_each_entries(&mut |_, r| {
                if checked {
                    return Ok(false);
                }
                checked = true;
                // The whole entry is read when it's up to 64 MiB (the smallest one is picked),
                // so the CRC at its end catches a wrong key; a larger one stops after 64 MiB,
                // where a wrong key has long since broken the decoder.
                let mut rem = 64usize << 20;
                while rem > 0 && !cancel.is_cancelled() {
                    let take = buf.len().min(rem);
                    let n = r.read(&mut buf[..take])?;
                    if n == 0 {
                        break;
                    }
                    rem -= n;
                }
                Ok(true)
            })
            .map_err(|e| match e {
                sevenz_rust2::Error::Io(..) | sevenz_rust2::Error::FileOpen(..) if cancel.is_cancelled() => {
                    VfsError::Cancelled
                }
                sevenz_rust2::Error::FileOpen(..) => map_7z(e, cancel),
                _ => VfsError::WRONG_PASSWORD,
            })?;
    }
    let mut index = Index::new();
    for (i, e) in archive.files.iter().enumerate() {
        if i % 1024 == 0 && cancel.is_cancelled() {
            return Err(VfsError::Cancelled);
        }
        if e.is_anti_item {
            continue;
        }
        // p7zip keeps the Unix mode in the high 16 bits, flagged by 0x8000.
        let attrs = e.windows_attributes;
        let mode = (e.has_windows_attributes && attrs & 0x8000 != 0).then_some(attrs >> 16);
        let is_link = mode.is_some_and(|m| m & 0o170000 == 0o120000);
        let kind = if e.is_directory {
            RawKind::Dir
        } else if is_link {
            // The link target is the entry's content; reading it means decoding the block,
            // so 7z symlinks are listed but not followed.
            RawKind::Other
        } else {
            RawKind::File
        };
        let modified = e.has_last_modified_date.then(|| SystemTime::from(e.last_modified_date));
        index.add(RawEntry { name: e.name.as_bytes(), kind, size: e.size, modified, mode, loc: Locator::SevenZ(i) })?;
        progress.store(i as u64 + 1, Ordering::Relaxed);
    }
    index.validate_symlinks()?;
    Ok(Scanned { index, zip: None, sevenz: Some(archive) })
}

/// Zip timestamps are local wall-clock times without a zone; read them as UTC.
fn zip_time(t: zip::DateTime) -> Option<SystemTime> {
    let (y, m, d) = (t.year() as i64, t.month() as i64, t.day() as i64);
    // Days from civil (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days * 86_400 + t.hour() as i64 * 3600 + t.minute() as i64 * 60 + t.second() as i64;
    u64::try_from(secs).ok().map(|s| SystemTime::UNIX_EPOCH + Duration::from_secs(s))
}

/// What reading an entry needs besides the archive file: a zip reader from the mount's
/// pool, the parsed 7z header, and the password of an encrypted archive.
pub(crate) struct Readers<'a> {
    pub zip: Option<&'a mut zip::ZipArchive<File>>,
    pub sevenz: Option<&'a sevenz_rust2::Archive>,
    pub password: Option<&'a Secret>,
}

/// Streams one entry's bytes to `sink` in chunks.
pub(crate) fn read_entry(
    path: &Path,
    format: ArchiveFormat,
    loc: Locator,
    size: u64,
    readers: Readers<'_>,
    cancel: &CancellationToken,
    sink: &mut dyn FnMut(&[u8]) -> bool,
) -> Result<(), VfsError> {
    match (format, loc) {
        (ArchiveFormat::Zip, Locator::Zip(i)) => {
            let zip = readers.zip.ok_or(VfsError::Unsupported)?;
            let entry = zip_entry(zip, i, readers.password, cancel)?;
            pump(Watched { inner: entry, count: None, cancel: cancel.clone() }, cancel, sink)
        }
        (ArchiveFormat::SevenZ, Locator::SevenZ(i)) => {
            let archive = readers.sevenz.ok_or(VfsError::Unsupported)?;
            let Some(block) = archive.stream_map.file_block_index.get(i).copied().ok_or(VfsError::NotFound)? else {
                return Ok(()); // an empty file
            };
            let mut file = File::open(path).map_err(|e| VfsError::from_io(e, path))?;
            let pw = seven_password(readers.password);
            let target: *const sevenz_rust2::ArchiveEntry = &archive.files[i];
            let mut result = Err(VfsError::NotFound);
            let decoded =
                sevenz_rust2::BlockDecoder::new(1, block, archive, &pw, &mut file).for_each_entries(&mut |entry, r| {
                    if std::ptr::eq(entry, target) {
                        result = pump(Watched { inner: r, count: None, cancel: cancel.clone() }, cancel, sink);
                        return Ok(false);
                    }
                    // Earlier files in a solid block are decoded on the way; read them here
                    // (not in the library's drain) so a cancel stops within one buffer.
                    io::copy(&mut Watched { inner: r, count: None, cancel: cancel.clone() }, &mut io::sink())?;
                    Ok(true)
                });
            match decoded {
                Err(e) if result.is_err() => Err(map_7z(e, cancel)),
                _ => result,
            }
        }
        (ArchiveFormat::Tar, Locator::Tar { offset }) => {
            let mut file = File::open(path).map_err(|e| VfsError::from_io(e, path))?;
            file.seek(SeekFrom::Start(offset)).map_err(|e| map_io(e, cancel))?;
            pump(Watched { inner: file.take(size), count: None, cancel: cancel.clone() }, cancel, sink)
        }
        (ArchiveFormat::TarGz | ArchiveFormat::TarZst, Locator::Tar { offset }) => {
            let file = File::open(path).map_err(|e| VfsError::from_io(e, path))?;
            let watched =
                Watched { inner: BufReader::with_capacity(1 << 20, file), count: None, cancel: cancel.clone() };
            let mut decoded = decoder(format, watched).map_err(|e| map_io(e, cancel))?;
            io::copy(&mut decoded.by_ref().take(offset), &mut io::sink()).map_err(|e| map_io(e, cancel))?;
            pump(decoded.take(size), cancel, sink)
        }
        _ => Err(VfsError::Unsupported),
    }
}

fn pump(mut r: impl Read, cancel: &CancellationToken, sink: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), VfsError> {
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = r.read(&mut buf).map_err(|e| map_io(e, cancel))?;
        if n == 0 {
            return Ok(());
        }
        if !sink(&buf[..n]) {
            return Err(VfsError::Cancelled);
        }
    }
}
