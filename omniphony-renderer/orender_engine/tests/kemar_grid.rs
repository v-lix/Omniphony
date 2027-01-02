//! A headphone session on the embedded KEMAR set, as a host that keeps its
//! grid runs one: the grid is built and kept while the engine is built,
//! before any audio, with the session's equalisation; the next session reads
//! it; no frame builds a grid again; and a SOFA set that cannot be loaded
//! falls back to the kept grid.
//!
//! Runs the reference bridge on the bundled demo (see `common`).

mod common;

use std::path::{Path, PathBuf};

use common::{PACKET, collect};
use orender_engine::Engine;
use renderer::binaural::HrirSource;

const RATE: u32 = 48_000;

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("kemar-grid-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// An engine on the reference bridge rendering on the headphones with
/// `binaural` (extra keys of `render.binaural`, indented by four), equalised,
/// its KEMAR grid kept in `dir`; and the demo stream's bytes.
#[cfg(unix)]
fn open_engine(dir: &Path, binaural: &str) -> (Engine, Vec<u8>) {
    let (bridge, sample) = common::source();
    let config = dir.join("config.yaml");
    std::fs::write(
        &config,
        format!(
            "render:\n  osc: false\n  evaluation_cartesian_x_size: 9\n  \
             evaluation_cartesian_y_size: 9\n  evaluation_cartesian_z_size: 5\n  \
             binaural:\n    output_mode: binaural\n    diffuse_field_eq: true\n    \
             kemar_grid_cache:\n      path: '{}'\n      diffuse_field_eq: true\n{binaural}",
            dir.join("kemar-{khz}.grid").display()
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

#[cfg(unix)]
fn inode(path: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).map(|m| m.ino()).ok()
}

#[cfg(unix)]
#[test]
fn the_embedded_grid_is_kept_at_open_and_read_by_the_next_session() {
    let dir = scratch("kept");
    let grid = dir.join("kemar-48.grid");

    let (mut engine, data) = open_engine(&dir, "    hrir_source: saf\n");
    let kept = inode(&grid).expect("kept while the engine was built");
    let status = engine.hrir_status();
    assert_eq!(status.requested, HrirSource::SafKemar);
    assert_eq!(status.effective, HrirSource::SafKemar);
    assert!(play(&mut engine, &data, 40) > 0, "the stream renders");
    assert!(
        std::sync::Arc::ptr_eq(&status, &engine.hrir_status()),
        "no frame built a grid"
    );
    drop(engine);

    let (mut engine, data) = open_engine(&dir, "    hrir_source: saf\n");
    assert_eq!(inode(&grid), Some(kept), "read, not written again");
    let status = engine.hrir_status();
    play(&mut engine, &data, 20);
    assert!(std::sync::Arc::ptr_eq(&status, &engine.hrir_status()));
    assert_eq!(inode(&grid), Some(kept));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A SOFA set starts on the kept embedded grid; one that cannot be loaded
/// leaves the session on that grid, through the same file, with the reason.
#[cfg(unix)]
#[test]
fn a_sofa_set_that_cannot_load_falls_back_to_the_kept_grid() {
    let dir = scratch("fallback");
    let grid = dir.join("kemar-48.grid");
    let missing = dir.join("missing.sofa");
    let (mut engine, data) = open_engine(
        &dir,
        &format!(
            "    hrir_source: sofa\n    hrtf_sofa_path: '{}'\n",
            missing.display()
        ),
    );
    let kept = inode(&grid).expect("the stand-in is kept at open");
    assert_eq!(engine.hrir_status().effective, HrirSource::SafKemar);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while engine.hrir_status().error.is_none() && std::time::Instant::now() < deadline {
        play(&mut engine, &data, 4);
    }
    let status = engine.hrir_status();
    assert!(status.error.is_some(), "the set's failure is reported");
    assert_eq!(status.requested.as_str(), "sofa");
    assert_eq!(status.effective, HrirSource::SafKemar);
    assert_eq!(inode(&grid), Some(kept), "the fallback read the kept grid");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Without the host's file, nothing is written anywhere, and the session
/// still starts on its equalised grid.
#[test]
fn a_session_without_a_grid_file_writes_none() {
    let dir = scratch("none");
    let (bridge, sample) = common::source();
    let config = dir.join("config.yaml");
    std::fs::write(
        &config,
        "render:\n  osc: false\n  evaluation_cartesian_x_size: 9\n  \
         evaluation_cartesian_y_size: 9\n  evaluation_cartesian_z_size: 5\n  \
         binaural:\n    output_mode: binaural\n    diffuse_field_eq: true\n",
    )
    .unwrap();
    let mut engine = Engine::from_paths(
        Some(&config),
        None,
        std::slice::from_ref(&bridge),
        None,
        RATE,
    )
    .expect("build engine");
    let status = engine.hrir_status();
    assert_eq!(status.effective, HrirSource::SafKemar);
    play(&mut engine, &std::fs::read(&sample).unwrap(), 20);
    assert!(std::sync::Arc::ptr_eq(&status, &engine.hrir_status()));
    let grids: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".grid"))
        .collect();
    assert!(grids.is_empty(), "{grids:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}
