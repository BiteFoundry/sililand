//! Transparent gzip input and output: a path whose last extension is `gz`
//! (any case) is read or written through one streaming gzip layer, every
//! other path as it is.

use std::borrow::Cow;
use std::cell::RefCell;
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use flate2::Compression;
use flate2::bufread::MultiGzDecoder as BufMultiGzDecoder;
use flate2::read::MultiGzDecoder;
use flate2::write::GzEncoder;

/// A file read as it is, or decompressed with its gzip members as one stream.
pub enum MaybeGzFile {
    Plain(File),
    Gz(Box<MultiGzDecoder<File>>),
}

impl Read for MaybeGzFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(file) => file.read(buf),
            Self::Gz(gz) => gz.read(buf),
        }
    }
}

/// The last extension is `gz` in any case; a bare `.gz` is a dotfile.
pub fn is_gz(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("gz"))
}

/// `path` without one trailing `.gz`: `a.def.gz.gz` is `a.def.gz`.
pub fn strip_gz(path: &Path) -> Cow<'_, Path> {
    if is_gz(path) {
        Cow::Owned(path.with_extension(""))
    } else {
        Cow::Borrowed(path)
    }
}

/// The extension naming the format under at most one `.gz`: `DEF` for
/// `a.b.DEF.GZ`, none for `foo.gz`, `gz` for `a.def.gz.gz`.
pub fn effective_extension(path: &Path) -> Option<&str> {
    let named = if is_gz(path) {
        Path::new(path.file_stem()?)
    } else {
        path
    };
    named.extension()?.to_str()
}

/// Opens `path`, decompressing on the fly when [`is_gz`]; a bad gzip header
/// fails on the first read.
pub fn open_maybe_gz(path: &Path) -> io::Result<MaybeGzFile> {
    let file = File::open(path)?;
    Ok(if is_gz(path) {
        MaybeGzFile::Gz(Box::new(MultiGzDecoder::new(file)))
    } else {
        MaybeGzFile::Plain(file)
    })
}

/// [`open_maybe_gz`] behind a 64 KiB buffer.
pub fn open_buf_maybe_gz(path: &Path) -> io::Result<BufReader<MaybeGzFile>> {
    Ok(BufReader::with_capacity(64 << 10, open_maybe_gz(path)?))
}

/// The whole UTF-8 text of `path`, decompressed when [`is_gz`]. Under a
/// read counter its bytes on disk count as they are read.
pub fn read_to_string_maybe_gz(path: &Path) -> io::Result<String> {
    if read_counter().is_none() && !is_gz(path) {
        return fs::read_to_string(path);
    }
    let mut file = open_tracked(path)?;
    let mut text = String::new();
    let (disk, gz) = match &file.0 {
        TrackedInner::Plain(f) => (&f.file, false),
        TrackedInner::Gz(d) => (&d.get_ref().get_ref().file, true),
    };
    if let Ok(m) = disk.metadata()
        && m.is_file()
    {
        if gz {
            // A first guess of 4x the compressed size, at most 256 MiB: only a
            // hint, so the read goes on past it and a failed guess is no error.
            let guess = m.len().saturating_mul(4).min(256 << 20);
            let _ = text.try_reserve(usize::try_from(guess).unwrap_or(usize::MAX));
        } else {
            // One allocation, as `fs::read_to_string` makes; too large is an error.
            text.try_reserve_exact(usize::try_from(m.len()).unwrap_or(usize::MAX))?;
        }
    }
    file.read_to_string(&mut text)?;
    Ok(text)
}

/// For a parser that stops at its format's end record: reads a compressed
/// input on to EOF, so a bad CRC or length, a cut trailer or trailing bytes
/// after the last member fail.
pub fn finish_gz<R: Read>(mut reader: R, compressed: bool) -> io::Result<()> {
    if compressed {
        io::copy(&mut reader, &mut io::sink())?;
    }
    Ok(())
}

/// A file written as it is, or compressed as one gzip member when
/// [`is_gz`]. [`MaybeGzWriter::finish`] ends it.
pub struct MaybeGzWriter(WriterInner);

enum WriterInner {
    Plain(BufWriter<File>),
    Gz(Box<GzEncoder<BufWriter<File>>>),
}

