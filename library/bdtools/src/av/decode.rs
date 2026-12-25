//! Decoding of video and audio.

use ffmpeg_next::codec::{self, decoder};
use ffmpeg_next::{Error as AvError, Frame, Packet};

use super::ffi;
use crate::error::Error;

/// A decoder: packets go in with [`send`](Self::send), frames come out of
/// [`receive`](Self::receive).
///
/// Damaged packets are skipped, as every player does, and counted.
pub struct Decoder {
    decoder: decoder::Opened,
    damaged: u64,
}

impl Decoder {
    /// Opens the default decoder for a stream whose packets have times in `time_base`. With 0
    /// threads libavcodec chooses their number.
    pub fn new(
        parameters: codec::Parameters,
        time_base: (i32, i32),
        threads: u32,
    ) -> Result<Self, Error> {
        let id = parameters.id();
        let codec = decoder::find(id).ok_or_else(|| {
            Error::Unsupported(format!("no decoder for {}", ffi::codec_long_name(id)))
        })?;
        let mut context = codec::Context::from_parameters(parameters)?;
        ffi::set_threads(&mut context, threads);
        let mut decoder = context.decoder();
        // Needed to cut the samples that a container marks as not to be played.
        decoder.set_packet_time_base(time_base);
        Ok(Self {
            decoder: decoder.open_as(codec)?,
            damaged: 0,
        })
    }

    /// Gives the decoder a packet, or `None` at the end of the stream. After each call,
    /// [`receive`](Self::receive) must be called until it returns `None`.
    pub fn send(&mut self, packet: Option<&Packet>) -> Result<(), Error> {
        let result = match packet {
            Some(packet) => self.decoder.send_packet(packet),
            None => self.decoder.send_eof(),
        };
        match result {
            Err(AvError::InvalidData) => {
                self.damaged += 1;
                Ok(())
            }
            result => Ok(result?),
        }
    }

    /// The next frame; `None` when the decoder needs another packet or has delivered everything.
    pub fn receive(&mut self) -> Result<Option<Frame>, Error> {
        loop {
            let mut frame = ffi::empty_frame();
            match self.decoder.receive_frame(&mut frame) {
                Ok(()) => return Ok(Some(frame)),
                Err(AvError::InvalidData) => self.damaged += 1,
                Err(AvError::Eof) => return Ok(None),
                Err(AvError::Other { errno }) if errno == ffmpeg_next::error::EAGAIN => {
                    return Ok(None);
                }
                Err(err) => return Err(err.into()),
            }
        }
    }

    /// How many errors in the stream were skipped.
    pub fn damaged(&self) -> u64 {
        self.damaged
    }
}
