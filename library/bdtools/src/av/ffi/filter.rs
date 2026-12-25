//! Filter graphs with one input and one output.

#![allow(unsafe_code)]

use std::ffi::{CStr, c_int};
use std::ptr;

use ffmpeg_next::Frame;
use ffmpeg_next::ffi as sys;

use super::{c_string, check, empty_frame, layout, ratio};
use crate::error::Error;

/// What goes through a graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphKind {
    Video,
    Audio,
}

impl GraphKind {
    /// The filters at both ends.
    fn ends(self) -> (&'static CStr, &'static CStr) {
        match self {
            Self::Video => (c"buffer", c"buffersink"),
            Self::Audio => (c"abuffer", c"abuffersink"),
        }
    }
}

/// The format of the pictures that leave a graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PictureOutput {
    pub width: u32,
    pub height: u32,
    /// An `AVPixelFormat`.
    pub format: i32,
    pub sar: (i32, i32),
    /// 0/1 when unknown.
    pub frame_rate: (i32, i32),
}

/// The format of the samples that leave a graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SampleOutput {
    /// An `AVSampleFormat`.
    pub format: i32,
    pub sample_rate: u32,
    pub layout: String,
}

/// A configured filter graph.
pub struct Graph {
    /// Never null, owned. It owns the two filters below.
    graph: *mut sys::AVFilterGraph,
    source: *mut sys::AVFilterContext,
    sink: *mut sys::AVFilterContext,
}

impl Graph {
    /// Makes a graph: a source with the options `source_args`, the filters of `chain` and a sink.
    pub fn new(
        kind: GraphKind,
        source_args: &str,
        chain: &str,
        threads: u32,
    ) -> Result<Self, Error> {
        let (source_filter, sink_filter) = kind.ends();
        let source_args = c_string(source_args)?;
        let chain = c_string(chain)?;
        // SAFETY: the graph is owned by `this` from the start, which frees it with its filters
        // whatever happens below. The filters are created in this graph from static definitions.
        unsafe {
            let graph = sys::avfilter_graph_alloc();
            assert!(!graph.is_null(), "out of memory");
            let mut this = Self {
                graph,
                source: ptr::null_mut(),
                sink: ptr::null_mut(),
            };
            (*graph).nb_threads = c_int::try_from(threads).unwrap_or(0);
            check(sys::avfilter_graph_create_filter(
                &mut this.source,
                sys::avfilter_get_by_name(source_filter.as_ptr()),
                c"in".as_ptr(),
                source_args.as_ptr(),
                ptr::null_mut(),
                graph,
            ))?;
            check(sys::avfilter_graph_create_filter(
                &mut this.sink,
                sys::avfilter_get_by_name(sink_filter.as_ptr()),
                c"out".as_ptr(),
                ptr::null(),
                ptr::null_mut(),
                graph,
            ))?;
            // The open output of the source and the open input of the sink.
            let mut outputs = open_end(c"in", this.source);
            let mut inputs = open_end(c"out", this.sink);
            let parsed = sys::avfilter_graph_parse_ptr(
                graph,
                chain.as_ptr(),
                &mut inputs,
                &mut outputs,
                ptr::null_mut(),
            );
            // The call replaces both lists by what is still open.
            sys::avfilter_inout_free(&mut inputs);
            sys::avfilter_inout_free(&mut outputs);
            check(parsed)?;
            // This also fails when an end is not connected.
            check(sys::avfilter_graph_config(graph, ptr::null_mut()))?;
            Ok(this)
        }
    }

    /// Gives the graph a frame, of which it takes its own reference, or `None` at the end.
    pub fn send(&mut self, frame: Option<&Frame>) -> Result<(), Error> {
        // SAFETY: the source belongs to the configured graph; a null frame marks the end.
        unsafe {
            let frame = frame.map_or(ptr::null(), |frame| frame.as_ptr());
            check(sys::av_buffersrc_write_frame(self.source, frame)).map(drop)
        }
    }

    /// The next frame; `None` when the graph needs more or has delivered everything.
    pub fn receive(&mut self) -> Result<Option<Frame>, Error> {
        let mut frame = empty_frame();
        // SAFETY: the sink belongs to the configured graph, and the frame is valid and empty.
        let code = unsafe { sys::av_buffersink_get_frame(self.sink, frame.as_mut_ptr()) };
        if code == sys::AVERROR(ffmpeg_next::error::EAGAIN) || code == sys::AVERROR_EOF {
            return Ok(None);
        }
        check(code)?;
        Ok(Some(frame))
    }

    /// Lets every frame except the last have this number of samples.
    pub fn set_frame_size(&mut self, samples: u32) {
        // SAFETY: the sink belongs to the configured graph.
        unsafe { sys::av_buffersink_set_frame_size(self.sink, samples) };
    }

    /// The unit of the timestamps of received frames.
    pub fn time_base(&self) -> (i32, i32) {
        // SAFETY: the sink belongs to the configured graph; the call only reads.
        ratio(unsafe { sys::av_buffersink_get_time_base(self.sink) })
    }

    /// The format of received pictures; only useful for video.
    pub fn picture_output(&self) -> PictureOutput {
        // SAFETY: as in `time_base`.
        unsafe {
            PictureOutput {
                width: u32::try_from(sys::av_buffersink_get_w(self.sink)).unwrap_or(0),
                height: u32::try_from(sys::av_buffersink_get_h(self.sink)).unwrap_or(0),
                format: sys::av_buffersink_get_format(self.sink),
                sar: ratio(sys::av_buffersink_get_sample_aspect_ratio(self.sink)),
                frame_rate: ratio(sys::av_buffersink_get_frame_rate(self.sink)),
            }
        }
    }

    /// The format of received samples; only useful for audio.
    pub fn sample_output(&self) -> Result<SampleOutput, Error> {
        // SAFETY: as in `time_base`. The layout is a copy that starts empty and is freed again.
        unsafe {
            let mut channels: sys::AVChannelLayout = std::mem::zeroed();
            check(sys::av_buffersink_get_ch_layout(self.sink, &mut channels))?;
            let name = layout::name(&channels);
            sys::av_channel_layout_uninit(&mut channels);
            let sample_rate = sys::av_buffersink_get_sample_rate(self.sink);
            Ok(SampleOutput {
                format: sys::av_buffersink_get_format(self.sink),
                sample_rate: u32::try_from(sample_rate).unwrap_or(0),
                layout: name,
            })
        }
    }
}

impl Drop for Graph {
    fn drop(&mut self) {
        // SAFETY: the graph is owned and is not used afterwards; it frees its filters.
        unsafe { sys::avfilter_graph_free(&mut self.graph) };
    }
}

/// A list with one open end of a graph: the first pad of `filter`.
///
/// # Safety
///
/// `filter` is a valid filter.
unsafe fn open_end(name: &CStr, filter: *mut sys::AVFilterContext) -> *mut sys::AVFilterInOut {
    // SAFETY: the entry is allocated here, and its name is a copy that is freed together with it.
    unsafe {
        let end = sys::avfilter_inout_alloc();
        assert!(!end.is_null(), "out of memory");
        (*end).name = sys::av_strdup(name.as_ptr());
        (*end).filter_ctx = filter;
        (*end).pad_idx = 0;
        (*end).next = ptr::null_mut();
        end
    }
}