/// Creates (or truncates) `path`, compressing what is written when
/// [`is_gz`]: one `.gz` layer, as [`open_maybe_gz`] reads it.
pub fn create_maybe_gz(path: &Path) -> io::Result<MaybeGzWriter> {
    let file = BufWriter::new(File::create(path)?);
    Ok(MaybeGzWriter(if is_gz(path) {
        WriterInner::Gz(Box::new(GzEncoder::new(file, Compression::default())))
    } else {
        WriterInner::Plain(file)
    }))
}

impl MaybeGzWriter {
    /// Writes the gzip trailer (CRC and length) and flushes, returning the
    /// errors a drop would lose.
    pub fn finish(self) -> io::Result<()> {
        match self.0 {
            WriterInner::Plain(mut w) => w.flush(),
            WriterInner::Gz(enc) => enc.finish()?.flush(),
        }
    }
}

impl Write for MaybeGzWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match &mut self.0 {
            WriterInner::Plain(w) => w.write(buf),
            WriterInner::Gz(w) => w.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.0 {
            WriterInner::Plain(w) => w.flush(),
            WriterInner::Gz(w) => w.flush(),
        }
    }
}

thread_local! {
    /// Where this thread's loads add the bytes they read from disk.
    static READ_BYTES: RefCell<Option<Arc<AtomicU64>>> = const { RefCell::new(None) };
}

/// Puts the counter it replaced back when dropped.
#[doc(hidden)]
pub struct ReadCounterGuard {
    prev: Option<Arc<AtomicU64>>,
}

impl Drop for ReadCounterGuard {
    fn drop(&mut self) {
        READ_BYTES.with(|cell| cell.replace(self.prev.take()));
    }
}

/// Until the guard drops, files this thread opens through this module add
/// the bytes they read from disk (compressed ones as stored) to `counter`.
#[doc(hidden)]
pub fn install_read_counter(counter: Arc<AtomicU64>) -> ReadCounterGuard {
    let prev = READ_BYTES.with(|cell| cell.replace(Some(counter)));
    ReadCounterGuard { prev }
}

/// This thread's counter, if one is installed.
#[doc(hidden)]
pub fn read_counter() -> Option<Arc<AtomicU64>> {
    READ_BYTES.with(|cell| cell.borrow().clone())
}

/// A file that adds each read's length to the counter installed when it
/// was opened.
pub(crate) struct CountingFile {
    file: File,
    counter: Option<Arc<AtomicU64>>,
}

impl Read for CountingFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.file.read(buf)?;
        if let Some(counter) = &self.counter {
            counter.fetch_add(n as u64, Ordering::Relaxed);
        }
        Ok(n)
    }
}

/// [`MaybeGzFile`] counting its bytes on disk, under the decompressor.
#[doc(hidden)]
pub struct TrackedFile(TrackedInner);

enum TrackedInner {
    Plain(CountingFile),
    Gz(Box<BufMultiGzDecoder<BufReader<CountingFile>>>),
}

impl Read for TrackedFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match &mut self.0 {
            TrackedInner::Plain(file) => file.read(buf),
            TrackedInner::Gz(gz) => gz.read(buf),
        }
    }
}

/// [`open_maybe_gz`], counted by this thread's [`install_read_counter`]; a
/// compressed file is read from disk 256 KiB at a time.
#[doc(hidden)]
pub fn open_tracked(path: &Path) -> io::Result<TrackedFile> {
    let file = CountingFile {
        file: File::open(path)?,
        counter: read_counter(),
    };
    Ok(TrackedFile(if is_gz(path) {
        TrackedInner::Gz(Box::new(BufMultiGzDecoder::new(BufReader::with_capacity(
            256 << 10,
            file,
        ))))
    } else {
        TrackedInner::Plain(file)
    }))
}

