//! Builders for descriptors and images. A descriptor fills one sector.

/// The sector size of every built image.
pub(super) const SECTOR: usize = 2048;

/// Overwrites the bytes from `offset` on.
pub(super) fn put(buf: &mut [u8], offset: usize, data: &[u8]) {
    buf[offset..offset + data.len()].copy_from_slice(data);
}

/// Corrects the checksum of the tag at `offset`.
pub(super) fn fix_tag(buf: &mut [u8], offset: usize) {
    let tag = &mut buf[offset..offset + 16];
    tag[4] = 0;
    tag[4] = tag.iter().fold(0, |sum, &byte| sum.wrapping_add(byte));
}

fn tagged(identifier: u16, len: usize) -> Vec<u8> {
    let mut buf = vec![0; len];
    put(&mut buf, 0, &identifier.to_le_bytes());
    put(&mut buf, 2, &3_u16.to_le_bytes());
    fix_tag(&mut buf, 0);
    buf
}

/// An otherwise empty descriptor.
pub(super) fn descriptor(identifier: u16) -> Vec<u8> {
    tagged(identifier, SECTOR)
}

/// A `short_ad`; `kind` is the extent type.
pub(super) fn sad(kind: u32, len: u32, block: u32) -> Vec<u8> {
    [(kind << 30 | len).to_le_bytes(), block.to_le_bytes()].concat()
}

/// A `long_ad`.
pub(super) fn lad(kind: u32, len: u32, block: u32, partition: u16) -> Vec<u8> {
    let mut ad = sad(kind, len, block);
    ad.extend(partition.to_le_bytes());
    ad.extend([0; 6]);
    ad
}

/// A file entry (261) or extended file entry (266) with the ICB `flags` and the
/// allocation descriptors or embedded data `ad`.
pub(super) fn fe(identifier: u16, file_type: u8, flags: u16, length: u64, ad: &[u8]) -> Vec<u8> {
    let mut buf = descriptor(identifier);
    put(&mut buf, 20, &4_u16.to_le_bytes());
    put(&mut buf, 27, &[file_type]);
    put(&mut buf, 34, &flags.to_le_bytes());
    put(&mut buf, 56, &length.to_le_bytes());
    let area = if identifier == 266 { 216 } else { 176 };
    put(&mut buf, area - 4, &(ad.len() as u32).to_le_bytes());
    put(&mut buf, area, ad);
    buf
}

/// A file identifier descriptor with a Latin-1 name.
pub(super) fn fid(characteristics: u8, name: &str, block: u32, partition: u16) -> Vec<u8> {
    let mut cs0 = Vec::new();
    if !name.is_empty() {
        cs0.push(8);
        cs0.extend(name.as_bytes());
    }
    fid_bytes(characteristics, &cs0, 0, block, partition)
}

/// A file identifier descriptor with an encoded name behind `implementation_use`
/// zero bytes.
pub(super) fn fid_bytes(
    characteristics: u8,
    name: &[u8],
    implementation_use: u16,
    block: u32,
    partition: u16,
) -> Vec<u8> {
    let name_start = 38 + usize::from(implementation_use);
    let mut buf = tagged(257, (name_start + name.len()).next_multiple_of(4));
    put(&mut buf, 18, &[characteristics, name.len() as u8]);
    put(&mut buf, 20, &lad(0, 0x800, block, partition));
    put(&mut buf, 36, &implementation_use.to_le_bytes());
    put(&mut buf, name_start, name);
    buf
}

/// An allocation extent descriptor that holds `ads`.
pub(super) fn aed(ads: &[u8]) -> Vec<u8> {
    let mut buf = tagged(258, 24 + ads.len());
    put(&mut buf, 20, &(ads.len() as u32).to_le_bytes());
    put(&mut buf, 24, ads);
    buf
}
