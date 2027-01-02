//! What the C entry points report about the decoder, over one scripted here
//! that holds an access unit back, as DD+ does. No codec corpus, filesystem
//! config or OSC port.
use std::os::raw::c_int;
use std::ptr;

use abi_stable::std_types::{ROption, RSlice, RStr, RString, RVec};
use abi_stable::{prefix_type::PrefixTypeTrait, sabi_trait::prelude::TD_Opaque};
use bridge_api::*;
use orender::{
    OrenderRenderer, orender_decoded_sample_rate, orender_hrir_in_use,
    orender_output_latency_samples, orender_process, orender_reset,
};
use orender_engine::Engine;
use orender_engine::bridge_loader::{BridgeLibs, LoadedBridge};
use orender_engine::bridge_set::BridgeSet;
use orender_engine::decode_step::LogLevelSync;
use orender_engine::renderer_build::{HostBuildOptions, build_spatial_renderer};
use renderer::speaker_layout::SpeakerLayout;

/// Set in a packet's byte, beside the rate: a presentation with other labels,
/// whose audio is `DECODER_LATENCY` samples late.
const LATE: u8 = 0x80;
const DECODER_LATENCY: u32 = 100;

#[derive(Default)]
struct HoldingBridge {
    pending: Option<RDecodedFrame>,
    /// The frame that went out last was a late one.
    late: bool,
}

impl FormatBridge for HoldingBridge {
    /// A packet is one byte, its frame's rate in kHz. The frame is held until
    /// the next packet, a `LATE` one goes out at once, behind the one held. An
    /// empty packet ends the input.
    fn push_packet(&mut self, data: RSlice<'_, u8>, _: RInputTransport, _: u8) -> RPushResult {
        let frame = data.first().map(|&packet| RDecodedFrame {
            sampling_frequency: u32::from(packet & !LATE) * 1000,
            sample_count: 4,
            channel_count: 2,
            pcm: RVec::from(vec![1_000_000; 8]),
            channel_labels: RVec::from(if packet & LATE == 0 {
                vec![RChannelLabel::L, RChannelLabel::R]
            } else {
                vec![RChannelLabel::Ls, RChannelLabel::Rs]
            }),
            metadata: RVec::new(),
            drc_gain: 1.0,
            drc_ramp_duration: 0,
            dialogue_level: ROption::RNone,
            is_new_segment: false,
        });
        let late = data.first().is_some_and(|&packet| packet & LATE != 0);
        let mut frames: RVec<_> = self.pending.take().into_iter().collect();
        if late {
            frames.extend(frame);
        } else {
            self.pending = frame;
        }
        if !frames.is_empty() {
            self.late = late;
        }
        RPushResult {
            frames,
            error_message: RString::new(),
            did_reset: false,
        }
    }
    fn reset(&mut self) {
        self.pending = None;
    }
    fn is_ready(&self) -> bool {
        self.pending.is_some()
    }
    fn has_objects(&self) -> bool {
        false
    }
    fn configure(&mut self, _: RStr<'_>, _: RStr<'_>) -> bool {
        true
    }
    fn coordinate_format(&self) -> RCoordinateFormat {
        RCoordinateFormat::Cartesian
    }
    fn vbap_cartesian_defaults(&self) -> RVbapCartesianDefaults {
        RVbapCartesianDefaults {
            x_size: 3,
            y_size: 3,
            z_size: 3,
            z_neg_size: 0,
            allow_negative_z: false,
        }
    }
    fn preferred_vbap_table_mode(&self) -> RVbapTableMode {
        RVbapTableMode::Cartesian
    }
    fn supported_drc_modes(&self) -> RVec<RString> {
        RVec::new()
    }
    fn set_drc_mode(&mut self, _: RStr<'_>) -> bool {
        false
    }
    fn fixed_channel_poses(&self) -> RVec<RChannelPose> {
        RVec::new()
    }
    fn source_family(&self) -> RString {
        "pcm".into()
    }
    fn latency_samples(&self) -> u32 {
        if self.late { DECODER_LATENCY } else { 0 }
    }
}

extern "C" fn new_bridge(_: bool) -> FormatBridgeBox {
    FormatBridge_TO::from_value(HoldingBridge::default(), TD_Opaque)
}
extern "C" fn log_sink(_: usize) {}
extern "C" fn source_families() -> RVec<RSourceFamily> {
    RVec::new()
}
extern "C" fn probe(data: RSlice<'_, u8>, _: RInputTransport, _: u8) -> RProbe {
    RProbe::none(data.len() as u32)
}
extern "C" fn input_codecs() -> RVec<RString> {
    RVec::new()
}

