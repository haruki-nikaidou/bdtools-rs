//! Makes Blu-ray discs with every common codec in `target/test-discs`, for the tests that read
//! all discs they find there.

mod common;

use std::fs;

use bdinfo::disc::DiscStructure;
use common::{OUT, media, media_dir, text_file, tool};

/// Encodes a stream of `seconds` with ffmpeg to the file `name`.
fn encode(name: &str, source: &str, seconds: u32, options: &str) {
    let source = format!("{source}:duration={seconds}");
    let mut args = vec![
        "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", &source,
    ];
    args.extend(options.split_whitespace());
    args.extend(["-strict", "-2", OUT]);
    media(name, "ffmpeg", &args);
}

/// Makes a disc from the lines of a description for tsMuxeR and checks that it can be read.
fn author(name: &str, description: &str) {
    // The description names the streams without a path, so tsMuxeR runs beside them.
    let description = text_file(&format!("{name}.meta"), description);
    let discs = media_dir().with_file_name("test-discs");
    fs::create_dir_all(&discs).expect("create the directory of the discs");
    let disc = discs.join(name);
    if disc.exists() {
        fs::remove_dir_all(&disc).expect("remove the old disc");
    }
    let output = std::process::Command::new(tool("tsMuxeR"))
        .args([&description, &disc])
        .current_dir(media_dir())
        .output()
        .expect("run tsMuxeR");
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let disc = DiscStructure::open(&disc).expect("a disc");
    let names = disc.playlist_names().expect("playlists");
    let playlist = disc.playlist(&names[0]).expect("a playlist");
    assert!(playlist.items.len() > 1, "the clip is not split");
}

#[test]
#[ignore = "needs tsMuxeR"]
fn generate_test_discs() {
    let picture = "testsrc2=size=1920x1080:rate=24000/1001";
    let avc = "-pix_fmt yuv420p -c:v libx264 -preset ultrafast -g 24 -bf 2";
    encode("disc-video.h264", picture, 8, avc);
    // The primaries and the white point of BT.2020 in units of 0.00002.
    let hevc = "-pix_fmt yuv420p10le -c:v libx265 -preset ultrafast -x265-params \
        log-level=none:keyint=24:hdr10=1:repeat-headers=1:colorprim=bt2020:\
        transfer=smpte2084:colormatrix=bt2020nc:\
        master-display=G(8500,39850)B(6550,2300)R(35400,14600)WP(15635,16450)L(10000000,1):\
        max-cll=1000,400";
    let picture = "testsrc2=size=3840x2160:rate=24000/1001";
    encode("disc-video.hevc", picture, 4, hevc);
    let sound = "sine=frequency=440:sample_rate=48000";
    for (name, options) in [
        ("disc-audio.ac3", "-ac 2 -c:a ac3"),
        ("disc-audio.eac3", "-ac 2 -c:a eac3"),
        ("disc-audio.dts", "-ac 2 -c:a dca"),
        ("disc-audio.thd", "-ac 2 -c:a truehd"),
        ("disc-audio.wav", "-ac 2 -c:a pcm_s16le"),
    ] {
        encode(name, sound, 8, options);
    }

    author(
        "hd",
        "MUXOPT --blu-ray --custom-chapters=00:00:00.000;00:00:03.000;00:00:06.000 \
         --split-duration=4\n\
         V_MPEG4/ISO/AVC, disc-video.h264, fps=23.976, lang=eng\n\
         A_AC3, disc-audio.ac3, lang=eng\n\
         A_AC3, disc-audio.eac3, lang=jpn\n\
         A_DTS, disc-audio.dts, lang=deu\n\
         A_AC3, disc-audio.thd, lang=fra\n\
         A_LPCM, disc-audio.wav, lang=spa\n",
    );
    author(
        "uhd",
        "MUXOPT --blu-ray-v3 --custom-chapters=00:00:00.000;00:00:02.000 --split-duration=2\n\
         V_MPEGH/ISO/HEVC, disc-video.hevc, fps=23.976, lang=eng\n\
         A_AC3, disc-audio.ac3, lang=eng\n",
    );
}
