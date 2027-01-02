#ifndef ORENDER_H
#define ORENDER_H

#pragma once

#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>

// C-ABI major version of this library. A bump means a breaking change: the
// Linux soname `liborender.so.<major>` follows automatically (see build.rs);
// Windows/macOS consumers must gate on `orender_version_major` at load time
// (their library file name does not change).
//
// Exported into the generated header (as a `#define`) so a consumer can
// compare the constants it was compiled against with the runtime values
// reported by `orender_version_major`/`orender_version_minor`. Policy:
// additive change (new symbol, new `orender_set_option` key, enum value
// appended) bumps the minor; anything else (signature/struct/semantic change,
// symbol removal, enum reorder) bumps the major. See ABI.md.
#define ORENDER_ABI_MAJOR 0

// C-ABI minor version: backwards-compatible additions only. Consumers should
// gate optional features on symbol presence (dlsym), not on this value; it
// exists for logging and diagnostics.
#define ORENDER_ABI_MINOR 14

// Speaker-position labels written by `orender_channel_layout` and
// `orender_bed_layout` (one byte per channel). Mirrors the engine's
// ABI-stable `bridge_api::RChannelLabel` exactly (a unit test asserts
// discriminant parity); values are append-only per the ABI policy.
enum OrenderChannelLabel
#ifdef __cplusplus
  : uint8_t
#endif // __cplusplus
 {
    OrenderChannelLabel_L = 0,
    OrenderChannelLabel_R = 1,
    OrenderChannelLabel_C = 2,
    OrenderChannelLabel_Lfe = 3,
    OrenderChannelLabel_Ls = 4,
    OrenderChannelLabel_Rs = 5,
    OrenderChannelLabel_Tfl = 6,
    OrenderChannelLabel_Tfr = 7,
    OrenderChannelLabel_Tsl = 8,
    OrenderChannelLabel_Tsr = 9,
    OrenderChannelLabel_Tbl = 10,
    OrenderChannelLabel_Tbr = 11,
    OrenderChannelLabel_Lsc = 12,
    OrenderChannelLabel_Rsc = 13,
    OrenderChannelLabel_Lb = 14,
    OrenderChannelLabel_Rb = 15,
    OrenderChannelLabel_Cb = 16,
    OrenderChannelLabel_Tc = 17,
    OrenderChannelLabel_Lsd = 18,
    OrenderChannelLabel_Rsd = 19,
    OrenderChannelLabel_Lw = 20,
    OrenderChannelLabel_Rw = 21,
    OrenderChannelLabel_Tfc = 22,
    OrenderChannelLabel_Lfe2 = 23,
    // The channel carries dynamic-object audio (position driven by metadata).
    OrenderChannelLabel_Object = 24,
    // Height tier: over the floor speaker of the same name at about 30° of
    // elevation (BS.2051 `U+030`/`U-030`/`U+000`/`U+110`/`U-110`; DTS-HD
    // `Lh`/`Rh`/`Ch`/`Lhs`/`Rhs`; Auro-3D's height layer). Distinct from the
    // top tier (`Tfl`…), which means the ceiling corners.
    OrenderChannelLabel_Lh = 25,
    OrenderChannelLabel_Rh = 26,
    OrenderChannelLabel_Ch = 27,
    OrenderChannelLabel_Lhs = 28,
    OrenderChannelLabel_Rhs = 29,
    OrenderChannelLabel_Unknown = 255,
};
#ifndef __cplusplus
typedef uint8_t OrenderChannelLabel;
#endif // __cplusplus

// Opaque handle to a decode→render session. Created by `orender_create`,
// freed by `orender_destroy`. Internally an engine session.
typedef struct OrenderRenderer OrenderRenderer;

