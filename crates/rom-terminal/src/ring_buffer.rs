//! Byte-bounded scrollback ring buffer with monotonic stream offsets.

use bytes::Bytes;

/// Default scrollback capacity: 1 MiB of raw terminal output bytes.
pub const DEFAULT_SCROLLBACK_CAPACITY: usize = 1024 * 1024;
/// Maximum raw bytes included in a single terminal replay snapshot (64 KiB).
pub const MAX_REPLAY_BYTES: usize = 64 * 1024;

/// Caps raw replay bytes to at most `max_bytes` from the tail and decodes UTF-8 cleanly
/// without leaving a leading U+FFFD when a multi-byte character was cut at the boundary.
#[must_use]
pub fn cap_replay_utf8(bytes: &[u8], max_bytes: usize) -> String {
    if bytes.is_empty() || max_bytes == 0 {
        return String::new();
    }
    let tail = if bytes.len() > max_bytes {
        &bytes[bytes.len() - max_bytes..]
    } else {
        bytes
    };
    let mut start = 0;
    while start < tail.len() && (tail[start] & 0b1100_0000) == 0b1000_0000 {
        start += 1;
    }
    if start == tail.len() {
        return String::new();
    }
    String::from_utf8_lossy(&tail[start..]).into_owned()
}

/// Byte-bounded circular buffer storing raw terminal output.
///
/// The buffer tracks a monotonic byte stream: `end_offset` counts every byte ever
/// appended, while `start_offset` points at the first byte still retained. Bytes
/// evicted by the capacity bound (or dropped by [`ScrollbackRingBuffer::clear`])
/// are accounted in `dropped_bytes`, so consumers can detect gaps between the
/// stream position and the retained window.
///
/// Appends larger than the whole capacity retain only the tail of the append;
/// the skipped prefix still advances `end_offset`.
#[derive(Debug)]
pub struct ScrollbackRingBuffer {
    capacity: usize,
    buf: Vec<u8>,
    /// Physical index of the first retained byte inside `buf`.
    head: usize,
    /// Number of bytes currently retained (`<= capacity`).
    len: usize,
    start_offset: u64,
    end_offset: u64,
    dropped_bytes: u64,
}

