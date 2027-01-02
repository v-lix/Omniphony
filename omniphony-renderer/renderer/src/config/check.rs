//! Whether a config file is one this renderer reads as it is written.
//!
//! [`Config::load_or_default`] reads a file it cannot parse as the defaults,
//! and keeps a key it does not know - or a value of an enum it does not know -
//! for a later build to read; an option out of its range is clamped or passed
//! over when the session starts. That is right for the renderer's own file,
//! which a newer build may have written. A host that writes or merges a
//! config for a session - a player letting its user override its own - wants
//! to know instead, before the session starts, so that it can say why and
//! use another.
//!
//! [`check_config_file`] says: the file is one YAML document without tags,
//! reads as a config no newer build wrote, and holds no key this build does
//! not know, no number that is not finite, and no value an option of the
//! registry would not take as it is - outside its range, or not one of its
//! choices. An HRIR source that needs a file names one, and the files named
//! for it are there. `render` and every profile are held to it alike, their
//! speaker layouts included, whose own reading drops what it does not know.
//!
//! Left alone is what the file does not show: a number without a range in the
//! registry is only held to be finite, the cells of a polar grid are laid out
//! in whole degrees near the number asked for, no file but the HRIR source's
//! is looked for, and nothing is built, so a config that passes can still ask
//! for what a session does not get (gain tables over the memory budget, a Lua
//! backend without its script). So are the names and values others give a
//! meaning to: the plugins' parameter maps, the decoder's `drc_mode` and its
//! `placement` families. Nor does it say whose keys they are: which keys a
//! host lets its user set is the host's to decide.

use std::fmt::Display;
use std::path::{Path, PathBuf};

use omniphony_osc_contract::measurement::MAX_DELAY_MS;
use serde_yaml_ng::{Mapping, Value};

use super::{BinauralConfig, CONFIG_SCHEMA_VERSION, Config, RenderConfig};
use crate::binaural::HrirSource;
use crate::live_params::MAX_GAIN_DB;
use crate::options::{self, OptionKind, OptionSpec};
use crate::speaker_layout::SpeakerLayout;

/// Largest config read, bytes: a config with every key set is tens of
/// kilobytes.
pub const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

/// The registry option a key under `render.binaural` holds, by its path
/// there. A key directly under `render` is its option's own.
const BINAURAL_OPTIONS: &[(&[&str], &str)] = &[
    (&["output_mode"], "output_mode"),
    (&["mode"], "binaural_mode"),
    (&["hrir_source"], "hrir_source"),
    (&["hrir_update_lattice"], "hrir_update_lattice"),
    (&["ear_gains"], "binaural_ear_gains"),
    (&["unit_scale_m"], "binaural_unit_scale_m"),
    (&["head_radius_m"], "binaural_head_radius_m"),
    (&["brir_max_length_s"], "brir_max_length_s"),
    (&["brir_tail_floor_db"], "brir_tail_floor_db"),
    (&["brir_room_level_db"], "brir_room_level_db"),
    (&["reflections", "level"], "reflections_level"),
    (
        &["reflections", "wall_cutoff_hz"],
        "reflections_wall_cutoff_hz",
    ),
    (&["reflections", "room_width_m"], "reflections_room_width_m"),
    (&["reflections", "room_depth_m"], "reflections_room_depth_m"),
    (
        &["reflections", "room_height_m"],
        "reflections_room_height_m",
    ),
    (&["reverb", "level"], "reverb_level"),
    (&["reverb", "rt60_s"], "reverb_rt60_s"),
    (&["reverb", "predelay_ms"], "reverb_predelay_ms"),
    (&["reverb", "size"], "reverb_size"),
    (&["reverb", "rt60_low_ratio"], "reverb_rt60_low_ratio"),
    (&["reverb", "rt60_high_ratio"], "reverb_rt60_high_ratio"),
    (&["head_tracking", "source"], "head_tracking_source"),
    (&["head_tracking", "format"], "head_tracking_format"),
    (&["head_tracking", "smoothing"], "head_tracking_smoothing"),
    (&["head_tracking", "sony_port"], "head_tracking_sony_port"),
];

/// A speaker layout's keys. `name` is a layout file's title, which the
/// renderer has no use for.
const LAYOUT_KEYS: &[&str] = &["name", "radius_m", "speakers"];

/// The keys of a layout's entry.
const SPEAKER_KEYS: &[&str] = &[
    "name",
    "azimuth",
    "elevation",
    "distance",
    "coord_mode",
    "x",
    "y",
    "z",
    "spatialize",
    "gain_db",
    "delay_ms",
    "freq_low",
    "freq_high",
    "correction_filter",
];

/// The numbers of an entry that its reading limits, each with the range it
/// is taken in as it is.
const SPEAKER_RANGES: &[(&str, f32, f32)] = &[
    ("x", -1.0, 1.0),
    ("y", -1.0, 1.0),
    ("z", -1.0, 1.0),
    ("distance", 0.01, f32::INFINITY),
    ("gain_db", f32::NEG_INFINITY, MAX_GAIN_DB),
    ("delay_ms", 0.0, MAX_DELAY_MS),
    ("freq_low", 0.0, f32::INFINITY),
    ("freq_high", 0.0, f32::INFINITY),
];

/// The most bands the crossovers split a signal into
/// ([`crate::crossover::SmallBands`]).
const MAX_BANDS: usize = 8;

/// The plugins a config may name: the ids the host that runs it registers,
/// the built-in ones among them.
pub struct Plugins {
    /// The panning backends ([`crate::backend_registry::BackendRegistry`]).
    pub backends: Vec<&'static str>,
    /// The generators of height objects (`object_generator_id`).
    pub generators: Vec<&'static str>,
}