// Session configuration passed to `orender_create`. All `*const c_char`
// fields are UTF-8, nul-terminated, and may be NULL (treated as "unset").
//
// **FROZEN at ABI major 0** — never add, remove, reorder, or retype fields:
// consumers compiled against an older header pass this struct by layout with
// no size handshake, so any change here is silently breaking. New knobs go
// through `orender_set_option` (post-create) or the config YAML
// (create-time). See ABI.md.
typedef struct OrenderConfig {
    // Output/host sample rate in Hz. 0 → 48000.
    uint32_t sample_rate;
    // Path to the omniphony YAML config (drives bridge path, speaker layout +
    // all render params). NULL → the shared default config used by the orender
    // CLI + studio (`~/.config/omniphony/config.yaml`).
    const char *config_yaml_path;
    // Optional speaker-layout YAML path overriding the config. NULL → use the
    // config's embedded layout, else the 7.1.4 preset. A config that renders
    // a room on the headphones (`output_mode: binaural`, `hrir_source:
    // brir`) is built on the room's loudspeakers whatever this says, when
    // the room can be read; this stays the layout a save writes.
    const char *speaker_layout_path;
    // Optional decoder bridge plugins (the `*_bridge.so` files of the input
    // formats' bridges) overriding the config: one path, or a path list in
    // the platform's syntax (`:` on Unix, `;` on Windows), in load order.
    // NULL → the config YAML's `render.bridge_path(s)`; when that is unset
    // too, the engine loads every `*_bridge.{so,dll,dylib}` of the first
    // folder holding one: next to the host executable, then
    // `$ORENDER_BRIDGE_DIR`, then the system plugin directory
    // (`/usr/lib/orender` on Unix) — for library hosts as for the CLI. A path
    // given here or in the config must name an existing file (a relative one
    // is tried against the working directory, then the executable's
    // directory); it is never replaced by a discovered bridge.
    const char *bridge_path;
    // Codec identifier of the raw access units the host will feed (matches
    // the bridge's supported codec IDs, e.g. as used in FFmpeg/IEC958).
    // Disambiguates the bridge's raw transport (which carries no data-type
    // byte). NULL → the bridge sniffs the sync word.
    const char *codec;
    // Force the OSC live-control server on (non-zero). 0 → follow the
    // config's `render.osc`; when that is unset too, OSC defaults to on iff
    // no config file exists (a first start: Studio can then see the engine)
    // or `OMNIPHONY_OSC_PORT` is set (a workflow-assigned control port
    // implies the engine must be reachable there). An existing config without
    // the key keeps OSC off.
    int osc_enabled;
    // Incoming OSC port (0 → config `render.osc_rx_port`, else
    // `OMNIPHONY_OSC_PORT`, else 9000).
    uint16_t osc_port_in;
    // Outgoing/monitoring OSC port (0 → config `render.osc_port`, else
    // `OMNIPHONY_OSC_PORT`, else 9000).
    uint16_t osc_port_out;
    // Address the OSC control port listens on (NULL → config
    // `render.osc_bind`, else "127.0.0.1"). Only a loopback address or
    // "0.0.0.0" (every interface) is taken; anything else listens on
    // loopback.
    const char *osc_bind;
    // OSC monitoring target host.
    const char *osc_host;
} OrenderConfig;