impl ScrollbackRingBuffer {
    /// Creates a ring buffer with the default 1 MiB capacity.
    #[must_use]
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_SCROLLBACK_CAPACITY)
    }

    /// Creates a ring buffer with an explicit capacity in bytes.
    ///
    /// A capacity of zero degenerates to a pass-through accounting buffer that
    /// retains nothing but still advances offsets.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            capacity,
            // The storage is indexed directly, so it is always `capacity` bytes
            // long; `len` (not the vector length) tracks the retained window.
            buf: vec![0u8; capacity],
            head: 0,
            len: 0,
            start_offset: 0,
            end_offset: 0,
            dropped_bytes: 0,
        }
    }

    /// Capacity in bytes.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Number of bytes currently retained.
    #[must_use]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether nothing is currently retained.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Stream offset of the first retained byte.
    #[must_use]
    pub fn start_offset(&self) -> u64 {
        self.start_offset
    }

    /// Stream offset just past the last appended byte (total bytes ever seen).
    #[must_use]
    pub fn end_offset(&self) -> u64 {
        self.end_offset
    }

    /// Bytes lost to capacity eviction or [`ScrollbackRingBuffer::clear`].
    #[must_use]
    pub fn dropped_bytes(&self) -> u64 {
        self.dropped_bytes
    }

    /// Appends raw output bytes, evicting the oldest retained bytes to stay
    /// within capacity.
    ///
    /// Returns the stream offset of the first byte of `data` (the value
    /// `end_offset` had before this call), so callers can stamp chunks with
    /// their position in the monotonic stream.
    pub fn append(&mut self, data: &[u8]) -> u64 {
        let chunk_start = self.end_offset;
        if data.is_empty() {
            return chunk_start;
        }

        // `end_offset` counts every byte ever appended, even the prefix of an
        // append that was too large to retain any of.
        let total = data.len();
        let mut data = data;
        if data.len() > self.capacity {
            let skipped = data.len() - self.capacity;
            self.dropped_bytes += skipped as u64;
            data = &data[skipped..];
        }

        let evicted = (self.len + data.len()).saturating_sub(self.capacity);
        if evicted > 0 {
            self.dropped_bytes += evicted as u64;
            self.head = (self.head + evicted) % self.capacity.max(1);
            self.len -= evicted;
        }

        if !data.is_empty() {
            let tail_index = (self.head + self.len) % self.capacity.max(1);
            let first = data.len().min(self.capacity - tail_index);
            self.buf[tail_index..tail_index + first].copy_from_slice(&data[..first]);
            if first < data.len() {
                let rest = data.len() - first;
                self.buf[..rest].copy_from_slice(&data[first..]);
            }
            self.len += data.len();
        }

        self.end_offset += total as u64;
        self.start_offset = self.end_offset - self.len as u64;
        chunk_start
    }

    /// Returns the retained raw bytes as one contiguous snapshot.
    #[must_use]
    pub fn snapshot_bytes(&self) -> Bytes {
        if self.len == 0 {
            return Bytes::new();
        }
        let head = self.head;
        let len = self.len;
        let capacity = self.capacity.max(1);
        let mut out = Vec::with_capacity(len);
        if head + len <= capacity {
            out.extend_from_slice(&self.buf[head..head + len]);
        } else {
            let first = capacity - head;
            out.extend_from_slice(&self.buf[head..head + first]);
            out.extend_from_slice(&self.buf[..len - first]);
        }
        Bytes::from(out)
    }

    /// Returns the retained bytes as UTF-8 text, trimmed to a character
    /// boundary at the start and decoded lossily elsewhere.
    ///
    /// Capacity eviction can cut a multi-byte character in half at the front of
    /// the window; the leading continuation bytes are skipped so the text does
    /// not begin with a spurious U+FFFD.
    #[must_use]
    pub fn snapshot_utf8_lossy(&self) -> String {
        let bytes = self.snapshot_bytes();
        cap_replay_utf8(&bytes, bytes.len())
    }

    /// Returns at most the trailing `max_bytes` of retained scrollback decoded cleanly on a UTF-8
    /// character boundary, bounding replay snapshots sent to reconnecting clients.
    #[must_use]
    pub fn snapshot_utf8_capped(&self, max_bytes: usize) -> String {
        let bytes = self.snapshot_bytes();
        cap_replay_utf8(&bytes, max_bytes)
    }

    /// Drops all retained bytes.
    ///
    /// Offsets stay monotonic: `start_offset` moves up to `end_offset`, so new
    /// output continues the same stream positions, and every dropped byte is
    /// added to `dropped_bytes`.
    pub fn clear(&mut self) {
        self.dropped_bytes += self.len as u64;
        self.len = 0;
        self.head = 0;
        self.start_offset = self.end_offset;
    }
}

impl Default for ScrollbackRingBuffer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_snapshot_caps_cleanly_on_utf8_boundaries() {
        let mut ring = ScrollbackRingBuffer::new();
        let repeated = "caf\u{e9}-\u{1f680}-line\n".repeat(10_000);
        ring.append(repeated.as_bytes());
        assert!(ring.len() > MAX_REPLAY_BYTES);

        let replay = ring.snapshot_utf8_capped(MAX_REPLAY_BYTES);
        assert!(replay.len() <= MAX_REPLAY_BYTES);
        assert!(!replay.starts_with('\u{fffd}'));
        assert!(repeated.ends_with(&replay));

        // Cutting directly through a 4-byte emoji drops its partial lead without U+FFFD.
        let emoji = "a\u{1f680}b".as_bytes();
        let cut = cap_replay_utf8(emoji, 3);
        assert_eq!(cut, "b");
    }
}
