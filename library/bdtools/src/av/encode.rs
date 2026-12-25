//! Encoding of video and audio.

use ffmpeg_next::codec::{self, Capabilities, encoder};
use ffmpeg_next::{Codec, Error as AvError, Frame, Packet, media};

use super::ffi::{self, EncoderSettings};
use super::stream_info::AvStreamInfo;
use crate::error::Error;

/// Finds an encoder by its name.
pub fn find_encoder(name: &str, medium: media::Type) -> Result<Codec, Error> {
    // A name with a NUL cannot be looked up.
    let codec = (!name.contains('\0'))
        .then(|| encoder::find_by_name(name))
        .flatten()
        .ok_or_else(|| Error::Invalid(format!("unknown encoder '{name}'")))?;
    let kind = match medium {
        media::Type::Video => "video",
        media::Type::Audio => "audio",
        _ => {
            return Err(Error::Unsupported(
                "encoding anything but video and audio".into(),
            ));
        }
    };
    if codec.medium() != medium {
        return Err(Error::Invalid(format!("'{name}' does not encode {kind}")));
    }
    Ok(codec)
}

/// An encoder: frames go in with [`send`](Self::send), packets come out of
/// [`receive`](Self::receive).
pub struct Encoder {
    encoder: encoder::Encoder,
    codec: Codec,
}

impl Encoder {
    /// Opens an encoder with options of the user, which win over `settings`. With 0 threads
    /// libavcodec chooses their number.
    pub fn new(
        codec: Codec,
        settings: &EncoderSettings,
        options: &[(String, String)],
        bit_rate: Option<u64>,
        threads: u32,
    ) -> Result<Self, Error> {
        check_format(codec, settings)?;
        let context = ffi::open_encoder(codec, settings, options, bit_rate, threads).map_err(
            |err| match err {
                Error::Av(message) | Error::Invalid(message) => {
                    let format = describe(settings);
                    let name = codec.name();
                    Error::Invalid(format!(
                        "cannot open the encoder '{name}' for {format}: {message}"
                    ))
                }
                err => err,
            },
        )?;
        Ok(Self {
            encoder: context.encoder(),
            codec,
        })
    }

    /// The unit of the times of frames and packets.
    pub fn time_base(&self) -> (i32, i32) {
        let time_base = self.encoder.time_base();
        (time_base.numerator(), time_base.denominator())
    }

    /// The number of samples that every frame but the last must have; `None` when any will do.
    pub fn frame_size(&self) -> Option<u32> {
        let any = self
            .codec
            .capabilities()
            .contains(Capabilities::VARIABLE_FRAME_SIZE);
        Some(self.info().frame_size).filter(|&size| size > 0 && !any)
    }

    /// Describes the encoded stream, with its headers as extradata.
    pub fn info(&self) -> AvStreamInfo {
        let context: &codec::Context = &self.encoder;
        ffi::encoder_info(context, self.time_base())
    }

    /// Gives the encoder a frame, or `None` at the end. After each call,
    /// [`receive`](Self::receive) must be called until it returns `None`.
    pub fn send(&mut self, frame: Option<&Frame>) -> Result<(), Error> {
        match frame {
            Some(frame) => self.encoder.send_frame(frame)?,
            None => self.encoder.send_eof()?,
        }
        Ok(())
    }

    /// The next packet; `None` when the encoder needs more or has delivered everything.
    pub fn receive(&mut self) -> Result<Option<Packet>, Error> {
        let mut packet = Packet::empty();
        match self.encoder.receive_packet(&mut packet) {
            Ok(()) => Ok(Some(packet)),
            Err(AvError::Eof) => Ok(None),
            Err(AvError::Other { errno }) if errno == ffmpeg_next::error::EAGAIN => Ok(None),
            Err(err) => Err(err.into()),
        }
    }
}

/// Refuses a pixel format the encoder does not take: its own message would not say why.
fn check_format(codec: Codec, settings: &EncoderSettings) -> Result<(), Error> {
    let EncoderSettings::Video(video) = settings else {
        return Ok(());
    };
    let supported = ffi::supported_pixel_formats(codec);
    if supported.is_empty() || supported.contains(&video.format) {
        return Ok(());
    }
    let names: Vec<String> = supported
        .into_iter()
        .filter_map(ffi::pixel_format_name)
        .collect();
    Err(Error::Invalid(format!(
        "the encoder '{}' does not take the pixel format {}; choose one of {}",
        codec.name(),
        ffi::pixel_format_name(video.format).unwrap_or_default(),
        names.join(", ")
    )))
}

fn describe(settings: &EncoderSettings) -> String {
    match settings {
        EncoderSettings::Video(video) => {
            let format = ffi::pixel_format_name(video.format).unwrap_or_default();
            format!("{format} {}x{}", video.width, video.height)
        }
        EncoderSettings::Audio(audio) => {
            let format = ffi::sample_format_name(audio.format).unwrap_or_default();
            format!("{format} {} Hz {}", audio.sample_rate, audio.layout)
        }
    }
}
