//! Consume only the existing GPUI rehearsal zip and its verified unpacking.
//! No entry is ever extracted or used as a filesystem path here.
use crate::{Build, FILES, Result, digest, fail, hex, regular, require, version};
use flate2::bufread::DeflateDecoder;
use rawzip::{CompressionMethod, ZipArchive};
use std::{
    io::{self, Read},
    path::Path,
};

const ZIP: &str = "Neko-Status-Desktop-Rust-windows-x64.zip";

pub fn tag(dir: &Path) -> Result<String> {
    super::members(dir, [ZIP, "NOTES.md", "VERSION"])?;
    let raw = String::from_utf8(regular(&dir.join("VERSION"), 120)?)
        .map_err(|_| fail("invalid VERSION"))?;
    let tag = raw
        .strip_suffix("\r\n")
        .or_else(|| raw.strip_suffix('\n'))
        .unwrap_or(&raw);
    require(
        version(tag).is_some(),
        "only vX.Y.Z-dev.N development rehearsals are permitted",
    )?;
    Ok(tag.to_owned())
}

pub fn verify(dir: &Path, expected: &str, b: &Build) -> Result<()> {
    let bytes = regular(&dir.join(ZIP), 127 * 1024 * 1024 - 1)?;
    require(
        hex(&digest(&bytes[..])?) == expected,
        "archive digest differs from candidate.ps1",
    )?;
    verify_entries(&bytes, b)?;
    require(
        regular(&dir.join("NOTES.md"), 60000)? == b.payload[4],
        "notes outside the ZIP differ",
    )?;
    Ok(())
}

fn verify_entries(bytes: &[u8], b: &Build) -> Result<()> {
    let archive = ZipArchive::from_slice(bytes).map_err(io::Error::other)?;
    require(
        archive.entries_hint() == FILES.len() as u64
            && archive.end_offset() == bytes.len() as u64
            && archive.comment().as_bytes().is_empty(),
        "unexpected ZIP layout",
    )?;
    let mut entries = archive.entries();
    let mut next = 0u64;
    for (index, (_, _, name)) in FILES.iter().enumerate() {
        let entry = entries
            .next_entry()
            .map_err(io::Error::other)?
            .ok_or_else(|| fail("missing ZIP member"))?;
        let size = b.payload[index].len() as u64;
        require(
            entry.file_path().as_bytes() == name.as_bytes()
                && entry.uncompressed_size_hint() == size
                && !entry.is_dir()
                && !entry.mode().is_symlink()
                && !entry.flags().is_encrypted()
                && entry.local_header_offset() == next,
            "unexpected ZIP member",
        )?;
        let local = archive
            .get_entry(entry.wayfinder())
            .map_err(io::Error::other)?;
        let header = local.local_header();
        require(
            header.file_path().as_bytes() == name.as_bytes()
                && header.compression_method() == entry.compression_method()
                && !header.flags().is_encrypted()
                && header.crc32() == entry.crc32()
                && header.compressed_size_hint() == entry.compressed_size_hint()
                && header.uncompressed_size_hint() == size,
            "local ZIP header differs",
        )?;
        // candidate.ps1 writes to a seekable file. Reject extra preambles,
        // trailing data, overlapping members and streaming descriptors.
        let data = local.data();
        next = (data.as_ptr_range().end.addr() - bytes.as_ptr().addr()) as u64;
        let read: Box<dyn Read> = match entry.compression_method() {
            CompressionMethod::STORE => Box::new(data),
            CompressionMethod::DEFLATE => Box::new(DeflateDecoder::new(data)),
            _ => return Err(fail("unsupported compression method")),
        };
        require(
            digest(local.verifying_reader(read).take(size + 1))? == b.hashes[index],
            "ZIP and unpacked bytes differ",
        )?;
    }
    require(
        entries.next_entry().map_err(io::Error::other)?.is_none()
            && archive.directory_offset() == next,
        "extra ZIP member",
    )
}