/// [`open_tracked`] behind a 256 KiB buffer.
#[doc(hidden)]
pub fn open_buf_tracked(path: &Path) -> io::Result<BufReader<TrackedFile>> {
    Ok(BufReader::with_capacity(256 << 10, open_tracked(path)?))
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::path::PathBuf;

    use super::*;

    const TEXT: &str = "VERSION 5.8 ;\nDESIGN counted ;\nEND DESIGN\n";

    /// A new directory holding `TEXT` as `a.def` and `a.def.GZ`, both
    /// written through [`create_maybe_gz`].
    fn files(name: &str) -> (PathBuf, [PathBuf; 2]) {
        let dir = std::env::temp_dir().join(format!("sililand_io_{}_{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = [dir.join("a.def"), dir.join("a.def.GZ")];
        for p in &paths {
            let mut out = create_maybe_gz(p).unwrap();
            out.write_all(TEXT.as_bytes()).unwrap();
            out.finish().unwrap();
        }
        assert_eq!(fs::read(&paths[0]).unwrap(), TEXT.as_bytes());
        assert!(fs::read(&paths[1]).unwrap().starts_with(&[0x1f, 0x8b]));
        (dir, paths)
    }

    /// Reads every file whole, as text and as a stream, checking the text;
    /// returns the bytes this counts on disk.
    fn read_all(paths: &[PathBuf; 2]) -> u64 {
        let mut disk = 0;
        for p in paths {
            assert_eq!(read_to_string_maybe_gz(p).unwrap(), TEXT);
            let mut streamed = String::new();
            open_buf_tracked(p)
                .unwrap()
                .read_to_string(&mut streamed)
                .unwrap();
            assert_eq!(streamed, TEXT);
            disk += 2 * fs::metadata(p).unwrap().len();
        }
        disk
    }

    #[test]
    fn read_counters_nest_and_restore_after_a_return_an_error_or_a_panic() {
        let (dir, paths) = files("counters");
        let (a, b) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
        let got = |c: &Arc<AtomicU64>| c.load(Ordering::Relaxed);
        assert!(read_counter().is_none());
        let disk = read_all(&paths);
        {
            let _a = install_read_counter(a.clone());
            assert_eq!(read_all(&paths), got(&a));
            {
                let _b = install_read_counter(b.clone());
                read_all(&paths);
                assert_eq!((got(&a), got(&b)), (disk, disk));
            }
            read_all(&paths);
            assert_eq!((got(&a), got(&b)), (2 * disk, disk));
        }
        assert!(read_counter().is_none());
        read_all(&paths);
        assert_eq!((got(&a), got(&b)), (2 * disk, disk));

        let failed = || {
            let _b = install_read_counter(b.clone());
            read_to_string_maybe_gz(&dir.join("missing.def"))
        };
        assert!(failed().is_err() && read_counter().is_none());
        let panicked = catch_unwind(AssertUnwindSafe(|| {
            let _a = install_read_counter(a.clone());
            read_all(&paths);
            panic!("mid-load");
        }));
        assert!(panicked.is_err() && read_counter().is_none());
        assert_eq!((got(&a), got(&b)), (3 * disk, disk));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn members_past_the_256_kib_buffer_read_whole_and_count_once() {
        // Random letters barely compress, so two members span several reads.
        let mut x = 1u32;
        let text: String = (0..600_000)
            .map(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                char::from(b'a' + (x >> 24) as u8 % 26)
            })
            .collect();
        let dir = std::env::temp_dir().join(format!("sililand_io_{}_members", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("big.txt.gz");
        let mut packed = Vec::new();
        for part in [&text[..300_001], &text[300_001..]] {
            let mut enc = GzEncoder::new(Vec::new(), Compression::default());
            enc.write_all(part.as_bytes()).unwrap();
            packed.extend(enc.finish().unwrap());
        }
        assert!(packed.len() > 256 << 10);
        fs::write(&path, &packed).unwrap();
        assert_eq!(read_to_string_maybe_gz(&path).unwrap(), text);

        let counter = Arc::new(AtomicU64::new(0));
        let _counted = install_read_counter(counter.clone());
        assert_eq!(read_to_string_maybe_gz(&path).unwrap(), text);
        let mut streamed = String::new();
        open_buf_tracked(&path)
            .unwrap()
            .read_to_string(&mut streamed)
            .unwrap();
        assert_eq!(streamed, text);
        assert_eq!(counter.load(Ordering::Relaxed), 2 * packed.len() as u64);
        fs::remove_dir_all(&dir).unwrap();
    }
}
