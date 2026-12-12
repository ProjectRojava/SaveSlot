//! Text encodings for imports: a byte-order mark wins, then valid UTF-8, then `chardetng`'s guess
//! over the first 64 KiB. Anything but UTF-8 is decoded to UTF-8 as it is read, so the CSV and
//! JSON readers only ever see UTF-8; UTF-8 itself passes through untouched, so a bad byte is still
//! reported on its row instead of being replaced.

use std::io::{self, BufRead, Cursor, Read};

use encoding_rs::{Decoder, Encoding, UTF_8};

/// Bytes looked at to guess the encoding.
pub const SNIFF_BYTES: usize = 64 * 1024;

/// The encoding of a file starting with `prefix`. `complete` says `prefix` is the whole file.
pub fn detect(prefix: &[u8], complete: bool) -> &'static Encoding {
    if let Some((enc, _)) = Encoding::for_bom(prefix) {
        return enc;
    }
    match std::str::from_utf8(prefix) {
        Ok(_) => return UTF_8,
        // Cut in the middle of a character at the end of the sample: still UTF-8.
        Err(e) if e.error_len().is_none() && !complete => return UTF_8,
        Err(_) => {}
    }
    let mut d = chardetng::EncodingDetector::new();
    d.feed(prefix, complete);
    d.guess(None, true)
}

/// Encodings offered when the guess is wrong (the label is what `Encoding::for_label` takes).
pub const CHOICES: &[&str] = &[
    "UTF-8",
    "UTF-16LE",
    "UTF-16BE",
    "windows-1252",
    "ISO-8859-2",
    "windows-1251",
    "Shift_JIS",
    "EUC-KR",
    "GBK",
    "Big5",
];

/// The encoding one of the [`CHOICES`] names.
pub fn by_label(label: &str) -> Option<&'static Encoding> {
    Encoding::for_label(label.as_bytes())
}

/// `r` as UTF-8: the first [`SNIFF_BYTES`] are read to detect the encoding unless `encoding` is
/// given. Returns the reader and the encoding used.
pub fn utf8_reader<'a>(
    mut r: Box<dyn BufRead + Send + 'a>,
    encoding: Option<&'static Encoding>,
) -> io::Result<(Box<dyn BufRead + Send + 'a>, &'static Encoding)> {
    let mut prefix = Vec::with_capacity(SNIFF_BYTES);
    (&mut r).take(SNIFF_BYTES as u64).read_to_end(&mut prefix)?;
    let complete = prefix.len() < SNIFF_BYTES;
    let enc = encoding.unwrap_or_else(|| detect(&prefix, complete));
    let joined = Cursor::new(prefix).chain(r);
    if enc == UTF_8 {
        return Ok((Box::new(io::BufReader::new(joined)), enc));
    }
    let decoded = DecodeReader {
        inner: joined,
        decoder: enc.new_decoder_with_bom_removal(),
        input: vec![0; 16 * 1024],
        start: 0,
        end: 0,
        eof: false,
        done: false,
        out: Vec::new(),
        pos: 0,
    };
    Ok((Box::new(io::BufReader::new(decoded)), enc))
}

struct DecodeReader<R> {
    inner: R,
    decoder: Decoder,
    input: Vec<u8>,
    start: usize,
    end: usize,
    /// The inner reader is exhausted.
    eof: bool,
    /// The decoder has been flushed: nothing more will come.
    done: bool,
    out: Vec<u8>,
    pos: usize,
}

impl<R: Read> Read for DecodeReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.pos < self.out.len() {
                let n = buf.len().min(self.out.len() - self.pos);
                buf[..n].copy_from_slice(&self.out[self.pos..self.pos + n]);
                self.pos += n;
                return Ok(n);
            }
            if self.done {
                return Ok(0);
            }
            if self.start == self.end && !self.eof {
                self.start = 0;
                self.end = self.inner.read(&mut self.input)?;
                self.eof = self.end == 0;
            }
            let src = &self.input[self.start..self.end];
            let room = self
                .decoder
                .max_utf8_buffer_length(src.len())
                .unwrap_or(src.len() * 3 + 16)
                .max(16);
            self.out.clear();
            self.out.resize(room, 0);
            let (_, read, written, _) = self.decoder.decode_to_utf8(src, &mut self.out, self.eof);
            self.start += read;
            self.out.truncate(written);
            self.pos = 0;
            // With `last = true` the decoder has flushed everything it held.
            self.done = self.eof && self.start == self.end;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(bytes: &[u8], enc: Option<&'static Encoding>) -> (String, &'static str) {
        let (mut r, e) = utf8_reader(Box::new(bytes), enc).unwrap();
        let mut s = String::new();
        r.read_to_string(&mut s).unwrap();
        (s, e.name())
    }

    #[test]
    fn boms_utf8_and_legacy_encodings_are_detected() {
        assert_eq!(
            decode("café,1\n".as_bytes(), None),
            ("café,1\n".into(), "UTF-8")
        );
        // UTF-16 with a BOM: decoded, BOM dropped.
        let mut le = vec![0xFF, 0xFE];
        for u in "a,é\n".encode_utf16() {
            le.extend(u.to_le_bytes());
        }
        assert_eq!(decode(&le, None), ("a,é\n".into(), "UTF-16LE"));
        // Windows-1252 text that is not valid UTF-8.
        let latin = b"name,city\nJos\xe9,M\xfcnchen\nFran\xe7ois,Caf\xe9 de la Paix\n";
        let (s, e) = decode(latin, None);
        assert_eq!(e, "windows-1252");
        assert!(s.contains("José,München"), "{s}");
        // An explicit choice wins.
        let (s, _) = decode(b"\xe9", Some(encoding_rs::WINDOWS_1252));
        assert_eq!(s, "é");
    }

    #[test]
    fn long_input_decodes_across_buffers() {
        let line = "Ærø,ñ,ü\n";
        let text = line.repeat(20_000);
        let (bytes, _, _) = encoding_rs::WINDOWS_1252.encode(&text);
        let (s, e) = decode(&bytes, Some(encoding_rs::WINDOWS_1252));
        assert_eq!(e, "windows-1252");
        assert_eq!(s, text);
    }
}
