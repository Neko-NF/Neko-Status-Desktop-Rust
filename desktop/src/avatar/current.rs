//! Keep a change detector for any received avatar, but only decode the
//! small RGBA PNGs produced by Neko. An external URL is never dereferenced.
use super::{Cursor, Engine, MAX_PNG, PREFIX, SIDE, STANDARD, Zeroizing};
use sha2::{Digest, Sha256};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Stamp {
    Unknown,
    Empty,
    Set([u8; 32]),
}

impl Stamp {
    pub fn value(data: &str) -> Self {
        Self::Set(Sha256::digest(data.as_bytes()).into())
    }
}

#[derive(Clone)]
pub struct Current {
    pub stamp: Stamp,
    pixels: Option<Arc<Zeroizing<Vec<u8>>>>,
}

impl Current {
    pub fn read(field: Option<Option<&str>>) -> Self {
        let (stamp, pixels) = match field {
            Some(None) => (Stamp::Empty, None),
            Some(Some(data)) if !data.is_empty() => (Stamp::value(data), png(data).map(Arc::new)),
            _ => (Stamp::Unknown, None),
        };
        Self { stamp, pixels }
    }

    pub fn pixels(&self) -> Option<Zeroizing<Vec<u8>>> {
        self.pixels.as_deref().cloned()
    }
}

fn png(data: &str) -> Option<Zeroizing<Vec<u8>>> {
    let body = data.strip_prefix(PREFIX)?;
    if body.len() > base64::encoded_len(MAX_PNG, true)? {
        return None;
    }
    let mut raw = Zeroizing::new(vec![0; MAX_PNG]);
    let n = STANDARD.decode_slice(body, &mut raw).ok()?;
    let mut decoder = png::Decoder::new(Cursor::new(&raw[..n]));
    decoder.set_limits(png::Limits {
        bytes: 2 * 1024 * 1024,
    });
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    let header = decoder.read_header_info().ok()?;
    if header.width != SIDE
        || header.height != SIDE
        || header.color_type != png::ColorType::Rgba
        || header.bit_depth != png::BitDepth::Eight
    {
        return None;
    }
    let mut reader = decoder.read_info().ok()?;
    let len = (SIDE * SIDE * 4) as usize;
    if reader.info().animation_control.is_some() || reader.output_buffer_size()? != len {
        return None;
    }
    let mut pixels = Zeroizing::new(vec![0; len]);
    let frame = reader.next_frame(&mut pixels).ok()?;
    if frame.width != SIDE || frame.height != SIDE || frame.buffer_size() != len {
        return None;
    }
    reader.finish().ok()?;
    for p in pixels.as_chunks_mut::<4>().0 {
        if p[3] == 0 {
            *p = [0; 4];
        } else {
            p.swap(0, 2);
        }
    }
    Some(pixels)
}
