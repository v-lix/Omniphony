//! What the C entry points report about the decoder, over one scripted here
//! that holds one access unit back. No codec corpus, filesystem config or OSC
//! port.
use std::os::raw::c_int;
use std::ptr;

use abi_stable::std_types::{ROption, RSlice, RStr, RString, RVec};
use abi_stable::{prefix_type::PrefixTypeTrait, sabi_trait::prelude::TD_Opaque};
use bridge_api::*;
use orender::{
    OrenderRenderer, orender_decoded_sample_rate, orender_hrir_in_use, orender_process,
    orender_reset,
};
use orender_engine::Engine;
use orender_engine::bridge_loader::{BridgeLibs, LoadedBridge};
use orender_engine::bridge_set::BridgeSet;
use orender_engine::decode_step::LogLevelSync;
use orender_engine::renderer_build::{HostBuildOptions, build_spatial_renderer};
use renderer::speaker_layout::SpeakerLayout;

#[derive(Default)]
struct HoldingBridge {
    pending: Option<RDecodedFrame>,
}

impl FormatBridge for HoldingBridge {
    /// A packet is one byte, its frame's rate in kHz, and gives the frame of
    /// the packet before it. An empty one ends the input.
    fn push_packet(&mut self, data: RSlice<'_, u8>, _: RInputTransport, _: u8) -> RPushResult {
        let frame = data.first().map(|&rate_khz| RDecodedFrame {
            sampling_frequency: u32::from(rate_khz) * 1000,
            sample_count: 4,
            channel_count: 2,
            pcm: RVec::from(vec![1_000_000; 8]),
            channel_labels: RVec::from(vec![RChannelLabel::L, RChannelLabel::R]),
            metadata: RVec::new(),
            drc_gain: 1.0,
            drc_ramp_duration: 0,
            dialogue_level: ROption::RNone,
            is_new_segment: false,
        });
        RPushResult {
            frames: std::mem::replace(&mut self.pending, frame)
                .into_iter()
                .collect(),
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
