//! A headphone session on a SOFA set whose grid the host keeps, as a host
//! that keeps its grids runs one: the first session starts on the embedded
//! set while the worker builds the set and keeps its grid; every later
//! session starts on the set itself, read from the kept grid while the
//! engine is built, and no frame builds a grid again.
//!
//! Runs the reference bridge on the bundled demo (see `common`).

#![cfg(feature = "sofa")]

mod common;

use std::path::{Path, PathBuf};

use common::{PACKET, collect};
use orender_engine::Engine;
use renderer::binaural::HrirSource;

const RATE: u32 = 48_000;

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("sofa-grid-start-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// An engine on the reference bridge rendering the SOFA set at `sofa` on
/// the headphones, equalised, its grid kept in `dir`; and the demo
/// stream's bytes.
fn open_engine(dir: &Path, sofa: &Path) -> (Engine, Vec<u8>) {
    let (bridge, sample) = common::source();
    let config = dir.join("config.yaml");
    std::fs::write(
        &config,
        format!(
            "render:\n  osc: false\n  evaluation_cartesian_x_size: 9\n  \
             evaluation_cartesian_y_size: 9\n  evaluation_cartesian_z_size: 5\n  \
             binaural:\n    output_mode: binaural\n    diffuse_field_eq: true\n    \
             hrir_source: sofa\n    hrtf_sofa_path: '{}'\n    \
             hrtf_grid_cache:\n      path: '{}'\n      diffuse_field_eq: true\n",
            sofa.display(),
            dir.join("hrtf-{khz}.grid").display()
        ),
    )
    .unwrap();
    let engine = Engine::from_paths(
        Some(&config),
        None,
        std::slice::from_ref(&bridge),
        None,
        RATE,
    )
    .expect("build engine");
    (engine, std::fs::read(&sample).unwrap())
}

/// Feed `packets` packets of the stream; the frames rendered.
fn play(engine: &mut Engine, data: &[u8], packets: usize) -> usize {
    let mut out = Vec::new();
    let mut frames = 0;
    for p in data.chunks(PACKET).cycle().take(packets) {
        let chunks = engine
            .process_raw_within(p, usize::MAX)
            .expect("process")
            .expect("an unbounded buffer always fits");
        frames += collect(engine, chunks, &mut out);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    frames
}

#[test]
fn a_kept_sofa_grid_starts_every_later_session_on_the_set() {
    let dir = scratch("kept");
    let sofa = dir.join("set.sofa");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../renderer/tests/sofa/tester.sofa"),
        &sofa,
    )
    .unwrap();
    let grid = dir.join("hrtf-48.grid");
    let set = HrirSource::Sofa(sofa.display().to_string().into());

    // The first session: no grid kept yet, so the embedded set stands in
    // while the worker builds the set, and keeps its grid.
    let (mut engine, data) = open_engine(&dir, &sofa);
    assert_eq!(engine.hrir_status().effective, HrirSource::SafKemar);
    assert!(!grid.exists(), "nothing built while the engine was built");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while engine.hrir_status().effective != set && std::time::Instant::now() < deadline {
        play(&mut engine, &data, 4);
    }
    assert_eq!(engine.hrir_status().effective, set, "the set lands");
    assert!(grid.exists(), "and its grid is kept");
    drop(engine);
    let kept = std::fs::read(&grid).unwrap();

    // Every later one starts on the set, from the kept grid.
    let (mut engine, data) = open_engine(&dir, &sofa);
    let status = engine.hrir_status();
    assert_eq!(status.requested, set);
    assert_eq!(status.effective, set, "on the set before any audio");
    assert_eq!(status.error, None);
    assert!(play(&mut engine, &data, 40) > 0, "the stream renders");
    assert!(
        std::sync::Arc::ptr_eq(&status, &engine.hrir_status()),
        "no frame built a grid"
    );
    assert_eq!(std::fs::read(&grid).unwrap(), kept, "read, not written");

    // Another set under the same file: its grid is not the kept one, so it
    // starts on the embedded set again.
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../renderer/tests/sofa/tester2.sofa"),
        &sofa,
    )
    .unwrap();
    let (engine, _) = open_engine(&dir, &sofa);
    assert_eq!(engine.hrir_status().effective, HrirSource::SafKemar);
    std::fs::remove_dir_all(&dir).unwrap();
}
