//! The LFE's level in the headphones as a host sets it the way Kodi does: the
//! LFE rows of the generic placement on a direct route (`spatialize: false`,
//! no gain of their own) and the level in `binaural_lfe_gain_db`. A tone well
//! inside the LFE's band reaches each ear that many dB above the same tone on
//! a main channel on the direct path, and moves with it through the virtual
//! room.
//!
//! Runs the reference bridge on a 5.1 WAV written here.

mod common;

use std::path::{Path, PathBuf};

use common::{PACKET, collect};
use orender_engine::Engine;

const RATE: u32 = 48_000;
/// The reference bridge reads six channels without a mask as 5.1:
/// FL FR FC LFE SL SR.
const CHANNELS: usize = 6;
const FL: usize = 0;
const LFE: usize = 3;
/// Far below the LFE's 120 Hz low-pass, where a main channel's bass is the
/// HRIR set's DC gain.
const TONE_HZ: f32 = 40.0;
const SECONDS: f32 = 1.5;

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("host-lfe-level-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A 32-bit float 5.1 WAV holding the tone on `channel` alone.
fn tone_wav(channel: usize) -> Vec<u8> {
    let frames = (SECONDS * RATE as f32) as usize;
    let data_len = (frames * CHANNELS * 4) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&3u16.to_le_bytes()); // IEEE float
    out.extend_from_slice(&(CHANNELS as u16).to_le_bytes());
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * CHANNELS as u32 * 4).to_le_bytes());
    out.extend_from_slice(&(CHANNELS as u16 * 4).to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for n in 0..frames {
        let x = 0.1 * (std::f32::consts::TAU * TONE_HZ * n as f32 / RATE as f32).sin();
        for c in 0..CHANNELS {
            out.extend_from_slice(&(if c == channel { x } else { 0.0f32 }).to_le_bytes());
        }
    }
    out
}

/// The render section a host writes the way Kodi does, its LFE at `lfe_db`.
fn host_config(dir: &Path, lfe_db: f32, unit_scale_m: f32, cascaded: bool) -> PathBuf {
    let config = dir.join("config.yaml");
    std::fs::write(
        &config,
        format!(
            "render:\n  osc: false\n  evaluation_cartesian_x_size: 9\n  \
             evaluation_cartesian_y_size: 9\n  evaluation_cartesian_z_size: 5\n  \
             master_gain: 0.00\n  binaural_lfe_gain_db: {lfe_db:.1}\n  placement:\n    \
             generic:\n      layout:\n        speakers:\n          \
             - {{ name: LFE, coord_mode: cartesian, x: 0, y: 1, z: 0, spatialize: false }}\n          \
             - {{ name: LFE2, coord_mode: cartesian, x: 0, y: 1, z: 0, spatialize: false }}\n  \
             auto_gain: false\n  render_backend: volumetric\n  binaural:\n    \
             output_mode: binaural\n{}    sphere_coordinates: true\n    hrir_source: saf\n    \
             unit_scale_m: {unit_scale_m:.2}\n    head_radius_m: 0.0875\n    \
             air_absorption: true\n    diffuse_field_eq: true\n    reflections:\n      \
             enabled: false\n    reverb:\n      enabled: false\n",
            if cascaded { "    mode: cascaded\n" } else { "" }
        ),
    )
    .unwrap();
    config
}

/// Each ear's RMS over the last half second of the tone on `channel`.
fn ear_rms(name: &str, channel: usize, lfe_db: f32, unit_scale_m: f32, cascaded: bool) -> [f64; 2] {
    let dir = scratch(name);
    let config = host_config(&dir, lfe_db, unit_scale_m, cascaded);
    let mut engine = Engine::from_paths(
        Some(&config),
        None,
        std::slice::from_ref(&common::reference_bridge_path()),
        None,
        RATE,
    )
    .expect("build engine");
    let data = tone_wav(channel);
    let mut blocks = Vec::new();
    for p in data.chunks(PACKET) {
        let chunks = engine
            .process_raw_within(p, usize::MAX)
            .expect("process")
            .expect("an unbounded buffer always fits");
        collect(&mut engine, chunks, &mut blocks);
    }
    let tail = engine.drain().expect("drain");
    collect(&mut engine, tail, &mut blocks);
    let samples: Vec<f32> = blocks.into_iter().flat_map(|(_, s)| s).collect();
    let frames = samples.len() / 2;
    let from = frames.saturating_sub(RATE as usize / 2);
    let mut sum = [0.0f64; 2];
    for s in samples[from * 2..frames * 2].as_chunks::<2>().0 {
        for ear in 0..2 {
            sum[ear] += (s[ear] as f64).powi(2);
        }
    }
    let n = (frames - from).max(1) as f64;
    [(sum[0] / n).sqrt(), (sum[1] / n).sqrt()]
}

