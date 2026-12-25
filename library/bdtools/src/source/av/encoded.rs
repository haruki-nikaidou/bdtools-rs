//! The way of the packets of a track that is encoded again.

use ffmpeg_next::{Packet, codec};

use super::super::transcode::Transcoder;
use super::convert;
use crate::av::stream_info::AvStreamInfo;
use crate::error::Error;
use crate::matroska::writer::Frame;
use crate::mux::options::EncodeSpec;
use crate::packetizer::{self, Packetizer, PacketizerOptions};

pub(super) struct EncodedStream {
    transcoder: Transcoder,
    /// `None` while the transcoder waits for HDR metadata.
    packetizer: Option<Box<dyn Packetizer>>,
}

impl EncodedStream {
    pub fn new(
        parameters: codec::Parameters,
        info: &AvStreamInfo,
        spec: &EncodeSpec,
    ) -> Result<Self, Error> {
        let transcoder = Transcoder::new(parameters, info, spec)?;
        // Also when it is too early, to find out whether there is one.
        let packetizer = create(&transcoder).map_err(|err| {
            Error::Invalid(format!(
                "the output of the encoder '{}' cannot be stored: {err}",
                spec.encoder
            ))
        })?;
        Ok(Self {
            packetizer: (!transcoder.awaits_hdr()).then_some(packetizer),
            transcoder,
        })
    }

    pub fn packetizer(&self) -> Option<&dyn Packetizer> {
        self.packetizer.as_deref()
    }

    /// Encodes a packet of the input, or ends the stream, and hands each frame that is finished
    /// with its time to `out`.
    pub fn push(
        &mut self,
        packet: Option<&Packet>,
        out: &mut dyn FnMut((i64, Frame)),
    ) -> Result<(), Error> {
        match packet {
            Some(packet) => self.transcoder.send(packet)?,
            None => self.transcoder.flush()?,
        }
        if self.packetizer.is_none() && !self.transcoder.awaits_hdr() {
            self.packetizer = Some(create(&self.transcoder)?);
        }
        // Nothing comes out of the encoder before the first picture.
        let Some(packetizer) = &mut self.packetizer else {
            return Ok(());
        };
        let time_base = self.transcoder.info().time_base;
        while let Some(encoded) = self.transcoder.receive() {
            packetizer.push(convert(&encoded, time_base))?;
        }
        if packet.is_none() {
            packetizer.flush()?;
        }
        std::iter::from_fn(|| packetizer.pop()).for_each(out);
        Ok(())
    }

    pub fn transcoder(&self) -> &Transcoder {
        &self.transcoder
    }
}

fn create(transcoder: &Transcoder) -> Result<Box<dyn Packetizer>, Error> {
    packetizer::create(transcoder.info(), &PacketizerOptions::default())
}
