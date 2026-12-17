//! Rubyzip writes ZIP64 lengths for entries opened as streams, but regular
//! lengths for static files. Attachment MD5, size and local storage all use
//! the serialized archive, including those headers.
use super::JobError;
use chrono::{Datelike, NaiveDateTime, Timelike};
use flate2::{Compression, write::DeflateEncoder};
use std::io::Write;

#[derive(Default)]
pub(super) struct Archive {
    output: Vec<u8>,
    directory: Vec<u8>,
    entries: u16,
}

fn too_large() -> JobError {
    JobError::new("ZIP central directory too large")
}
fn word(out: &mut Vec<u8>, v: u16) {
    out.extend(v.to_le_bytes())
}
fn long(out: &mut Vec<u8>, v: u32) {
    out.extend(v.to_le_bytes())
}
fn pos(out: &[u8]) -> Result<u32, JobError> {
    out.len().try_into().map_err(|_| too_large())
}

impl Archive {
    pub fn add(
        &mut self,
        name: &str,
        data: &[u8],
        time: NaiveDateTime,
        stream: bool,
    ) -> Result<(), JobError> {
        let len: u16 = name.len().try_into().map_err(|_| too_large())?;
        if name.is_empty()
            || name.starts_with(['/', '\\'])
            || name.split(['/', '\\']).any(|part| part == "..")
            || name.contains('\0')
        {
            return Err(JobError::new("Invalid archive entry name"));
        }
        self.entries = self.entries.checked_add(1).ok_or_else(too_large)?;
        let offset = pos(&self.output)?;
        let mut compressed = DeflateEncoder::new(Vec::new(), Compression::default());
        compressed
            .write_all(data)
            .map_err(|e| JobError::new(e.to_string()))?;
        let bytes = compressed
            .finish()
            .map_err(|e| JobError::new(e.to_string()))?;
        let raw = pos(data)?;
        let size = pos(&bytes)?;
        let mut header = Vec::new();
        word(&mut header, if stream { 45 } else { 20 });
        word(&mut header, 0x0800);
        word(&mut header, 8);
        word(
            &mut header,
            ((time.hour() << 11) | (time.minute() << 5) | (time.second() / 2)) as u16,
        );
        word(
            &mut header,
            (((time.year().clamp(1980, 2107) - 1980) as u32) << 9 | time.month() << 5 | time.day())
                as u16,
        );
        long(&mut header, crc32fast::hash(data));
        long(&mut header, if stream { u32::MAX } else { size });
        long(&mut header, if stream { u32::MAX } else { raw });
        word(&mut header, len);
        word(&mut header, if stream { 20 } else { 0 });
        long(&mut self.output, 0x04034b50);
        self.output.extend_from_slice(&header);
        long(&mut self.directory, 0x02014b50);
        word(&mut self.directory, 0x033f);
        self.directory.extend_from_slice(&header);
        word(&mut self.directory, 0);
        word(&mut self.directory, 0);
        word(&mut self.directory, 1);
        long(&mut self.directory, 0o100644 << 16);
        long(&mut self.directory, offset);
        for buf in [&mut self.output, &mut self.directory] {
            buf.extend_from_slice(name.as_bytes());
            if stream {
                word(buf, 1);
                word(buf, 16);
                buf.extend(u64::from(raw).to_le_bytes());
                buf.extend(u64::from(size).to_le_bytes());
            }
        }
        self.output.extend(bytes);
        Ok(())
    }

    pub fn finish(mut self) -> Result<Vec<u8>, JobError> {
        let size = pos(&self.directory)?;
        let offset = pos(&self.output)?;
        self.output.extend(self.directory);
        long(&mut self.output, 0x06054b50);
        long(&mut self.output, 0);
        word(&mut self.output, self.entries);
        word(&mut self.output, self.entries);
        long(&mut self.output, size);
        long(&mut self.output, offset);
        word(&mut self.output, 0);
        Ok(self.output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn zip_streams_and_fixed_files() {
        let now = "2026-12-30T12:00:00".parse().unwrap();
        let mut archive = Archive::default();
        archive.add("student.txt", b"student", now, true).unwrap();
        archive.add("style.css", b"body{}", now, false).unwrap();
        let data = archive.finish().unwrap();
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(data)).unwrap();
        assert_eq!(zip.len(), 2);
        for (name, expected) in [("student.txt", "student"), ("style.css", "body{}")] {
            let mut entry = zip.by_name(name).unwrap();
            let mut actual = String::new();
            std::io::Read::read_to_string(&mut entry, &mut actual).unwrap();
            assert_eq!(actual, expected);
        }
    }
}