#ifdef __cplusplus
extern "C" {
#endif // __cplusplus

// Create a session. Returns NULL on failure (bad config, missing bridge, etc.).
struct OrenderRenderer *orender_create(const struct OrenderConfig *cfg);

// Free a session created by `orender_create`. NULL is ignored.
void orender_destroy(struct OrenderRenderer *r);

// 1 while the current presentation carries dynamic objects, 0 while it is a
// plain multichannel stream, <0 on error.
//
// A live, observable fact about the stream (`docs/channel-object-contract.md`):
// it may flip in either direction mid-stream and must not be latched. Before
// the first decoded frame it reports the bridge's container-level guess.
// Hosts keep object-bearing tracks on the renderer regardless of the channel
// mode (a host cannot render objects); channel-based content follows
// `orender_channel_mode`.
int orender_has_objects(const struct OrenderRenderer *r);

// Deprecated alias of `orender_has_objects`, kept for hosts compiled
// against ABI minor < 6. Same values, same live semantics.
int orender_is_spatial(const struct OrenderRenderer *r);

// Dynamic object count of the last rendered frame (decoded channels minus the
// bed channels) for object-based content, `0` for plain multichannel, `-1` on
// a NULL handle / error. For the host's track info display. Meaningful after at
// least one `orender_process` call.
int orender_object_count(const struct OrenderRenderer *r);

// Dialogue normalisation level in dBFS (always ≤ 0) once the stream has
// declared it, or `INT32_MIN` when unknown / not yet seen (also on a NULL
// handle / error). For the host's track info display.
int orender_dialnorm_db(const struct OrenderRenderer *r);

// Write the bed channel labels of the last object-based frame (one
// `OrenderChannelLabel` byte per bed channel) so the host can show the bed
// composition (e.g. "LFE+11 objects").
//
// Same query/fill convention as `orender_channel_layout`: returns the bed
// channel count `N`; if `out_labels` is non-NULL and `cap >= N`, the first `N`
// bytes are filled (else nothing is written — call with `out_labels = NULL` to
// query `N`). `0` for plain multichannel / no bed / NULL handle / error.
uint32_t orender_bed_layout(const struct OrenderRenderer *r, uint8_t *out_labels, uint32_t cap);

// Write the name the bridge gives the current presentation's format, as a
// NUL-terminated UTF-8 string — `DTS-HD MA + DTS:X 7.1.4`,
// `DTS-HD MA + Auro-3D 11.1`, `Dolby TrueHD + Dolby Atmos`, `Dolby Digital
// Plus` — for the host's track info display. Declaration-level: it follows
// the channel labels (a lossy carrier whose spatial layer the bridge cannot
// read is named as the carrier alone), so poll it with the other track-info
// queries rather than latching it.
//
// Query/fill convention: returns the label's length `N` in bytes (without the
// terminator); if `out` is non-NULL and `cap > N`, the label and its NUL are
// written (else nothing is written — call with `out = NULL` to query `N`).
// `0` when the bridge states no name (the host composes its own), and on a
// NULL handle / error.
uint32_t orender_source_label(const struct OrenderRenderer *r, char *out, uint32_t cap);

// Write how the last frames reached the headphones, as a host shows it, as
// a NUL-terminated string: `room:N` while a room of `N` loudspeakers
// convolves, `cascade:N` while objects are panned onto `N` virtual
// loudspeakers for the HRTF stage (a room's own while it loads), `direct`
// when each object is convolved as a direction of its own, `speakers:N`
// for speaker output. It follows the session, not the host's settings: a
// config that chose a room or a mode is reported as rendered. Live, like
// `orender_hrir_in_use`.
//
// Query/fill convention as `orender_source_label`: returns the length `N`
// without the terminator and writes only when `out` is non-NULL and
// `cap > N`. 0 on a NULL handle / error.
uint32_t orender_render_path(const struct OrenderRenderer *r, char *out, uint32_t cap);

// Write the selector of the HRIR set the binaural renderer is convolving
// with — `saf` (the embedded KEMAR set), `sofa`, `brir`, `synthetic`,
// `pinna` or `prtf`, the same words `hrir_source` takes in the config — as a
// NUL-terminated string. It names the set in use, not the one configured: a
// SOFA file that could not be loaded reports `saf`, the set the build fell
// back to. Live: a set can be built off the audio thread while another plays,
// so the answer can move from `saf` to `sofa` a moment into the stream; poll
// it with the other per-frame queries rather than latching the first value.
//
// `brir` means the last rendered frame was convolved with a room. While a
// room loads, or when it could not be loaded, the HRTF stage renders its
// virtual array on the embedded set and this reads `saf`;
// `orender_brir_state` tells the two apart.
//
// Query/fill convention as `orender_source_label`: returns the length `N`
// without the terminator and writes only when `out` is non-NULL and
// `cap > N`. 0 on a NULL handle / error.
uint32_t orender_hrir_in_use(const struct OrenderRenderer *r, char *out, uint32_t cap);

// Where the headphone session's room (a `brir` HRIR source) stands: 0 no
// room selected (or the output is not binaural), 1 loading, 2 resident, 3
// refused — the reason is in the log. While it loads and after it is
// refused, the HRTF stage renders the virtual array on the embedded set
// (`orender_hrir_in_use` reads `saf`). Live, like `orender_hrir_in_use`: a
// prepared room is loaded while the session opens, so it is resident (or
// refused) from the start; a room-response SOFA file is requested with the
// first rendered block and loaded off the audio thread. -1 on a NULL handle
// or an internal error.
//
// # Safety
// `r` is NULL or a live `orender_create` handle.
int orender_brir_state(const struct OrenderRenderer *r);

// Prepare a measured room for this engine, once, so a session loads it in a
// fraction of the time and memory the SOFA file takes.
//
// `sofa` holds `len` bytes of a room-response SOFA file (`MultiSpeakerBRIR`,
// or a per-direction set with room-length responses). They are described
// first, as `orender_sofa_describe` describes them, and taken as a room
// only when the room stage takes them; one pass over them serves both, so
// a host that chooses a room asks this alone rather than describing the
// file and then preparing it. The head orientation nearest straight ahead
// is kept, which is what a session without head tracking renders, and the
// result is checked to load and to make a speaker layout. It is written to
// `out_path` through `out_path.part`, renamed into place, so a failure
// leaves any previous file there untouched. Two calls at once for one
// `out_path` share that `.part`: one of them can fail, and a room read
// before it is whole is refused.
//
// A session given the prepared file as its `brir_sofa_path` renders it
// exactly as it renders the SOFA file without head tracking, and builds its
// virtual array on the room's loudspeakers from the start.
//
// The room carries the identity of the SOFA bytes it was made from (their
// length and FNV-1a hash), which `orender_sofa_describe` reports for the
// room and for a SOFA file alike. `kept_path` (NULL allowed) names the room
// a host keeps for the file: when it is a room this engine reads, prepared
// from these same bytes, nothing is prepared or written and it stays the
// room. A room is of one format, which this engine reads and no other; a
// room of another (an older engine's) is refused where it is loaded or
// described, and is prepared again from its file.
//
// `summary` (NULL allowed) receives a NUL-terminated line, cut to `cap`
// bytes. When the bytes could be described: `orender_sofa_describe`'s line
// for them, and on success the prepared room's `seconds=` (its longest
// response) and `bytes=` (the file's size) before its `reason=`. Otherwise:
// the reason.
//
// Returns 0 when the room is prepared, 1 when `kept_path` already holds it,
// 2 when the room stage does not take the bytes (an HRTF set, a prepared
// room, or neither: the line says which and why), -1 when they are not a
// usable room response (or this build has no SOFA support), -2 when the
// prepared file cannot be written, -3 on a NULL argument or an internal
// error.
//
// # Safety
// `sofa` holds `len` readable bytes; `kept_path` is NULL or a NUL-terminated
// path, and `out_path` is one; `summary` is NULL or holds `cap` writable
// bytes.
int orender_brir_prepare(const uint8_t *sofa,
                         uintptr_t len,
                         const char *kept_path,
                         const char *out_path,
                         char *summary,
                         uint32_t cap);

// Build the finished HRIR grid of the SOFA set at `sofa_path` now and keep
// it in `grid_path`, as a session would whose `binaural.hrtf_grid_cache` is
// `{ path: grid_path, sample_rate, diffuse_field_eq }` - so that a host can
// do it when the set is chosen, and the first session at that rate and
// setting plays the set from the start instead of after the seconds its
// grid takes to build. A grid is of one format, which this engine writes
// and reads and no other, and carries the identity of the SOFA bytes it
// was built from (as `orender_sofa_describe` reports it).
//
// `grid_path` may name `{khz}` or `{rate}`, as the config's path does, and
// is then the file for `sample_rate`. Nothing is built when it already
// holds the grid of these SOFA bytes in this format, for this rate and
// setting; anything else there is built over. The file is written through
// `<file>.part`, renamed into place. Two writers at once, calls or sessions
// that keep their grid there, share it: one of them can fail, and a grid
// read before it is whole is refused.
//
// `summary` (NULL allowed) receives a NUL-terminated line, cut to `cap`
// bytes: `grid=built seconds=0.412 bytes=2097200` or `grid=kept
// bytes=2097200` on success, the reason otherwise.
//
// Returns 0 when the grid was built and kept, 1 when it was already kept,
// -1 when the file cannot be read or is not a set the HRTF stage loads, or
// `sample_rate` is not within 1 to 768 kHz (or this build has no SOFA
// support), -2 when the grid cannot be written, -3 on a NULL path or an
// internal error.
//
// # Safety
// `sofa_path` and `grid_path` are NUL-terminated paths; `summary` is NULL or
// holds `cap` writable bytes.
int orender_hrtf_prepare(const char *sofa_path,
                         const char *grid_path,
                         uint32_t sample_rate,
                         int diffuse_field_eq,
                         char *summary,
                         uint32_t cap);

// Say what a SOFA file or a prepared room holds, and which binaural stage
// takes it, before a host copies or prepares anything: a SOFA file's shape
// and geometry are read, never its responses, so a room set of hundreds of
// MB is described in a moment (a prepared room, a few MB, is read whole).
//
// `sofa` holds `len` bytes of the file. `out` (NULL allowed) receives a
// NUL-terminated line, cut to `cap` bytes:
// `hrtf=yes|no room=yes|no prepared=yes|no conventions=… measurements=M
// receivers=R emitters=E samples=N rate=… source=…`, then, for a room,
// `orientations=… speakers=S names=C,FL,FR,…`, and `reason=…` to the end
// of the line: why the stage that does not take the file refuses it, or
// for a file that suits neither, `as an HRTF set, …; as a room, …`, each
// stage's reason. Spaces in `conventions` are replaced by `_`.
//
// `source` is the SOFA file's identity, `<length>-<16 hex digits>`: these
// bytes', or for a prepared room the file's it was made from. A prepared
// room and a finished HRIR grid (`orender_hrtf_prepare`) carry the identity
// of the file they were made from, so that a host can tell whether a file
// it is given is the one a room or grid it keeps was made from.
//
// The HRTF stage (`hrtf_sofa_path`) takes one direction per measurement
// and convolves the first few milliseconds of each; the room stage
// (`brir_sofa_path`, or `orender_brir_prepare`) takes up to 64 loudspeakers
// measured with their room. A multi-speaker room suits only the second, a
// free-field set of hundreds of directions only the first.
//
// Returns 1 when the HRTF stage takes the file, 2 when the room stage does,
// 3 when both do, 0 when neither does (the reason is in `out`), -1 when the
// bytes are neither a SOFA file this engine reads nor a prepared room of
// this engine's format (the reason is in `out`), -3 on a NULL `sofa` or an
// internal error.
//
// # Safety
// `sofa` holds `len` readable bytes; `out` is NULL or holds `cap` writable
// bytes.
int orender_sofa_describe(const uint8_t *sofa, uintptr_t len, char *out, uint32_t cap);

// Check a config file before handing it to `orender_create`, for a host
// that builds the config itself (for instance from a file its user edits)
// and wants to fall back to its own when the result is not one this engine
// takes as written.
//
// `orender_create` reads a config leniently: a file that does not parse is
// replaced by the defaults, a key this build does not know is kept and
// unused, and an option out of its range is clamped or ignored. This check
// is strict instead: the file must be one YAML mapping that reads as a
// config no newer build wrote, every key must be one this build knows, every
// number finite, every option the registry bounds in its range and one of its
// choices, in every profile and speaker layout alike, and an HRIR source that
// needs a file (`hrir_source: sofa` / `brir`) must name one that is there.
//
// It says what the file shows and builds nothing, so `orender_create` can
// still return NULL for a config it accepts: one whose gain tables are over
// the memory budget, whose Lua backend has no script, or whose decoder does
// not load. A host with another config falls back to it there too. Names
// only a plugin knows are not checked either: its parameters, and the
// decoder's `drc_mode`. Which keys a host leaves to its user is the host's
// policy. The file is only read, never written; one larger than 1 MiB is
// refused unread.
//
// `report` (NULL allowed) receives a NUL-terminated reason when the config is
// refused, cut to `cap` bytes; an empty string when it is accepted.
//
// Returns 0 when the config is accepted, -1 when it is refused or cannot be
// read (the reason in `report`), -3 on a NULL path or an internal error.
//
// # Safety
// `path` is a NUL-terminated path; `report` is NULL or holds `cap` writable
// bytes.
int orender_check_config(const char *path, char *report, uint32_t cap);

// Constant DSP latency of the output, in samples at the engine sample rate:
// how much later than its place in the stream the audio fed to
// `orender_process` emerges. The render's: 0 for the default filters;
// non-zero when the linear-phase FIR crossover sits on the rendered path,
// and in headphones (some 4 ms, more with a BRIR room). On top of it the
// decoder's, for a format whose decoding adds one (DD+ with Dolby Atmos,
// some 25 ms). The host should subtract `latency / sample_rate` from the
// presentation timestamps of rendered frames (or delay video by the same
// amount) to preserve A/V sync. May change mid-stream (live crossover /
// output-mode switch, a stream that starts or stops carrying objects), so
// poll it after every `orender_process` or `orender_drain` call that returns
// audio: it is that audio's, and when the delay changes within it, the one it
// starts with, as its timestamps are of its first sample. A host that plays
// the audio later keeps the value with it. Meaningful after the first
// `orender_process` call. 0 on a NULL handle / error.
uint64_t orender_output_latency_samples(const struct OrenderRenderer *r);

// Configured render mode for channel-based (non-object) content:
// 0 = host, 1 = spatial; <0 on error. When this is `host` (0) and
// `orender_has_objects` reports 0, the host should decline this track and fall
// back to its native decoder. Meaningful once the renderer is created (the mode
// comes from config / live params, not from the stream).
int orender_channel_mode(const struct OrenderRenderer *r);

// Override the channel render mode for non-object content at runtime (a
// per-host override of the config value): 0 = host, 1 = spatial. No-op on a
// NULL handle.
void orender_set_channel_mode(struct OrenderRenderer *r, int mode);

// Output channel mapping: 0 = by_index (positionless — output port N carries
// layout speaker N), 1 = by_name (positional — each channel tagged with its
// speaker position). <0 on error. The host uses this to choose between a
// positionless and a positional channel map.
int orender_channel_mapping(const struct OrenderRenderer *r);

// Override the output channel mapping at runtime: 0 = by_index, 1 = by_name.
// No-op on a NULL handle or an unknown code.
void orender_set_channel_mapping(struct OrenderRenderer *r, int mode);

// Number of output channels (speakers) the renderer produces, 0 on error.
uint32_t orender_channel_count(const struct OrenderRenderer *r);

// Write the active output layout's per-channel labels (one
// `OrenderChannelLabel` byte per speaker, in render order) so the host can
// build a channel map.
//
// Returns the channel count `N`. If `out_labels` is non-NULL and `cap >= N`,
// the first `N` bytes are filled with label discriminants; otherwise nothing is
// written — call with `out_labels = NULL` to query `N`, size a buffer, then
// call again. Each byte is an `OrenderChannelLabel` value (255 = Unknown).
// Returns 0 on error/NULL handle.
uint32_t orender_channel_layout(const struct OrenderRenderer *r, uint8_t *out_labels, uint32_t cap);

// Sampling frequency (Hz) of the last decoded frame, or 0 before a rate is
// reported and on a NULL handle / error. Retained across same-stream seeks.
// This is distinct from the session rate the host configured: an extension
// such as DTS XLL can decode at 96 kHz over a 48 kHz core, and the renderer
// follows the stream's rate, so the audio comes back at this one. Poll after
// processing and reopen at this rate if needed, before playing mismatched-rate
// output.
uint32_t orender_decoded_sample_rate(const struct OrenderRenderer *r);

// Reset after a seek/discontinuity (flushes decoder + renderer state, keeps
// live params).
void orender_reset(struct OrenderRenderer *r);

// Push one raw encoded packet and render whatever frames it yields.
//
// The caller owns `out` (capacity `out_cap_samples` floats). On success the
// rendered interleaved samples are written there and `*out_frames` /
// `*out_channels` / `*out_pts_us` are set.
//
// Returns: 0 = OK (may be 0 frames — need more data), >0 = output buffer too
// small (nothing written; call again with the same packet and a larger
// buffer), <0 = error.
//
// The packet is decoded before its size is known, so a >0 return keeps the
// rendered audio and the retry hands it back without decoding the packet a
// second time. A host that moves on to the next packet instead loses this
// packet's audio, but the stream stays in step.
//
// `*out_pts_us` is where the returned audio sits in the stream, from the
// samples decoded since `orender_create` or the last `orender_reset`;
// `orender_output_packet_pts` gives the `pts_us` passed with the packet it
// was decoded from, carried through untouched (ABI.md, "Output timestamps").
//
// With the `decode_thread` option on (see `orender_set_option`) a packet's
// audio comes back from a later call - one packet's per call, about 30 ms of
// audio behind, or one packet if that is longer; occasionally two while the
// queue shrinks, so size `out` for two packets' audio (a smaller buffer gets
// the >0 return above and a retry) - or from `orender_drain`: take the
// timestamps from one of those two, not from the packet just passed in, and
// drain at end of stream. The same goes, inline too, for a host that lets the
// engine read ahead (`look_ahead` = `live`): while the user's
// `render.object_curves` option has it hold packets back, a packet's audio
// comes back half a second of audio later (when it does: see `look_ahead`
// under `orender_set_option`).
//
// An empty packet (`pkt_len` 0, `pkt` still not NULL) tells the decoder that
// the input ends, so that it gives what it was holding back: see
// `orender_drain`.
int orender_process(struct OrenderRenderer *r,
                    const uint8_t *pkt,
                    uintptr_t pkt_len,
                    int64_t pts_us,
                    float *out,
                    uintptr_t out_cap_samples,
                    uintptr_t *out_frames,
                    uint32_t *out_channels,
                    int64_t *out_pts_us);

// Render what the engine still holds, because the stream is over: with the
// `decode_thread` option on, or `look_ahead` in use, the packets it has been
// handed and not returned yet. One packet's audio per call, as
// `orender_process` returns it, so a buffer that fits one packet's audio fits
// a drain too: after the last packet, call it until it returns 0 frames, and
// play what each call returns.
//
// Not a reset: the renderer keeps its state, because this audio continues
// what came before. Once it has returned 0 frames it keeps returning 0 until
// new input. `out` and the out-parameters are as for `orender_process`.
//
// It tells the decoder nothing, so a host may call it between two packets
// (after an empty one, which says that the input ends, it asks a decoder that
// answered with metadata alone again).
// Audio that the decoder holds back until it knows what follows comes after an
// empty packet: at the end of the input, drain until 0 frames, pass one empty
// packet to `orender_process`, drain again, and repeat from the empty packet
// until neither gives a frame (ABI.md, "End of stream").
//
// Returns: 0 = OK (0 frames: nothing is left), >0 = output buffer too small
// (nothing written; call drain again with a larger buffer before sending
// more input — the audio is kept for it, and `orender_process` refuses
// input until it has been collected), <0 = error. `orender_reset`
// discards it.
int orender_drain(struct OrenderRenderer *r,
                  float *out,
                  uintptr_t out_cap_samples,
                  uintptr_t *out_frames,
                  uint32_t *out_channels,
                  int64_t *out_pts_us);

// The `pts_us` the host passed to `orender_process` with the packet whose
// audio the last `orender_process` or `orender_drain` call returned.
//
// Inline and with nothing held back, that is the packet the call was given.
// It is an earlier one with the `decode_thread` option on, a few calls
// earlier, and while the engine holds packets back (when it does: see
// `look_ahead` under `orender_set_option`), half a second of audio earlier,
// inline too. This says
// which packet it was, so a host that stamps its output with its input
// timestamps stamps it right. When a call returns two packets' audio, it is
// the first one's.
//
// Returns 1 and writes `*pts_us` when the last call returned audio; 0 when it
// returned none (nothing ready yet, a short buffer, end of drain) and after
// `orender_reset`; -1 on a NULL argument.
int orender_output_packet_pts(const struct OrenderRenderer *r, int64_t *pts_us);

// Render the spatial overlay for the given OSD resolution and copy the ASS
// `osd-overlay` payload into `out` (UTF-8, not nul-terminated).
//
// This *is* the overlay redraw: each call rebuilds the scene and advances the
// motion trails, so the host (the mpv Lua shim) must call it exactly once per
// redraw — typically on a periodic timer and on OSD resize. It also marks the
// overlay "active" so the engine starts feeding it (the engine does no overlay
// work until the first pull).
//
// Returns the number of bytes the payload needs. If `out` is non-NULL and
// `cap >= len`, the first `len` bytes are written; otherwise nothing is written
// (the host should grow its buffer and skip this redraw — the next one fits).
// A handful of KiB is always enough; the output is bounded. Returns 0 when the
// overlay is disabled, the resolution is zero, or there is nothing to draw.
//
// Handle-less by design: the overlay is a process-global singleton, and the Lua
// shim has no session handle (it `ffi.load`s this already-loaded library).
uintptr_t orender_overlay_ass(uint32_t res_x, uint32_t res_y, uint8_t *out, uintptr_t cap);

// Enable or disable the overlay (host keybind / script message). Disabling also
// makes the engine stop feeding it. `0` = off, non-zero = on.
void orender_overlay_set_enabled(int enabled);

// Drop all overlay scene state (object positions, levels, trails, labels)
// without touching the master enable. Used by a host that stops feeding the
// overlay — e.g. mpv routing channel audio to its native decoder in host mode —
// so the spatial overlay clears immediately instead of lingering on the last
// frame until the trails decay. The next pull after feeding resumes shows the
// live scene again; the user's overlay on/off preference is preserved.
void orender_overlay_clear(void);

// Suppress or resume *all* overlay drawing — the wireframe cube included — for a
// live session, independent of the master enable. A host that keeps the engine
// alive but is not spatial-rendering (mpv in host mode, decoding channel audio
// natively) sets `0` so the whole overlay disappears, and `1` when it resumes
// spatial rendering. `0` = not rendering (blank), non-zero = rendering.
void orender_overlay_set_rendering(int rendering);

// Flip the master enable and return the new state (1 = on, 0 = off).
int orender_overlay_toggle(void);

// Flip object-label visibility and return the new state (1 = on, 0 = off).
int orender_overlay_toggle_labels(void);

// Flip object visibility (markers + labels + trails + depth lines) and return
// the new state (1 = on, 0 = off).
int orender_overlay_toggle_objects(void);

// Flip whether motion trails are drawn and return the new state (1 = on,
// 0 = off). Clears the trail buffers when disabling.
int orender_overlay_toggle_trails(void);

// Flip the object energy heatmap and return the new state (1 = on, 0 = off).
int orender_overlay_toggle_heatmap(void);

// Advance the heatmap colour gradient to the next index (wraps 0..=4) and return
// the new index.
uint32_t orender_overlay_cycle_heatmap_colormap(void);

// Step the heatmap depth-plane count by `delta` (clamped to 1..=12) and return
// the new count.
uint32_t orender_overlay_adjust_heatmap_bands(int32_t delta);

// Render the object energy heatmap as a single flattened BGRA bitmap
// (premultiplied alpha) for mpv's `overlay-add`, drawn *under* the ASS overlay.
//
// On success copies `w*h*4` BGRA bytes into `out` and writes the geometry into
// `geom` (6 × i32: `[x, y, w, h, dw, dh]` — top-left position, source size, and
// the on-screen display size mpv scales the source to), then returns the number
// of bytes written. Returns 0 — and writes nothing — when the overlay is
// disabled, the resolution is zero, the buffers are too small, or there is no
// audible object. The bitmap is bounded (`FIELD_BITMAP_MAX²·4` ≈ 256 KiB).
//
// Read-only with respect to the scene: unlike `orender_overlay_ass`, this does
// not advance trails or the pull clock (the ASS pull already does), so the host
// may call it alongside the ASS redraw.
uintptr_t orender_overlay_heatmap_bgra(uint32_t res_x,
                                       uint32_t res_y,
                                       uint8_t *out,
                                       uintptr_t cap,
                                       int32_t *geom);

// ABI major version of the loaded library (see `ORENDER_ABI_MAJOR`). A
// consumer must refuse a library whose major differs from the one it was
// compiled against.
uint32_t orender_version_major(void);

// ABI minor version of the loaded library (backwards-compatible additions;
// see `ORENDER_ABI_MINOR`). For logging — gate features on symbol presence.
uint32_t orender_version_minor(void);

// Human-readable build identifier of the loaded library:
// `"<crate-version> <git-describe> (built <timestamp>)"`. Static storage,
// never NULL (a fixed placeholder if the identifier cannot be built) — for
// host logs, so "which engine did I actually load" is one
// log line instead of a debugging session.
const char *orender_build_id(void);

// Set a named runtime option on a session — the additive evolution path for
// the frozen `OrenderConfig`: new knobs get a string key here instead of a
// struct field, so consumers compiled against older headers keep working and
// newer consumers can probe.
//
// Returns 0 on success, -1 for an unknown key (also how a consumer probes
// whether this build supports a key), -2 for an invalid value, -3 on a NULL
// handle/argument or internal error.
//
// Keys:
//
// - `decode_thread` = `on` | `off` | `live` (ABI 0.10, `live` since 0.11;
//   default `off`): decode on a thread of its own, overlapping the render, so
//   the two share the work across two cores. With it on, a packet's audio
//   comes back from a later `orender_process` call (one packet's per call,
//   about 30 ms of audio behind, or one packet if that is longer;
//   occasionally two while the queue shrinks) or from
//   `orender_drain`, so only a host that takes its timestamps from what the
//   call returns (`*out_pts_us` or `orender_output_packet_pts`, see
//   `orender_process`) and drains at end of stream should turn it on.
//   `on` and `off` force it: switch them while nothing is in flight — right
//   after `orender_create`, after `orender_reset`, or once
//   `orender_drain` has returned 0 frames; turning it off with packets
//   still on the thread returns -2. `live` hands the choice to the user's
//   `render.decode_thread` option (config.yaml, Studio, OSC), which the
//   engine then follows at packet boundaries, winding the thread down a
//   packet per call when it is turned off mid-stream.
// - `heard_us` = a decimal integer (ABI 0.12): where the listener is, in the
//   microseconds `*out_pts_us` counts — so from 0 after `orender_reset`. A
//   host that buffers the rendered audio plays it later than it renders it;
//   reported as the audio plays, it reaches OSC clients as
//   `/omniphony/playout/heard`, so a client such as Studio can show each block
//   when it is heard rather than when it was rendered. The engine holds
//   nothing back. A host that never sets it changes nothing.
// - `look_ahead` = `off` | `live` (ABI 0.13; default `off`): with `live`, the
//   engine may hold half a second of decoded packets back while the user's
//   `render.object_curves` option (config.yaml, Studio, OSC) is on and the
//   bridge does not give positions as angles, which the option leaves alone, as
//   it does everything while the ramp mode is `off` or `interp`. A
//   packet's audio then comes back that much later, as with `decode_thread`
//   and on the same conditions: from a later `orender_process` call (one
//   packet's per call, two at most while what is held goes down) or from
//   `orender_drain`. `off` says that what plays cannot be read ahead of, a
//   live input: it plays as it comes. `/omniphony/state/input` says why the
//   option does nothing: `live_input` then, `unsupported` for a host that
//   never sets this key, which holds nothing back either. It can be set at
//   any time; what is held then comes back over the next calls.
int orender_set_option(struct OrenderRenderer *r, const char *key, const char *value);

#ifdef __cplusplus
}  // extern "C"
#endif  // __cplusplus

#endif  /* ORENDER_H */
