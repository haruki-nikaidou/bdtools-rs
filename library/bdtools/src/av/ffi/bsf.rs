//! Bitstream filters.

#![allow(unsafe_code)]

use std::ptr;

use ffmpeg_next::codec::packet::{Mut, Ref};
use ffmpeg_next::ffi as sys;
use ffmpeg_next::{Packet, codec};

use super::{bytes, c_string, check, error, error_text, text};
use crate::error::Error;

/// A bitstream filter: packets go in with [`send`](Self::send) and come out of
/// [`receive`](Self::receive).
pub struct Bsf {
    /// Never null, owned.
    context: *mut sys::AVBSFContext,
    /// The extradata that came with a packet.
    new_extradata: Option<Vec<u8>>,
}

impl Bsf {
    /// Makes the filter `name` with options in the form `key=value:key=value`, for packets of a
    /// stream with these parameters and this time base.
    pub fn new(
        name: &str,
        args: Option<&str>,
        parameters: &codec::Parameters,
        time_base: (i32, i32),
    ) -> Result<Self, Error> {
        let c_name = c_string(name)?;
        let mut context = ptr::null_mut();
        // SAFETY: the filter is a static object. When the allocation fails, `context` holds
        // nothing to free.
        unsafe {
            let filter = sys::av_bsf_get_by_name(c_name.as_ptr());
            if filter.is_null() {
                let text = error_text(sys::AVERROR_BSF_NOT_FOUND);
                return Err(Error::Av(format!("{text}: {name}")));
            }
            check(sys::av_bsf_alloc(filter, &mut context))?;
        }
        // From here on dropping `bsf` frees the context.
        let mut bsf = Self {
            context,
            new_extradata: None,
        };
        // SAFETY: the context is valid and has allocated input parameters. The parameters are
        // copied, extradata included.
        unsafe {
            if parameters.as_ptr().is_null() {
                return Err(error(sys::AVERROR(ffmpeg_next::error::EINVAL)));
            }
            check(sys::avcodec_parameters_copy(
                (*context).par_in,
                parameters.as_ptr(),
            ))?;
            (*context).time_base_in = sys::AVRational {
                num: time_base.0,
                den: time_base.1,
            };
        }
        if let Some(args) = args {
            bsf.set_options(args)?;
        }
        // SAFETY: the context is valid and is initialized once.
        check(unsafe { sys::av_bsf_init(bsf.context) })?;
        Ok(bsf)
    }

    fn set_options(&mut self, args: &str) -> Result<(), Error> {
        let args = c_string(args)?;
        let mut options = ptr::null_mut();
        // SAFETY: the context is valid and starts with its class, as the option functions need.
        // `options` is null or a dictionary this function owns: the calls replace it but never
        // free it without setting it anew, and it is freed at the end.
        unsafe {
            let mut result = check(sys::av_dict_parse_string(
                &mut options,
                args.as_ptr(),
                c"=".as_ptr(),
                c":".as_ptr(),
                0,
            ));
            if result.is_ok() {
                result = check(sys::av_opt_set_dict2(
                    self.context.cast(),
                    &mut options,
                    sys::AV_OPT_SEARCH_CHILDREN,
                ));
            }
            // What is left was not recognized.
            let unknown = sys::av_dict_iterate(options, ptr::null());
            if result.is_ok() && !unknown.is_null() {
                let key = text((*unknown).key).unwrap_or_default();
                let message = error_text(sys::AVERROR_OPTION_NOT_FOUND);
                result = Err(Error::Av(format!("{message}: {key}")));
            }
            sys::av_dict_free(&mut options);
            result.map(drop)
        }
    }

    /// Gives the filter a packet, or `None` at the end of the stream. The filter gets its own
    /// reference to the data.
    ///
    /// After each call, [`receive`](Self::receive) must be called until it returns `None`:
    /// a filter that still holds a packet refuses the next one.
    pub fn send(&mut self, packet: Option<&Packet>) -> Result<(), Error> {
        // SAFETY: the context is initialized. `reference` is a valid empty packet that becomes a
        // new reference to the data. The filter moves the data out of it, or leaves it when the
        // call fails; what it holds then is freed when it is dropped.
        unsafe {
            let Some(packet) = packet else {
                check(sys::av_bsf_send_packet(self.context, ptr::null_mut()))?;
                return Ok(());
            };
            let mut reference = Packet::empty();
            check(sys::av_packet_ref(reference.as_mut_ptr(), packet.as_ptr()))?;
            check(sys::av_bsf_send_packet(
                self.context,
                reference.as_mut_ptr(),
            ))?;
        }
        Ok(())
    }

    /// The next filtered packet. `None` when the filter needs another packet first, or when it
    /// has delivered everything after the end of the stream.
    pub fn receive(&mut self) -> Result<Option<Packet>, Error> {
        let mut packet = Packet::empty();
        // SAFETY: the context is initialized and the packet is valid and empty.
        let code = unsafe { sys::av_bsf_receive_packet(self.context, packet.as_mut_ptr()) };
        if code == sys::AVERROR(ffmpeg_next::error::EAGAIN) || code == sys::AVERROR_EOF {
            return Ok(None);
        }
        check(code)?;
        let mut size = 0;
        // SAFETY: the result is null or points to `size` bytes that belong to the packet.
        let extradata = unsafe {
            let data = sys::av_packet_get_side_data(
                packet.as_ptr(),
                sys::AVPacketSideDataType::AV_PKT_DATA_NEW_EXTRADATA,
                &mut size,
            );
            bytes(data, size)
        };
        if !extradata.is_empty() {
            self.new_extradata = Some(extradata);
        }
        Ok(Some(packet))
    }

    /// The extradata of the filtered stream. Some filters, such as `aac_adtstoasc`, only know it
    /// once the first packet has been received; until then it is empty.
    pub fn out_extradata(&self) -> Vec<u8> {
        if let Some(extradata) = &self.new_extradata {
            return extradata.clone();
        }
        // SAFETY: the context has output parameters, whose `extradata` has `extradata_size` bytes.
        unsafe {
            let par = (*self.context).par_out;
            bytes(
                (*par).extradata,
                usize::try_from((*par).extradata_size).unwrap_or(0),
            )
        }
    }
}

impl Drop for Bsf {
    fn drop(&mut self) {
        // SAFETY: the context is owned and is not used afterwards.
        unsafe { sys::av_bsf_free(&mut self.context) };
    }
}