/// Whether the file at `path` is a config a renderer with `plugins` reads as
/// written; the reason when it is not.
pub fn check_config_file(path: &Path, plugins: &Plugins) -> Result<(), String> {
    let size = std::fs::metadata(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?
        .len();
    if size > MAX_CONFIG_BYTES {
        return Err(format!(
            "{} is {size} bytes, more than the {MAX_CONFIG_BYTES} read",
            path.display()
        ));
    }
    let text = crate::bounded_read::read_to_string(path, MAX_CONFIG_BYTES)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    check(&text, Some(path), plugins)
}

/// [`check_config_file`] on a config's text; a bare file name in it is looked
/// for in the stores beside `config_path`.
fn check(text: &str, config_path: Option<&Path>, plugins: &Plugins) -> Result<(), String> {
    let value = parse(text).map_err(|e| format!("not valid YAML: {e}"))?;
    if value.is_null() {
        return Ok(());
    }
    if !value.is_mapping() {
        return Err("a config is a mapping".into());
    }
    check_numbers(&value, "")?;
    // The options first: they name the key, where the config's own reading
    // names only what it expected.
    if let Some(Value::Mapping(render)) = value.get("render") {
        check_options(render, "render", plugins)?;
    }
    for (name, profile) in value
        .get("profiles")
        .and_then(Value::as_mapping)
        .into_iter()
        .flatten()
    {
        if let Value::Mapping(render) = profile {
            check_options(render, &format!("profiles.{}", key_name(name)), plugins)?;
        }
    }
    let config: Config =
        serde_yaml_ng::from_value(value).map_err(|e| format!("does not read as a config: {e}"))?;
    if config.is_from_newer_build() {
        return Err(format!(
            "schema_version: a newer Omniphony wrote this config; this one reads up to version \
             {CONFIG_SCHEMA_VERSION}"
        ));
    }
    if let (None, Some(active)) = (&config.render, &config.active_profile)
        && !config.profiles.contains_key(active)
    {
        return Err(format!("active_profile: there is no profile {active:?}"));
    }
    check_known(&config)?;
    for (at, render) in render_sections(&config) {
        if let Some(binaural) = &render.binaural {
            check_sources(binaural, &format!("{at}.binaural"), config_path)?;
        }
    }
    Ok(())
}

/// Every render section of a config, each with its path: `render`, and each
/// of the profiles, one of which is run when there is no `render`.
fn render_sections(config: &Config) -> impl Iterator<Item = (String, &RenderConfig)> {
    let own = config.render.iter().map(|r| ("render".to_string(), r));
    let profiles = config.profiles.iter();
    own.chain(profiles.map(|(name, r)| (format!("profiles.{name}"), r)))
}

/// One YAML document; tags refused.
fn parse(text: &str) -> Result<Value, String> {
    // A file of comments and blank lines is no document at all.
    if text
        .lines()
        .all(|l| l.trim().is_empty() || l.trim_start().starts_with('#'))
    {
        return Ok(Value::Null);
    }
    let value: Value = serde_yaml_ng::from_str(text).map_err(|e| e.to_string())?;
    reject_tags(&value)?;
    Ok(value)
}

fn reject_tags(value: &Value) -> Result<(), String> {
    match value {
        Value::Tagged(t) => Err(format!("YAML tag {} is not accepted", t.tag)),
        Value::Mapping(m) => m.iter().try_for_each(|(k, v)| {
            reject_tags(k)?;
            reject_tags(v)
        }),
        Value::Sequence(s) => s.iter().try_for_each(reject_tags),
        _ => Ok(()),
    }
}

/// A mapping's key, for a message.
fn key_name(key: &Value) -> &str {
    key.as_str().unwrap_or("?")
}

/// No number the renderer would hold as infinite, or as none, anywhere.
fn check_numbers(value: &Value, at: &str) -> Result<(), String> {
    match value {
        Value::Number(n) if n.as_f64().is_some_and(|v| !(v as f32).is_finite()) => {
            Err(format!("{at}: {n} is not a finite number (32 bits)"))
        }
        Value::Mapping(m) => m.iter().try_for_each(|(key, v)| {
            let dot = if at.is_empty() { "" } else { "." };
            check_numbers(v, &format!("{at}{dot}{}", key_name(key)))
        }),
        Value::Sequence(s) => s.iter().try_for_each(|v| check_numbers(v, at)),
        _ => Ok(()),
    }
}

/// The values of a render section, written at `at`, that options of the
/// registry hold, and its speaker layouts.
fn check_options(render: &Mapping, at: &str, plugins: &Plugins) -> Result<(), String> {
    for (key, value) in render {
        if let Some(spec) = key.as_str().and_then(options::find) {
            check_option(spec, value, &format!("{at}.{}", spec.key), plugins)?;
        }
    }
    for (path, option) in BINAURAL_OPTIONS {
        let mut value = render.get("binaural");
        for step in *path {
            value = value.and_then(|section| section.get(*step));
        }
        if let Some(value) = value {
            let spec =
                options::find(option).ok_or(format!("no option {option} in the registry"))?;
            let at = format!("{at}.binaural.{}", path.join("."));
            check_option(spec, value, &at, plugins)?;
        }
    }

    let output = render.get("current_layout");
    check_layout(output, &format!("{at}.current_layout"), true)?;
    let bed = render.get("virtual_bed");
    check_layout(bed, &format!("{at}.virtual_bed"), false)?;
    let input = render
        .get("live_input")
        .and_then(|i| i.get("current_layout"));
    check_layout(input, &format!("{at}.live_input.current_layout"), false)?;
    let families = render.get("placement").and_then(Value::as_mapping);
    for (family, own) in families.into_iter().flatten() {
        let at = format!("{at}.placement.{}.layout", key_name(family));
        check_layout(own.get("layout"), &at, false)?;
    }
    Ok(())
}

/// Whether `value`, which the file has at `at`, is one the option takes as it
/// is. A null is an absent key, and a value of the wrong type is the config's
/// own reading's to refuse.
fn check_option(
    spec: &OptionSpec,
    value: &Value,
    at: &str,
    plugins: &Plugins,
) -> Result<(), String> {
    let outside = |given: &dyn Display, min: &dyn Display, max: &dyn Display| {
        Err(format!("{at}: {given} is outside {min}..{max}"))
    };
    // As the config holds it: a bound written out is the nearest `f32`.
    let float = |value: &Value, min: f32, max: f32| match value.as_f64() {
        Some(v) if !(min..=max).contains(&(v as f32)) => outside(&v, &min, &max),
        _ => Ok(()),
    };
    let choice = |taken: bool| match taken {
        true => Ok(()),
        false => {
            let given = value.as_str().unwrap_or_default();
            Err(format!(
                "{at}: {given:?} is not a value this renderer takes"
            ))
        }
    };
    let text = value.as_str();

    // What the file holds in a form of its own.
    match (spec.key, spec.kind, text) {
        // Decibels, where the option is a linear gain.
        ("master_gain", OptionKind::Float { max, .. }, _) => {
            return match value.as_f64() {
                Some(db) if db as f32 > crate::dsp::db::linear_to_db(max) => Err(format!(
                    "{at}: {db} dB is above the {:.2} dB the renderer takes",
                    crate::dsp::db::linear_to_db(max)
                )),
                _ => Ok(()),
            };
        }
        // "width,length,height".
        ("room_ratio", OptionKind::FloatArray { min, max, .. }, Some(text)) => {
            crate::config_fields::room::parse(text, None, None, None)
                .map_err(|e| format!("{at}: {e}"))?;
            return text
                .split(',')
                .filter_map(|ratio| ratio.trim().parse::<f64>().ok())
                .try_for_each(|ratio| float(&ratio.into(), min, max));
        }
        ("hrir_source", _, Some(text)) => return choice(names_a_source(text)),
        ("object_generator_id", _, Some(id)) => {
            let id = id.trim();
            let none = id.is_empty() || id.eq_ignore_ascii_case("none");
            return choice(none || plugins.generators.contains(&id));
        }
        _ => {}
    }
    match spec.kind {
        OptionKind::Bool | OptionKind::Str => Ok(()),
        OptionKind::Float { min, max, .. } => float(value, min, max),
        OptionKind::FloatArray { len, min, max, .. } => match value.as_sequence() {
            Some(items) if items.len() != len => {
                Err(format!("{at}: {} values, {len} expected", items.len()))
            }
            Some(items) => items.iter().try_for_each(|v| float(v, min, max)),
            None => Ok(()),
        },
        OptionKind::Int { min, max } | OptionKind::OptionalInt { min, max } => {
            match value.as_f64() {
                Some(v) if !(min as f64..=max as f64).contains(&v) => outside(&v, &min, &max),
                _ => Ok(()),
            }
        }
        // By the option's own setter, which takes what its seed does.
        OptionKind::Enum(_) => {
            let mut live = crate::live_params::LiveParams::default();
            let env = options::OptionEnv::detached();
            choice(text.is_none_or(|text| {
                let raw = options::RawOptionValue::Str(text);
                (spec.set)(&mut live, &raw, &env).is_some()
            }))
        }
        // The backends; the hybrid one blends two others.
        OptionKind::DynamicEnum { .. } => choice(text.is_none_or(|id| {
            if spec.key == "render_backend" {
                crate::render_backend::canonical_builtin_backend_id(id).is_some()
                    || plugins.backends.contains(&id)
            } else {
                id != "hybrid" && plugins.backends.contains(&id)
            }
        })),
    }
}

/// Whether `text` selects an HRIR source this renderer knows, with every
/// number it gives a parametric one (`pinna:<preset>:<scale>:<depth>`) taken
/// as it is.
fn names_a_source(text: &str) -> bool {
    let Some(source) = HrirSource::from_str(text) else {
        return false;
    };
    match source {
        HrirSource::Pinna { .. } | HrirSource::Prtf { .. } => {
            let taken = options::hrir_selector(&source);
            let mut taken = taken.split(':').skip(1);
            text.to_ascii_lowercase().split(':').skip(1).all(|given| {
                let taken = taken.next();
                given.trim().is_empty() || taken == Some(given.trim())
            })
        }
        _ => true,
    }
}

/// A speaker layout, or a set of placement entries, that the file has at
/// `at`: its own reading drops a key it does not know, takes any other
/// `coord_mode` for polar and a place without all of x, y and z for none, and
/// limits what is out of range.
/// One the renderer plays on (`output`) has a speaker to pan to, and no more
/// crossover bands than a signal is split into.
fn check_layout(layout: Option<&Value>, at: &str, output: bool) -> Result<(), String> {
    let Some(Value::Mapping(layout)) = layout else {
        return Ok(());
    };
    let known = |section: &Mapping, keys: &[&str], at: &str| match section
        .keys()
        .find(|k| !keys.contains(&key_name(k)))
    {
        Some(key) => Err(unknown_key(at, key)),
        None => Ok(()),
    };
    known(layout, LAYOUT_KEYS, at)?;
    let speakers = layout.get("speakers").and_then(Value::as_sequence);
    for (i, speaker) in speakers.into_iter().flatten().enumerate() {
        let Value::Mapping(speaker) = speaker else {
            continue;
        };
        let at = format!("{at}.speakers[{i}]");
        known(speaker, SPEAKER_KEYS, &at)?;
        if let Some(mode) = speaker.get("coord_mode").and_then(Value::as_str)
            && !["polar", "cartesian"]
                .iter()
                .any(|m| mode.eq_ignore_ascii_case(m))
        {
            return Err(format!(
                "{at}.coord_mode: {mode:?} is neither polar nor cartesian"
            ));
        }
        let number = |key: &str| speaker.get(key).and_then(Value::as_f64);
        let axes = ["x", "y", "z"].into_iter().filter_map(number).count();
        if !matches!(axes, 0 | 3) {
            return Err(format!("{at}: x, y and z go together"));
        }
        for (key, min, max) in SPEAKER_RANGES {
            if let Some(v) = number(key)
                && !(*min..=*max).contains(&(v as f32))
            {
                return Err(format!("{at}.{key}: {v} is outside {min}..{max}"));
            }
        }
    }
    let read = serde_yaml_ng::to_string(layout)
        .map_err(anyhow::Error::from)
        .and_then(|text| SpeakerLayout::entries_from_yaml_str(&text))
        .map_err(|e| format!("{at}: {e:#}"))?;
    if !output {
        return Ok(());
    }
    if !read.speakers.iter().any(|s| s.spatialize) {
        return Err(format!("{at}: no speaker to pan to"));
    }
    let bands = crate::crossover::compute_bands(&read).len();
    if bands > MAX_BANDS {
        return Err(format!(
            "{at}: freq_low and freq_high make {bands} crossover bands, more than the {MAX_BANDS} \
             there are"
        ));
    }
    Ok(())
}

fn unknown_key(at: &str, key: &Value) -> String {
    let dot = if at.is_empty() { "" } else { "." };
    format!(
        "{at}{dot}{} is not a key (or value) this renderer knows",
        key_name(key)
    )
}

/// Nothing the config kept for a later build: a key or an enum value this
/// build does not know lands in its section's `extra`.
fn check_known(config: &Config) -> Result<(), String> {
    let known = |at: &str, extra: &Mapping| match extra.keys().next() {
        Some(key) => Err(unknown_key(at, key)),
        None => Ok(()),
    };
    known("", &config.extra)?;
    if let Some(global) = &config.global {
        known("global", &global.extra)?;
    }
    for (at, render) in render_sections(config) {
        known(&at, &render.extra)?;
        if let Some(input) = &render.live_input {
            known(&format!("{at}.live_input"), &input.extra)?;
        }
        for (family, own) in render.placement.iter().flat_map(|p| &p.families) {
            known(&format!("{at}.placement.{family}"), &own.extra)?;
        }
        let Some(binaural) = &render.binaural else {
            continue;
        };
        let at = format!("{at}.binaural");
        known(&at, &binaural.extra)?;
        for (section, extra) in [
            ("reverb", binaural.reverb.as_ref().map(|s| &s.extra)),
            (
                "reflections",
                binaural.reflections.as_ref().map(|s| &s.extra),
            ),
            (
                "head_tracking",
                binaural.head_tracking.as_ref().map(|s| &s.extra),
            ),
            (
                "hrtf_grid_cache",
                binaural.hrtf_grid_cache.as_ref().map(|s| &s.extra),
            ),
            (
                "kemar_grid_cache",
                binaural.kemar_grid_cache.as_ref().map(|s| &s.extra),
            ),
        ] {
            if let Some(extra) = extra {
                known(&format!("{at}.{section}"), extra)?;
            }
        }
    }
    Ok(())
}

/// An HRIR source that takes its file from a key names one, and the files
/// the binaural section names, at `at`, are there: either would otherwise
/// leave the session on the embedded set, with only a log line to say so.
fn check_sources(
    binaural: &BinauralConfig,
    at: &str,
    config_path: Option<&Path>,
) -> Result<(), String> {
    let source = binaural
        .hrir_source
        .as_deref()
        .and_then(HrirSource::from_str);
    let needs = |key: &str| Err(format!("{at}.hrir_source: {key} names no file for it"));
    let own = match &source {
        Some(HrirSource::Sofa(file)) if file.is_empty() => match binaural.hrtf_sofa_path {
            Some(_) => None,
            None => return needs("hrtf_sofa_path"),
        },
        Some(HrirSource::Brir(file)) if file.is_empty() => match binaural.brir_sofa_path {
            Some(_) => None,
            None => return needs("brir_sofa_path"),
        },
        Some(HrirSource::Sofa(file) | HrirSource::Brir(file)) => Some(PathBuf::from(&**file)),
        _ => None,
    };
    for (key, path) in [
        ("hrir_source", &own),
        ("hrtf_sofa_path", &binaural.hrtf_sofa_path),
        ("brir_sofa_path", &binaural.brir_sofa_path),
    ] {
        let Some(path) = path else { continue };
        use crate::managed_files::{Store, StoreRoot, locate_in};
        let dir = StoreRoot::dir_for_config(config_path);
        let file = locate_in(dir.as_deref(), Store::Hrtf, &path.to_string_lossy());
        let meta =
            std::fs::metadata(&file).map_err(|e| format!("{at}.{key}: {}: {e}", path.display()))?;
        if !meta.is_file() {
            return Err(format!("{at}.{key}: {} is not a file", path.display()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugins() -> Plugins {
        Plugins {
            backends: crate::backend_registry::BackendRegistry::builtin()
                .ids()
                .chain(["lua"])
                .collect(),
            generators: vec!["pad"],
        }
    }

    fn check_text(text: &str) -> Result<(), String> {
        check(text, None, &plugins())
    }

    fn rejected(text: &str) -> String {
        check_text(text).expect_err(text)
    }

    fn fixture(name: &str) -> String {
        format!("{}/tests/sofa/{name}", env!("CARGO_MANIFEST_DIR"))
    }

    /// A host's generated config, as a player writes it, reads.
    #[test]
    fn a_full_config_reads() {
        let sofa = fixture("tester.sofa");
        let config = format!(
            "render:\n  bridge_path: '/usr/lib/omniphony/libpcm_bridge.so'\n  \
             master_gain: -3.0\n  auto_gain: false\n  decode_thread: true\n  \
             binaural:\n    output_mode: binaural\n    mode: cascaded\n    \
             hrir_source: sofa\n    hrtf_sofa_path: '{sofa}'\n    \
             hrtf_grid_cache:\n      path: '/cache/set-{{khz}}.grid'\n      \
             diffuse_field_eq: true\n    \
             kemar_grid_cache:\n      path: '/cache/built-in/kemar-{{khz}}.grid'\n      \
             diffuse_field_eq: true\n    \
             diffuse_field_eq: true\n    \
             reverb: {{ enabled: true, level: 0.10 }}\n    \
             reflections: {{ enabled: false }}\n"
        );
        assert_eq!(check_text(&config), Ok(()));
        // Nothing, and a template of nulls, are no less a config.
        assert_eq!(check_text("# comments only\n\n"), Ok(()));
        assert_eq!(
            check_text(
                "render:\n  master_gain: null\n  room_ratio: null\n  current_layout: null\n  \
                 binaural:\n    hrir_source: null\n    ear_gains: null\n    reverb: null\n"
            ),
            Ok(())
        );
    }

    #[test]
    fn what_does_not_parse_is_rejected() {
        assert!(rejected("render: [unclosed\n").contains("not valid YAML"));
        assert!(
            rejected("render:\n  auto_gain: true\n---\nrender:\n  auto_gain: false\n")
                .contains("not valid YAML")
        );
        let dup = rejected("render:\n  auto_gain: true\n  auto_gain: false\n");
        assert!(
            dup.contains("not valid YAML") || dup.contains("duplicate"),
            "{dup}"
        );
        assert!(rejected("render:\n  master_gain: !dB 3\n").contains("tag"));
        assert!(rejected("- render\n").contains("mapping"));
        assert!(rejected("render: 3\n").contains("does not read"));
        // The wrong type.
        assert!(
            rejected("render:\n  binaural:\n    unit_scale_m: two\n").contains("does not read")
        );
        assert!(
            rejected("render:\n  binaural:\n    ear_mutes: [true]\n").contains("does not read")
        );
    }

    /// A key this build does not know is refused in every section that could
    /// hold one, never kept for later as the renderer's own file's would be.
    #[test]
    fn a_key_no_section_knows_is_rejected() {
        // Each `zz` stands for one key too many.
        const RENDER: &str = "  zz: 1
  current_layout:
    zz: 1
    name: two
    speakers:
      - { name: L, azimuth: -30 }
      - name: R
        azimuth: 30
        zz: 1
  virtual_bed:
    zz: 1
    speakers:
      - name: L
        zz: 1
  live_input:
    zz: 1
    current_layout:
      zz: 1
      speakers:
        - name: L
          zz: 1
  placement:
    generic:
      zz: 1
      layout:
        zz: 1
        speakers:
          - name: LFE
            spatialize: false
            zz: 1
  binaural:
    zz: 1
    reverb:
      enabled: true
      zz: 1
    reflections:
      enabled: true
      zz: 1
    head_tracking:
      smoothing: 0.5
      zz: 1
    hrtf_grid_cache:
      path: /cache/set.grid
      diffuse_field_eq: true
      zz: 1
    kemar_grid_cache:
      path: /cache/kemar.grid
      diffuse_field_eq: true
      zz: 1
";
        let global = "zz: 1\nglobal:\n  loglevel: info\n  zz: 1\n";
        let profile: String = RENDER.lines().map(|line| format!("  {line}\n")).collect();
        let config = format!("{global}render:\n{RENDER}profiles:\n  film:\n{profile}");

        let lines: Vec<&str> = config.lines().collect();
        let without = |keep: Option<usize>| -> String {
            let kept = |(i, line): &(usize, &&str)| line.trim() != "zz: 1" || Some(*i) == keep;
            let lines = lines.iter().enumerate().filter(kept);
            lines.map(|(_, line)| format!("{line}\n")).collect()
        };
        assert_eq!(check_text(&without(None)), Ok(()));
        let mut strays = 0;
        for (i, line) in lines.iter().enumerate() {
            if line.trim() == "zz: 1" {
                let why = rejected(&without(Some(i)));
                assert!(why.contains("zz is not a key"), "line {i}: {why}");
                strays += 1;
            }
        }
        assert!(strays > 30, "{strays}");

        // By its path from the top.
        assert_eq!(
            rejected("rendr:\n  auto_gain: true\n"),
            "rendr is not a key (or value) this renderer knows"
        );
        assert_eq!(
            rejected("profiles:\n  film:\n    binaural:\n      reverb:\n        levle: 0.2\n"),
            "profiles.film.binaural.reverb.levle is not a key (or value) this renderer knows"
        );
        // A value of an enum, kept the same way.
        assert!(
            rejected("render:\n  placement:\n    generic:\n      mode: cellar\n")
                .contains("render.placement.generic.mode")
        );
    }

    /// The layout keys the check knows are a speaker's own.
    #[test]
    fn a_speakers_keys_are_all_known() {
        let speaker = |coord_mode: &str| crate::speaker_layout::Speaker {
            coord_mode: coord_mode.into(),
            gain_db: -3.0,
            freq_low: Some(40.0),
            freq_high: Some(120.0),
            correction_filter: Some("l.wav".into()),
            ..crate::speaker_layout::Speaker::new("L", -30.0, 0.0)
        };
        let mut keys = std::collections::BTreeSet::new();
        for mode in ["polar", "cartesian"] {
            let written = serde_yaml_ng::to_value(speaker(mode)).unwrap();
            let written = written.as_mapping().unwrap();
            keys.extend(written.keys().map(|key| key_name(key).to_string()));
        }
        let known = SPEAKER_KEYS.iter().map(|key| key.to_string());
        assert_eq!(keys, known.collect());
    }

    /// Where a config keeps the option `spec`, and one that gives it `value`.
    fn config_with(spec: &OptionSpec, value: &str) -> (String, String) {
        let nested = BINAURAL_OPTIONS.iter().find(|(_, key)| *key == spec.key);
        let path = nested.map_or(vec![spec.key], |(path, _)| [&["binaural"], *path].concat());
        // The grid's own sizes count on a custom one.
        let grid = match spec.key {
            "evaluation_grid" => "",
            _ => "  evaluation_grid: custom\n",
        };
        let value = path[1..].iter().rfold(value.to_string(), |value, key| {
            format!("{{ {key}: {value} }}")
        });
        (
            format!("render.{}", path.join(".")),
            format!("render:\n{grid}  {}: {value}\n", path[0]),
        )
    }

    /// What a session started on `config` holds for the option `spec`.
    fn seeded(spec: &OptionSpec, config: &str) -> serde_json::Value {
        let config: Config = serde_yaml_ng::from_str(config).unwrap();
        let mut live = crate::live_params::LiveParams::default();
        let env = options::OptionEnv::detached();
        (spec.config_seed)(&mut live, &config.render.unwrap(), &env);
        (spec.get_json)(&live)
    }

    /// Every option with a range or a set of choices is held to it, wherever
    /// the file keeps it, and a session then starts with what the file says:
    /// an option the registry gains is checked too, or fails this test.
    #[test]
    fn every_option_is_held_to_its_range_and_choices() {
        // The build lays these out in steps of its own, near the number of
        // cells asked for.
        let laid_out = [
            "vbap_azimuth_resolution",
            "vbap_elevation_resolution",
            "vbap_distance_res",
        ];
        let mut held = 0;
        let mut otherwise = Vec::new();
        for spec in options::LIVE_OPTIONS {
            let (taken, refused): (Vec<String>, Vec<String>) = match spec.kind {
                // Any is taken, or a test of its own says which.
                OptionKind::Bool | OptionKind::Str => continue,
                // The file's is a boolean.
                _ if spec.key == "brir_head_tracking" => continue,
                OptionKind::Float { max, .. } if spec.key == "master_gain" => {
                    let db = crate::dsp::db::linear_to_db(max);
                    let over = (db + 0.01).to_string();
                    (vec!["-100".into(), db.to_string()], vec![over])
                }
                OptionKind::Float { min, max, step } => (
                    vec![min.to_string(), max.to_string()],
                    vec![(min - step).to_string(), (max + step).to_string()],
                ),
                OptionKind::FloatArray {
                    len,
                    min,
                    max,
                    step,
                } => {
                    let list = |last: f32, n: usize| {
                        let mut values = vec![min.to_string(); n];
                        values[n - 1] = last.to_string();
                        match spec.key {
                            "room_ratio" => format!("'{}'", values.join(",")),
                            _ => format!("[{}]", values.join(",")),
                        }
                    };
                    (
                        vec![list(min, len), list(max, len)],
                        vec![
                            list(max + step, len),
                            list(min, len - 1),
                            list(min, len + 1),
                        ],
                    )
                }
                OptionKind::Int { min, max } | OptionKind::OptionalInt { min, max } => (
                    vec![min.to_string(), max.to_string()],
                    vec![(min - 1).to_string(), (max + 1).to_string()],
                ),
                OptionKind::Enum(values) => (
                    values.iter().map(|v| v.to_string()).collect(),
                    vec!["sideways".into()],
                ),
                OptionKind::DynamicEnum { .. } => (vec!["vbap".into()], vec!["sideways".into()]),
            };
            for value in &taken {
                let (_, config) = config_with(spec, value);
                assert_eq!(check_text(&config), Ok(()), "{config}");
                let read = match seeded(spec, &config) {
                    serde_json::Value::Array(values) => values,
                    value => vec![value],
                };
                let written = value.trim_matches(['\'', '[', ']']).split(',');
                let same = |(read, written): (&serde_json::Value, &str)| match read.as_f64() {
                    Some(read) => {
                        let read = match spec.key {
                            "master_gain" => crate::dsp::db::linear_to_db(read as f32),
                            _ => read as f32,
                        };
                        let written: f32 = written.parse().unwrap();
                        (read - written).abs() <= 1e-5 * written.abs()
                    }
                    // `auto` is read as the mode it comes to.
                    None => read == written || written == "auto",
                };
                let as_written =
                    read.len() == written.clone().count() && read.iter().zip(written).all(same);
                if !as_written && !laid_out.contains(&spec.key) {
                    otherwise.push(format!("{config}plays as {read:?}"));
                }
            }
            for value in refused {
                let (at, config) = config_with(spec, &value);
                let why = rejected(&config);
                assert!(why.starts_with(&format!("{at}: ")), "{config}{why}");
            }
            // A name in other letters is taken only where the start takes it.
            for value in taken.iter().filter(|v| v.to_uppercase() != **v) {
                let (_, config) = config_with(spec, &value.to_uppercase());
                if check_text(&config).is_ok() && value != "auto" {
                    assert_eq!(seeded(spec, &config), value.as_str(), "{config}");
                }
            }
            held += 1;
        }
        assert!(held > 50, "{held}");
        assert!(otherwise.is_empty(), "{}", otherwise.join("\n"));
    }

    #[test]
    fn numbers_out_of_range_are_rejected() {
        for (config, why) in [
            (
                "render:\n  binaural:\n    reverb:\n      rt60_s: 5\n",
                "render.binaural.reverb.rt60_s: 5 is outside 0.1..3",
            ),
            (
                "render:\n  binaural:\n    ear_gains: [5.0, 1.0]\n",
                "render.binaural.ear_gains: 5 is outside 0..4",
            ),
            (
                "render:\n  binaural:\n    ear_gains: [1.0, 1.0, 1.0]\n",
                "render.binaural.ear_gains: 3 values, 2 expected",
            ),
            (
                "render:\n  sample_ramp_stride: 64\n",
                "render.sample_ramp_stride: 64 is outside 1..32",
            ),
            (
                "render:\n  master_gain: 20\n",
                "render.master_gain: 20 dB is above the 12.04 dB the renderer takes",
            ),
            (
                "render:\n  room_ratio: '1, 2'\n",
                "render.room_ratio: Invalid room-ratio format '1, 2'. Expected \
                 'width,length,height' (e.g., '1.0,2.0,0.5')",
            ),
            (
                "render:\n  room_ratio: '1,1,1e9'\n",
                "render.room_ratio: 1000000000 is outside 0.01..100",
            ),
            (
                "render:\n  binaural:\n    unit_scale_m: .nan\n",
                "render.binaural.unit_scale_m: .nan is not a finite number (32 bits)",
            ),
            // Finite as written, infinite as the renderer holds it.
            (
                "render:\n  spread_distance_range: 1e39\n",
                "render.spread_distance_range: 1e39 is not a finite number (32 bits)",
            ),
        ] {
            assert_eq!(rejected(config), why);
        }
    }

    /// A name the renderer, or the host's plugins, would pass over at start
    /// is refused: never a gain applied beside an evaluation mode silently
    /// left at its default.
    #[test]
    fn a_name_nobody_takes_is_rejected() {
        for (key, taken, refused) in [
            ("render_backend", "VBAP", "nonesuch"),
            // A legacy alias, and the host's own.
            ("render_backend", "distance", "lua2"),
            ("render_backend", "lua", "''"),
            // A leg is read as written, and is no hybrid itself.
            ("hybrid_external_backend", "lua", "LUA"),
            ("hybrid_internal_backend", "barycenter", "hybrid"),
            ("object_generator_id", "pad", "padd"),
            ("object_generator_id", "none", "PAD"),
            ("object_generator_id", "''", "lua"),
        ] {
            let config = |value: &str| format!("render:\n  {key}: {value}\n");
            assert_eq!(check_text(&config(taken)), Ok(()), "{key} {taken}");
            let why = rejected(&config(refused));
            assert!(why.starts_with(&format!("render.{key}: ")), "{why}");
        }
        for (source, taken) in [
            ("saf", true),
            ("KEMAR", true),
            ("pinna", true),
            ("pinna:rd", true),
            ("pinna:rd:120:80", true),
            ("prtf:110", true),
            ("kemur", false),
            ("pinna:ear", false),
            ("pinna:rd:500", false),
            ("pinna:rd:5", false),
            ("prtf:110:much", false),
        ] {
            let config = format!("render:\n  binaural:\n    hrir_source: '{source}'\n");
            assert_eq!(check_text(&config).is_ok(), taken, "{source}");
        }
    }

    /// A speaker layout's own reading passes over what it does not take.
    #[test]
    fn a_layout_is_read_as_written() {
        let layout = |speakers: &str| {
            let first = "{ name: C, azimuth: 0 }";
            check_text(&format!(
                "render:\n  current_layout:\n    speakers: [{first}, {speakers}]\n"
            ))
        };
        for (speaker, why) in [
            (
                "{ name: L, azimut: -30 }",
                "speakers[1].azimut is not a key",
            ),
            ("{ name: L, azimuth: -190 }", "azimuth -190.0° out of range"),
            (
                "{ name: L, coord_mode: round }",
                "neither polar nor cartesian",
            ),
            ("{ name: L, x: -1, y: 1 }", "x, y and z go together"),
            ("{ name: L, x: -2, y: 1, z: 0 }", ".x: -2 is outside -1..1"),
            ("{ name: L, distance: 0 }", ".distance: 0 is outside 0.01.."),
            ("{ name: L, gain_db: 12.1 }", ".gain_db: 12.1 is outside"),
            (
                "{ name: L, delay_ms: -1 }",
                ".delay_ms: -1 is outside 0..250",
            ),
            ("{ name: L, delay_ms: 251 }", ".delay_ms: 251 is outside"),
            ("{ name: L, freq_high: -80 }", ".freq_high: -80 is outside"),
            ("{ name: C, azimuth: -30 }", "Duplicate"),
            ("{ azimuth: -30 }", "missing field `name`"),
        ] {
            let refused = layout(speaker).expect_err(speaker);
            assert!(refused.contains(why), "{speaker}: {refused}");
            assert!(refused.starts_with("render.current_layout"), "{refused}");
        }
        assert_eq!(layout("{ name: L, x: -1, y: 1, z: 0 }"), Ok(()));
        assert_eq!(
            layout("{ name: L, coord_mode: Cartesian, x: -1, y: 1, z: 0, freq_low: 80 }"),
            Ok(())
        );

        // A layout to play on pans to something; a family's entries need not.
        for speakers in ["[]", "[{ name: LFE, spatialize: false }]"] {
            assert!(
                rejected(&format!(
                    "render:\n  current_layout:\n    speakers: {speakers}\n"
                ))
                .contains("no speaker to pan to")
            );
            assert_eq!(
                check_text(&format!(
                    "render:\n  placement:\n    generic:\n      layout:\n        \
                     speakers: {speakers}\n"
                )),
                Ok(())
            );
        }
    }

    /// What the check takes of a loudspeaker's numbers, the renderer plays as
    /// it is, at the ends of each range too.
    #[test]
    fn a_speakers_numbers_are_taken_as_written() {
        for (key, min, max) in SPEAKER_RANGES {
            for bound in [*min, *max].into_iter().filter(|bound| bound.is_finite()) {
                let mut entry = Mapping::new();
                entry.insert("name".into(), "L".into());
                if matches!(*key, "x" | "y" | "z") {
                    entry.extend(["x", "y", "z"].map(|axis| (axis.into(), 0.5.into())));
                }
                entry.insert((*key).into(), f64::from(bound).into());
                let mut layout = Mapping::new();
                layout.insert("speakers".into(), Value::Sequence(vec![entry.into()]));
                let value = Value::Mapping(layout);
                assert_eq!(check_layout(Some(&value), "layout", true), Ok(()), "{key}");
                let text = serde_yaml_ng::to_string(&value).unwrap();
                let read = SpeakerLayout::entries_from_yaml_str(&text).unwrap();
                let speaker = &read.speakers[0];
                let live = crate::live_params::speaker_live_seed(speaker);
                let held = match *key {
                    "x" => speaker.x,
                    "y" => speaker.y,
                    "z" => speaker.z,
                    "distance" => speaker.distance,
                    "gain_db" => crate::dsp::db::linear_to_db(live.gain),
                    "delay_ms" => live.delay_ms,
                    "freq_low" => speaker.freq_low.unwrap_or(0.0),
                    _ => speaker.freq_high.unwrap_or(0.0),
                };
                assert!(
                    (held - bound).abs() < 1e-4,
                    "{key}: {bound} plays as {held}"
                );
            }
        }
    }

    /// The bands the check allows are the crossover's: one more makes a bank
    /// that has no room for it.
    #[test]
    fn a_layout_has_no_more_bands_than_the_crossover() {
        let config = |cutoffs: usize| {
            let speakers: String = (1..=cutoffs)
                .map(|i| format!("\n      - {{ name: S{i}, freq_low: {}00 }}", i))
                .collect();
            format!("render:\n  current_layout:\n    speakers:\n      - name: C{speakers}\n")
        };
        assert_eq!(check_text(&config(MAX_BANDS - 1)), Ok(()));
        assert!(rejected(&config(MAX_BANDS)).contains("9 crossover bands, more than the 8"));
        let splits = |cutoffs: usize| {
            let cutoffs: Vec<f32> = (1..=cutoffs).map(|i| i as f32 * 100.0).collect();
            std::panic::catch_unwind(|| {
                let bank = crate::crossover::LR4CrossoverBank::new(&cutoffs, 48_000);
                let mut states = vec![Default::default(); bank.state_count()];
                bank.process_sample(1.0, &mut states);
            })
            .is_ok()
        };
        assert!(splits(MAX_BANDS - 1) && !splits(MAX_BANDS));
    }

    /// The section a session runs is checked wherever it stands, and a file
    /// of a newer build is refused.
    #[test]
    fn what_a_session_runs_is_checked() {
        assert!(
            rejected("active_profile: film\nprofiles:\n  film:\n    master_gain: 20\n")
                .starts_with("profiles.film.master_gain: 20 dB")
        );
        assert!(
            rejected(
                "active_profile: film\nprofiles:\n  film:\n    binaural:\n      hrir_source: brir\n"
            )
            .starts_with("profiles.film.binaural.hrir_source: brir_sofa_path")
        );
        assert!(
            rejected("active_profile: flim\nprofiles:\n  film:\n    master_gain: 2\n")
                .contains("no profile \"flim\"")
        );
        assert_eq!(
            check_text("active_profile: default\nrender:\n  master_gain: 2\n"),
            Ok(())
        );
        let schema = |version| format!("schema_version: {version}\nrender:\n  master_gain: 2\n");
        assert_eq!(check_text(&schema(CONFIG_SCHEMA_VERSION)), Ok(()));
        assert!(rejected(&schema(CONFIG_SCHEMA_VERSION + 1)).contains("newer Omniphony"));
    }

    /// A source that takes its file from a key needs the key, and the files
    /// named are there.
    #[test]
    fn a_source_needs_its_file_and_the_file_is_there() {
        for (source, key) in [("sofa", "hrtf_sofa_path"), ("brir", "brir_sofa_path")] {
            assert!(
                rejected(&format!(
                    "render:\n  binaural:\n    hrir_source: {source}\n"
                ))
                .contains(key)
            );
            // In the key, and in the selector itself.
            let room = fixture("rows_multispeaker_brir.sofa");
            let gone = "/nonexistent/x.sofa".to_string();
            let dir = format!("{}/tests/sofa", env!("CARGO_MANIFEST_DIR"));
            for (file, why) in [
                (room, None),
                (gone, Some("/nonexistent")),
                (dir, Some("not a file")),
            ] {
                for config in [
                    format!("hrir_source: {source}\n    {key}: '{file}'"),
                    format!("hrir_source: '{source}:{file}'"),
                ] {
                    let config = format!("render:\n  binaural:\n    {config}\n");
                    match why {
                        None => assert_eq!(check_text(&config), Ok(()), "{config}"),
                        Some(why) => assert!(rejected(&config).contains(why), "{config}"),
                    }
                }
            }
        }
    }

    #[test]
    fn a_bare_sofa_name_uses_the_configs_store() {
        use crate::managed_files::{Store, store_dir};
        let dir = std::env::temp_dir().join(format!("config-store-{}", std::process::id()));
        let store = store_dir(&dir, Store::Hrtf);
        std::fs::create_dir_all(&store).unwrap();
        let config = dir.join("config.yaml");
        std::fs::write(
            &config,
            "render:\n  binaural:\n    hrir_source: sofa\n    hrtf_sofa_path: stored.sofa\n",
        )
        .unwrap();
        assert!(check_config_file(&config, &plugins()).is_err());
        std::fs::copy(fixture("tester.sofa"), store.join("stored.sofa")).unwrap();
        assert_eq!(check_config_file(&config, &plugins()), Ok(()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_too_large_is_not_read() {
        let dir = std::env::temp_dir().join(format!("config-check-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let big = dir.join("big.yaml");
        std::fs::write(&big, "#".repeat(MAX_CONFIG_BYTES as usize + 1)).unwrap();
        let refused = |file: &Path| check_config_file(file, &plugins()).unwrap_err();
        assert!(refused(&big).contains("bytes"));
        assert!(refused(&dir.join("missing.yaml")).contains("cannot read"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