/// The LFE over FL, in dB, as the louder ear hears each: FL is to the left.
fn lfe_over_main_db(tag: &str, lfe_db: f32, unit_scale_m: f32, cascaded: bool) -> f64 {
    let main = ear_rms(&format!("{tag}-main"), FL, lfe_db, unit_scale_m, cascaded);
    let lfe = ear_rms(&format!("{tag}-lfe"), LFE, lfe_db, unit_scale_m, cascaded);
    assert!(
        main[0] > 1e-5 && lfe[0] > 1e-5,
        "{tag}: silent ({main:?}, {lfe:?})"
    );
    let db = |a: f64, b: f64| 20.0 * (a / b).log10();
    // Both ears hear a 40 Hz tone alike, whatever its direction.
    assert!(
        db(main[0], main[1]).abs() < 1.0 && db(lfe[0], lfe[1]).abs() < 0.1,
        "{tag}: ears apart ({main:?}, {lfe:?})"
    );
    db(lfe[0], main[0])
}

/// On the direct path a main channel's bass is the HRIR set's own, the
/// level the engine measures the LFE from: the LFE plays the option's dB
/// over it.
#[test]
fn a_host_sets_the_lfe_level_over_the_mains() {
    for lfe_db in [10.0f32, 0.0, -6.0] {
        let got = lfe_over_main_db(&format!("direct{lfe_db}"), lfe_db, 1.0, false);
        assert!(
            (got - lfe_db as f64).abs() < 1.0,
            "binaural_lfe_gain_db {lfe_db} plays the LFE {got:.2} dB over FL"
        );
    }
}

/// Through the virtual room the LFE moves with the option, step for step,
/// and the mains stay where they are. A main channel's bass sits above the
/// set's own there, as the panner spreads a channel over neighbouring
/// virtual speakers whose bass adds in phase (about 4 dB with Kodi's
/// volumetric panner), so the LFE's level over it is less than the option's.
#[test]
fn the_lfe_level_moves_the_lfe_alone_through_the_virtual_room() {
    let lfe = |db: f32| ear_rms(&format!("cascaded-lfe{db}"), LFE, db, 1.0, true)[0];
    let main = |db: f32| ear_rms(&format!("cascaded-main{db}"), FL, db, 1.0, true)[0];
    let db = |a: f64, b: f64| 20.0 * (a / b).log10();
    let (at10, at0, at_minus6) = (lfe(10.0), lfe(0.0), lfe(-6.0));
    assert!(
        (db(at10, at0) - 10.0).abs() < 0.5 && (db(at0, at_minus6) - 6.0).abs() < 0.5,
        "the LFE at 10, 0 and -6 dB: {at10:.5}, {at0:.5}, {at_minus6:.5}"
    );
    assert!(
        db(main(10.0), main(-6.0)).abs() < 0.1,
        "the LFE level moved a main channel"
    );
}

/// The speaker distance a host sets (Kodi's starts at 2 m) moves the mains
/// and the LFE together: the LFE's level is over the mains as they play.
#[test]
fn the_lfe_level_holds_at_the_hosts_speaker_distance() {
    for (cascaded, path) in [(false, "direct"), (true, "cascaded")] {
        let near = lfe_over_main_db(&format!("{path}-near"), 10.0, 1.0, cascaded);
        let far = lfe_over_main_db(&format!("{path}-far"), 10.0, 2.0, cascaded);
        assert!(
            (far - near).abs() < 1.0,
            "{path}: the LFE plays {near:.2} dB over FL at 1 m and {far:.2} dB at 2 m"
        );
    }
}
