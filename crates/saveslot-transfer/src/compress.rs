//! gzip and zstd around any file writer or reader (ADR-049 §7).

use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;

use flate2::Compression as GzLevel;
use flate2::bufread::MultiGzDecoder;
use flate2::write::GzEncoder;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Compression {
    #[default]
    None,
    Gzip,
    Zstd,
}

impl Compression {
    pub const ALL: [Compression; 3] = [Compression::None, Compression::Gzip, Compression::Zstd];

    /// The suffix added to a file name (`orders.csv.gz`).
    pub fn suffix(self) -> &'static str {
        match self {
            Compression::None => "",
            Compression::Gzip => ".gz",
            Compression::Zstd => ".zst",
        }
    }

    /// From a file name's last extension (`.gz`, `.zst`); anything else is uncompressed.
    pub fn from_path(path: &Path) -> Self {
        match path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("gz") => Compression::Gzip,
            Some("zst" | "zstd") => Compression::Zstd,
            _ => Compression::None,
        }
    }
}

/// A writer that compresses into `W`. `finish` writes the trailer and returns `W`; dropping it
/// unfinished leaves a truncated stream, which is fine for an output that is then discarded.
pub enum CompressWriter<W: Write> {
    Plain(W),
    Gzip(GzEncoder<W>),
    Zstd(zstd::Encoder<'static, W>),
}

impl<W: Write> CompressWriter<W> {
    pub fn new(out: W, c: Compression) -> io::Result<Self> {
        Ok(match c {
            Compression::None => CompressWriter::Plain(out),
            Compression::Gzip => CompressWriter::Gzip(GzEncoder::new(out, GzLevel::default())),
            // Level 3 is zstd's default: about gzip's ratio at several times its speed.
            Compression::Zstd => CompressWriter::Zstd(zstd::Encoder::new(out, 3)?),
        })
    }

    pub fn finish(self) -> io::Result<W> {
        match self {
            CompressWriter::Plain(mut w) => {
                w.flush()?;
                Ok(w)
            }
            CompressWriter::Gzip(g) => g.finish(),
            CompressWriter::Zstd(z) => z.finish(),
        }
    }
}

impl<W: Write> Write for CompressWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            CompressWriter::Plain(w) => w.write(buf),
            CompressWriter::Gzip(w) => w.write(buf),
            CompressWriter::Zstd(w) => w.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            CompressWriter::Plain(w) => w.flush(),
            CompressWriter::Gzip(w) => w.flush(),
            CompressWriter::Zstd(w) => w.flush(),
        }
    }
}

/// A buffered reader that decompresses `r`. gzip members written one after another (as `cat`
/// of two `.gz` files makes) are read as one stream.
pub fn decompress<'a, R: Read + Send + 'a>(
    r: R,
    c: Compression,
) -> io::Result<Box<dyn BufRead + Send + 'a>> {
    let r = BufReader::new(r);
    Ok(match c {
        Compression::None => Box::new(r),
        Compression::Gzip => Box::new(BufReader::new(MultiGzDecoder::new(r))),
        Compression::Zstd => Box::new(BufReader::new(zstd::Decoder::with_buffer(r)?)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(c: Compression, data: &[u8]) -> (Vec<u8>, usize) {
        let mut w = CompressWriter::new(Vec::new(), c).unwrap();
        for chunk in data.chunks(1000) {
            w.write_all(chunk).unwrap();
        }
        let packed = w.finish().unwrap();
        let mut back = Vec::new();
        decompress(&packed[..], c)
            .unwrap()
            .read_to_end(&mut back)
            .unwrap();
        (back, packed.len())
    }

    #[test]
    fn every_compression_round_trips() {
        let data: Vec<u8> = (0..200_000u32)
            .flat_map(|i| format!("{i},name {i}\n").into_bytes())
            .collect();
        for c in Compression::ALL {
            let (back, size) = round_trip(c, &data);
            assert_eq!(back, data, "{c:?}");
            if c != Compression::None {
                assert!(
                    size < data.len() / 3,
                    "{c:?} compresses ({size} of {})",
                    data.len()
                );
            }
        }
        assert_eq!(round_trip(Compression::Gzip, b"").0, b"");
    }

    #[test]
    fn concatenated_gzip_members_read_as_one_stream() {
        let mut both = Vec::new();
        for part in [&b"a,b\n"[..], b"c,d\n"] {
            let mut w = CompressWriter::new(Vec::new(), Compression::Gzip).unwrap();
            w.write_all(part).unwrap();
            both.extend(w.finish().unwrap());
        }
        let mut s = String::new();
        decompress(&both[..], Compression::Gzip)
            .unwrap()
            .read_to_string(&mut s)
            .unwrap();
        assert_eq!(s, "a,b\nc,d\n");
    }

    #[test]
    fn compression_from_the_file_name() {
        assert_eq!(
            Compression::from_path(Path::new("x.csv.gz")),
            Compression::Gzip
        );
        assert_eq!(
            Compression::from_path(Path::new("x.CSV.ZST")),
            Compression::Zstd
        );
        assert_eq!(
            Compression::from_path(Path::new("x.csv")),
            Compression::None
        );
    }
}
