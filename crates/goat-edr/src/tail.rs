//! Reading a sensor's file from where the last run stopped.
//!
//! Each sensor keeps `<state_dir>/<sensor>.offset`: the file's inode and the
//! byte offset up to which every line is in an event already written. A line
//! an adapter still holds (an audit event whose records are not all read) is
//! not past that offset, so a restart reads it again and loses nothing. A file
//! with a new inode (rotated) or shorter than the offset (truncated) is read
//! from its start.

use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::adapter::{Adapter, Ctx};
use crate::event::Event;

/// The most bytes read from one file in one poll.
pub const CHUNK: usize = 1 << 20;

pub struct Tail {
    path: PathBuf,
    state_file: PathBuf,
    inode: u64,
    /// Where the next read starts.
    read_at: u64,
    /// Start offsets of the lines the adapter holds, oldest first.
    held: Vec<u64>,
}

fn read_state(state_file: &Path) -> Option<(u64, u64)> {
    let text = fs::read_to_string(state_file).ok()?;
    let mut it = text.split_whitespace().map(str::parse::<u64>);
    Some((it.next()?.ok()?, it.next()?.ok()?))
}

impl Tail {
    pub fn new(path: &Path, state_dir: &Path, sensor: &str) -> Tail {
        let state_file = state_dir.join(format!("{sensor}.offset"));
        let (inode, read_at) = read_state(&state_file).unwrap_or((0, 0));
        Tail {
            path: path.to_path_buf(),
            state_file,
            inode,
            read_at,
            held: Vec::new(),
        }
    }

    /// The offset every written event covers.
    pub fn committed(&self) -> u64 {
        self.held.first().copied().unwrap_or(self.read_at)
    }

    fn save(&self) -> Result<()> {
        let tmp = self.state_file.with_extension("offset.tmp");
        fs::write(&tmp, format!("{} {}\n", self.inode, self.committed()))
            .with_context(|| format!("write {}", tmp.display()))?;
        fs::rename(&tmp, &self.state_file)
            .with_context(|| format!("rename to {}", self.state_file.display()))
    }

    /// Reads what is new, translates it, and hands the events to `sink`
    /// before saving the offset. Returns the number of lines read; a poll that
    /// reads none flushes what the adapter holds.
    pub fn poll(
        &mut self,
        adapter: &mut dyn Adapter,
        ctx: &mut Ctx,
        sink: &mut dyn FnMut(&[Event]) -> Result<()>,
    ) -> Result<usize> {
        let meta = match fs::metadata(&self.path) {
            Ok(m) => m,
            Err(_) => return Ok(0),
        };
        if meta.ino() != self.inode || meta.len() < self.read_at {
            sink(&adapter.flush(ctx))?;
            self.inode = meta.ino();
            self.read_at = 0;
            self.held.clear();
        }
        let mut buf = Vec::new();
        if meta.len() > self.read_at {
            let mut f = fs::File::open(&self.path)
                .with_context(|| format!("open {}", self.path.display()))?;
            f.seek(SeekFrom::Start(self.read_at))?;
            f.take(CHUNK as u64).read_to_end(&mut buf)?;
        }
        let mut consumed = match buf.iter().rposition(|b| *b == b'\n') {
            Some(p) => p + 1,
            None => 0,
        };
        if consumed == 0 && buf.len() == CHUNK {
            // A line longer than a chunk is read as one line, cut there.
            consumed = CHUNK;
        }
        let mut events = Vec::new();
        let mut lines = 0;
        let mut start = 0usize;
        while start < consumed {
            let end = buf[start..consumed]
                .iter()
                .position(|b| *b == b'\n')
                .map_or(consumed, |p| start + p);
            self.held.push(self.read_at + start as u64);
            let line = String::from_utf8_lossy(&buf[start..end]);
            events.extend(adapter.translate_line(&line, ctx));
            let keep = adapter.held_lines();
            if self.held.len() > keep {
                self.held.drain(..self.held.len() - keep);
            }
            lines += 1;
            start = end + 1;
        }
        self.read_at += consumed as u64;
        if lines == 0 {
            events.extend(adapter.flush(ctx));
            self.held.clear();
        }
        sink(&events)?;
        self.save()?;
        Ok(lines)
    }
}

/// Appends events to the output file, one JSON line each, and syncs it.
pub fn append(output: &Path, events: &[Event]) -> Result<()> {
    if events.is_empty() {
        return Ok(());
    }
    let mut text = String::new();
    for e in events {
        text.push_str(&e.to_line());
        text.push('\n');
    }
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(output)
        .with_context(|| format!("open {}", output.display()))?;
    f.write_all(text.as_bytes())?;
    f.sync_data()?;
    Ok(())
}
