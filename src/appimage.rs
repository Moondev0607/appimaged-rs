//! Reading metadata out of type 2 AppImages (an ELF runtime followed by a SquashFS image).

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::process::{Command, Stdio};

/// Returns the offset of the SquashFS image, which starts where the ELF runtime ends.
pub fn payload_offset(path: &Path) -> io::Result<u64> {
    let mut header = [0u8; 64];
    File::open(path)?.read_exact(&mut header)?;
    elf_size(&header).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "not an ELF file"))
}

/// The ELF size is the end of its section header table: `e_shoff + e_shentsize * e_shnum`.
fn elf_size(h: &[u8; 64]) -> Option<u64> {
    // Magic, then little-endian only.
    if &h[..4] != b"\x7fELF" || h[5] != 1 {
        return None;
    }
    let u16_at = |i: usize| u64::from(u16::from_le_bytes([h[i], h[i + 1]]));
    let (shoff, shentsize, shnum) = match h[4] {
        1 => (
            u64::from(u32::from_le_bytes(h[32..36].try_into().ok()?)),
            u16_at(46),
            u16_at(48),
        ),
        2 => (
            u64::from_le_bytes(h[40..48].try_into().ok()?),
            u16_at(58),
            u16_at(60),
        ),
        _ => return None,
    };
    shoff.checked_add(shentsize * shnum)
}

/// Reads the files matching `pattern` from the image, following symlinks.
pub fn read_file(path: &Path, offset: u64, pattern: &str) -> Option<Vec<u8>> {
    let output = Command::new("unsquashfs")
        .arg("-o")
        .arg(offset.to_string())
        .arg("-cat")
        .arg(path)
        .arg(pattern)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    (output.status.success() && !output.stdout.is_empty()).then_some(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_size_of_64_bit_elf() {
        let mut h = [0u8; 64];
        h[..6].copy_from_slice(b"\x7fELF\x02\x01");
        h[40..48].copy_from_slice(&1000u64.to_le_bytes());
        h[58..60].copy_from_slice(&64u16.to_le_bytes());
        h[60..62].copy_from_slice(&3u16.to_le_bytes());
        assert_eq!(elf_size(&h), Some(1192));
    }

    #[test]
    fn rejects_non_elf() {
        assert_eq!(elf_size(&[0u8; 64]), None);
    }
}