fn engine() -> Box<Engine> {
    let bridge = new_bridge(false);
    let renderer = build_spatial_renderer(
        &HostBuildOptions::default(),
        SpeakerLayout::preset_stereo().unwrap(),
        48_000,
        bridge.vbap_cartesian_defaults(),
        bridge.preferred_vbap_table_mode(),
        None,
    )
    .unwrap();
    let lib = BridgeLib {
        new_bridge,
        set_host_log_sink: log_sink,
        source_families,
        probe,
        input_codecs,
    }
    .leak_into_prefix();
    Box::new(Engine::new(
        LoadedBridge {
            libs: BridgeLibs::single(lib),
            bridge: BridgeSet::single(bridge),
            log_level: LogLevelSync::new(),
        },
        renderer,
        48_000,
    ))
}

/// What `orender_process` returned for a packet, and how many frames it gave.
unsafe fn feed(r: *mut OrenderRenderer, packet: &[u8]) -> (c_int, usize) {
    let mut out = [0.0; 64];
    let mut frames = usize::MAX;
    // SAFETY: the caller passes a live handle; the packet, the output buffer
    // and `frames` outlive the call, and `out.len()` is the buffer's size.
    let rc = unsafe {
        orender_process(
            r,
            packet.as_ptr(),
            packet.len(),
            0,
            out.as_mut_ptr(),
            out.len(),
            &mut frames,
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    (rc, frames)
}

/// None until a frame comes out, then that of the last one that did, not of a
/// packet the decoder still holds. A seek keeps it.
#[test]
fn the_decoded_rate_is_that_of_the_last_frame_that_came_out() {
    let mut engine = engine();
    let r = (&mut *engine as *mut Engine).cast::<OrenderRenderer>();
    unsafe {
        assert_eq!(orender_decoded_sample_rate(ptr::null()), 0);
        assert_eq!(orender_decoded_sample_rate(r), 0);
        assert_eq!(feed(r, &[96]), (0, 0));
        assert_eq!(orender_decoded_sample_rate(r), 0);
        assert_eq!(feed(r, &[48]), (0, 4));
        assert_eq!(orender_decoded_sample_rate(r), 96_000);
        // The end of the input.
        assert_eq!(feed(r, &[]), (0, 4));
        assert_eq!(orender_decoded_sample_rate(r), 48_000);
        orender_reset(r);
        assert_eq!(orender_decoded_sample_rate(r), 48_000);
    }
}

/// The latency a host takes off its timestamps is the render's and the
/// decoder's, and the decoder's part is that of the audio the call returned:
/// of its first frame when it has one of each kind, as the timestamps are. A
/// call that returns none leaves it, a seek does not.
#[test]
fn the_reported_latency_includes_the_decoders() {
    let mut engine = engine();
    let r = (&mut *engine as *mut Engine).cast::<OrenderRenderer>();
    unsafe {
        assert_eq!(orender_output_latency_samples(ptr::null()), 0);
        assert_eq!(orender_output_latency_samples(r), 0);
        assert_eq!(feed(r, &[48]), (0, 0));
        assert_eq!(feed(r, &[48]), (0, 4));
        let render = orender_output_latency_samples(r);
        for (packet, frames, late) in [
            (48 | LATE, 8, false),
            (48 | LATE, 4, true),
            (48, 0, true),
            (48, 4, false),
            (48 | LATE, 8, false),
            (48 | LATE, 4, true),
        ] {
            assert_eq!(feed(r, &[packet]), (0, frames));
            let decoder = if late { DECODER_LATENCY } else { 0 };
            assert_eq!(
                orender_output_latency_samples(r),
                render + u64::from(decoder)
            );
        }
        orender_reset(r);
        assert_eq!(orender_output_latency_samples(r), render);
    }
}

#[test]
fn hrir_in_use_names_the_convolved_set_with_the_label_convention() {
    let mut engine = engine();
    let r = (&mut *engine as *mut Engine).cast::<OrenderRenderer>();
    unsafe {
        assert_eq!(orender_hrir_in_use(ptr::null(), ptr::null_mut(), 0), 0);

        // Nothing configured: the embedded KEMAR set the engine starts with.
        let n = orender_hrir_in_use(r, ptr::null_mut(), 0);
        assert_eq!(n, 3);

        // cap == N writes nothing; cap > N writes the name and its NUL.
        let mut buf = [0x7f as std::os::raw::c_char; 8];
        assert_eq!(orender_hrir_in_use(r, buf.as_mut_ptr(), n), n);
        assert!(buf.iter().all(|&c| c == 0x7f));
        assert_eq!(orender_hrir_in_use(r, buf.as_mut_ptr(), n + 1), n);
        let name = std::ffi::CStr::from_ptr(buf.as_ptr()).to_str().unwrap();
        assert_eq!(name, "saf");
    }
}
