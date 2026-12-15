//! Transparent gzip input: a path whose last extension is `gz` (any case) is
//! read through one streaming gzip layer, every other path as it is.

use std::borrow::Cow;
use std::fs::{self, File};
use std::io::{self, BufReader, Read};
use std::path::Path;

use flate2::read::MultiGzDecoder;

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

/// The whole UTF-8 text of `path`, decompressed when [`is_gz`].
pub fn read_to_string_maybe_gz(path: &Path) -> io::Result<String> {
    if !is_gz(path) {
        return fs::read_to_string(path);
    }
    let mut text = String::new();
    open_maybe_gz(path)?.read_to_string(&mut text)?;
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
