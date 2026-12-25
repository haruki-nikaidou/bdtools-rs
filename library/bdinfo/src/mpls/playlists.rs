//! Builders of synthetic playlists for tests.

/// One entry of a stream number table: a 9-byte entry block with the PID where
/// `entry_type` puts it, then the coding type and 4 bytes of coding info.
pub(crate) fn pl_stream(entry_type: u8, pid: u16, coding_type: u8, coding: [u8; 4]) -> Vec<u8> {
    let [high, low] = pid.to_be_bytes();
    let mut entry = vec![9, entry_type];
    match entry_type {
        1 => entry.extend_from_slice(&[high, low]),
        2 => entry.extend_from_slice(&[0, 0, high, low]),
        3 | 4 => entry.extend_from_slice(&[0, high, low]),
        _ => {}
    }
    entry.resize(10, 0);
    entry.push(5);
    entry.push(coding_type);
    entry.extend_from_slice(&coding);
    entry
}

/// The list of stream references behind a secondary stream's entry.
pub(crate) fn comb_info(refs: &[u8]) -> Vec<u8> {
    let mut list = vec![u8::try_from(refs.len()).unwrap(), 0];
    list.extend_from_slice(refs);
    list.resize(list.len().next_multiple_of(2), 0);
    list
}

/// A play item of an `M2TS` clip; see [`build_item_codec`].
pub(crate) fn build_item(
    name: &str,
    in_time: u32,
    out_time: u32,
    angles: Option<&[&str]>,
    counts: [u8; 7],
    stream_bytes: &[u8],
) -> Vec<u8> {
    build_item_codec(
        name,
        *b"M2TS",
        in_time,
        out_time,
        angles,
        counts,
        stream_bytes,
    )
}

/// A play item. `angles` are the clips beyond the first angle, `None` for an item
/// without angle table. `counts` are the first seven counts of the stream number
/// table and `stream_bytes` its entries.
pub(crate) fn build_item_codec(
    name: &str,
    codec: [u8; 4],
    in_time: u32,
    out_time: u32,
    angles: Option<&[&str]>,
    counts: [u8; 7],
    stream_bytes: &[u8],
) -> Vec<u8> {
    let mut body = clip(name, codec);
    body.push(0);
    body.push(if angles.is_some() { 0x10 } else { 0 });
    body.push(0); // STC identifier
    body.extend_from_slice(&in_time.to_be_bytes());
    body.extend_from_slice(&out_time.to_be_bytes());
    body.extend_from_slice(&[0; 12]);
    if let Some(angles) = angles {
        body.push(u8::try_from(angles.len() + 1).unwrap());
        body.push(0);
        for angle in angles {
            body.extend(clip(angle, codec));
            body.push(0); // STC identifier
        }
    }
    body.extend_from_slice(&[0; 4]); // stream number table length, reserved
    body.extend_from_slice(&counts);
    body.extend_from_slice(&[0; 5]);
    body.extend_from_slice(stream_bytes);
    let mut item = u16::try_from(body.len()).unwrap().to_be_bytes().to_vec();
    item.extend_from_slice(&body);
    item
}

fn clip(name: &str, codec: [u8; 4]) -> Vec<u8> {
    let mut clip = name.as_bytes().to_vec();
    clip.resize(5, 0);
    clip.extend_from_slice(&codec);
    clip
}

/// An item of a sub-path.
pub(crate) fn sub_play_item(
    name: &str,
    in_time: u32,
    out_time: u32,
    sync_play_item: u16,
    sync_start_pts: u32,
) -> Vec<u8> {
    let mut body = clip(name, *b"M2TS");
    body.extend_from_slice(&[0, 0, 0, 2]); // flags: not seamless, one clip
    body.push(0); // STC identifier
    body.extend_from_slice(&in_time.to_be_bytes());
    body.extend_from_slice(&out_time.to_be_bytes());
    body.extend_from_slice(&sync_play_item.to_be_bytes());
    body.extend_from_slice(&sync_start_pts.to_be_bytes());
    let mut item = u16::try_from(body.len()).unwrap().to_be_bytes().to_vec();
    item.extend_from_slice(&body);
    item
}

/// A sub-path of `items` from [`sub_play_item`].
pub(crate) fn sub_path(kind: u8, is_repeat: bool, items: &[Vec<u8>]) -> Vec<u8> {
    let mut body = vec![0, kind, 0, u8::from(is_repeat), 0];
    body.push(u8::try_from(items.len()).unwrap());
    body.extend(items.concat());
    let mut path = u32::try_from(body.len()).unwrap().to_be_bytes().to_vec();
    path.extend_from_slice(&body);
    path
}

/// A mark; the stream it refers to and its duration are zero.
pub(crate) fn chapter_entry(kind: u8, play_item: u16, time: u32) -> Vec<u8> {
    let mut entry = vec![0, kind];
    entry.extend_from_slice(&play_item.to_be_bytes());
    entry.extend_from_slice(&time.to_be_bytes());
    entry.resize(14, 0);
    entry
}

/// A version 0300 playlist file without sub-paths.
pub(crate) fn build_mpls(misc_flags: u8, items: &[Vec<u8>], marks: &[Vec<u8>]) -> Vec<u8> {
    build_mpls_with_sub_paths(misc_flags, items, &[], marks)
}

/// A version 0300 playlist file with the playlist block at `0x3C` and the marks
/// behind it.
pub(crate) fn build_mpls_with_sub_paths(
    misc_flags: u8,
    items: &[Vec<u8>],
    sub_paths: &[Vec<u8>],
    marks: &[Vec<u8>],
) -> Vec<u8> {
    const PLAYLIST_OFFSET: usize = 0x3C;
    let count = |list: &[Vec<u8>]| u16::try_from(list.len()).unwrap().to_be_bytes();
    let offset = |value: usize| u32::try_from(value).unwrap().to_be_bytes();

    let mut playlist = vec![0; 6]; // length, reserved
    playlist.extend_from_slice(&count(items));
    playlist.extend_from_slice(&count(sub_paths));
    playlist.extend(items.concat());
    playlist.extend(sub_paths.concat());

    let mut file = b"MPLS0300".to_vec();
    file.extend_from_slice(&offset(PLAYLIST_OFFSET));
    file.extend_from_slice(&offset(PLAYLIST_OFFSET + playlist.len()));
    file.resize(0x38, 0);
    file.push(misc_flags);
    file.resize(PLAYLIST_OFFSET, 0);
    file.extend(playlist);
    file.extend_from_slice(&[0; 4]); // mark table length
    file.extend_from_slice(&count(marks));
    file.extend(marks.concat());
    file
}
