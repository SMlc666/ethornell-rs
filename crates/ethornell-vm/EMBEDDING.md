# Embedding Ethornell

Use the same VM as the standalone player. The host owns the event loop,
window, input devices, audio output and storage. The VM handles game logic,
asset lookup, native saves, composition and mixing.

```toml
[dependencies]
ethornell-vm = { git = "https://github.com/xmoezzz/ethornell-rs", default-features = false, features = ["embedded"] }
```

Commit the host's `Cargo.lock`. Run `cargo update -p ethornell-vm` to pick up
upstream changes and run the host's integration tests before committing the
new lockfile. For local development, replace `git` with
`path = "../ethornell-rs/crates/ethornell-vm"` relative to the host manifest.

Use `embedded-core` instead when the host owns all presentation and needs
only CPU frames, host PCM and storage. It excludes the wgpu renderer,
window-handle integration, window loop, device audio and Flash. The original
`embedded` feature still enables the wgpu presenter via `gpu-wgpu`, and
still excludes winit, CPAL and Ruffle. Add `flash` for the Ruffle backend on
supported targets. The existing `runtime` feature includes `embedded`,
`flash` and `device-audio`. Embedded constructors always use host PCM or
silent output, even when another crate enables desktop audio. Console
frontends keep their native GPU provider (no wgpu dependency).

## Start a session

The [first-frame example](examples/embedded.rs) uses only the public API.
On Unix systems with directory descriptors, pass the game directory and
a separate existing directory for saves.

```sh
cargo run -p ethornell-vm --no-default-features --features embedded-core --example embedded -- /path/to/game /path/to/saves
```

- Use `HostRuntime::create_embedded(HostConfig::new(game, saves))` for local
  files. Use `create_with_bootstrap` to specify an `archive:entry` or loose
  script. The default `system.arc:ipl._bp` enables native locale selection.
- Use `create_with_storage` for host-managed storage, including Windows and
  remote files. Pass a config, bootstrap string, resource provider, save
  store and the initial list of saved paths and bytes. Each session needs
  its own writable store. Keep the host's storage available until drop.
- To supply a font, set `font_data` and `font_face_index` on the config.
  Font bytes take precedence over `font_path` and automatic discovery.

The [integration tests](tests/embedded.rs) show both storage traits in
`ethornell_vm::runtime::hosted_files`. Implement `ResourceFiles::list` with
relative slash-separated names and byte lengths. Return a seekable
`ArchiveSource` from `open` so the engine can read part of an archive.
`UserStore::persist` receives each changed file or `None` for deletion.
Override `try_persist` to report write failures and `persist_cache` if cache
writes need separate treatment. For games that save to custom paths
under the install root, return true from `UserStore::overlay_install_root`.
This redirects native user-file operations to private storage. It leaves
the resource provider read-only.

## Drive the game

1. Call `step(now_ns)` with an absolute monotonic timestamp in nanoseconds.
   The first call sets the clock origin. Use `pause(1)` to suspend and
   `pause(0)` to resume.
2. Send `input(kind, x, y, code, value)` in logical game coordinates from
   `logical_size()`, including when the GPU target is scaled. Kinds 1–7
   represent motion, button down, button up, key down, key up, wheel and
   cancel. Button 1 is left click. Key code 13 is Enter.
3. Drain `take_pcm()` after every step, even when the image is unchanged.
   It returns accumulated stereo pairs of f32 samples at 48 kHz. Set
   `silent = true` to run without mixing.
4. Drain `poll_event()`. Kind 1 reports status, 3 signals closure and 4
   updates the window title. Answer confirmation requests (2) with
   `complete_request`. Read a dialog (5) with `request_payload` and return
   the JSON response through `complete_dialog` using the same request ID.
5. To exit, call `request_close()` and keep stepping and handling requests
   so the game can run its own close procedure. Drop the session after
   `is_closed()` returns true. A game can cancel the close.

## Present a frame

The default CPU path returns the latest changed RGBA frame from
`take_frame_lease()`. Keep the previous lease when it returns `None`.
The lease owns a shared immutable compositor allocation: `width()`,
`height()` and `rgba()` expose tightly packed RGBA8 rows without copying
the CPU frame or tying its lifetime to the next VM step. Cloning the lease
is cheap. A lease remains valid after further updates or session teardown.
Upload while the lease is alive, then release it when the consumer is done.
The historical `take_frame()` API remains compatible for existing hosts
expecting `Arc<[u8]>`; that representation incurs a full pixel copy only
when explicitly requested.

With `embedded` (or `gpu-wgpu`) and wgpu 30.0.1, call
`attach_graphics(&device, &queue, format, width, height)`. After stepping,
call `render_to(&view, &mut encoder)` with a matching single-sample render
attachment. Append any host overlays, submit the encoder and present in
the host. Call `resize_surface` when the target size changes. Use
`detach_graphics()` to resume CPU output.

### Host-owned compositor

An embedding host can compile the native display tree into an ordered
presentation plan instead of asking Ethornell to draw a complete CPU
frame. With `embedded-core`, call `enable_render_plan(Box<dyn
HostTextureSink>)` on a fresh session before its first step or graphical
attachment. The host implements immutable texture storage and budgets;
the VM keeps native graph/bitmap operations, font rasterization and text
effects, display scheduling, resource decoding, input and mixing.

After each step, take `take_render_plan()`. The returned plan has a
logical canvas size, monotonically increasing native frame sequence,
complete ordered bitmap draws, and a complete set of exact texture
stream/ID/revision descriptors. No CPU framebuffer is produced in this
mode. Resolve all texture descriptors against the host's store before
allowing another native step, and retain the corresponding immutable
leases while a consumer uses the frame. Do not bind a stale command to
newer pixels of the same numeric slot. No delta or unchanged frame is
reported when no native presentation is due; retain the previous image.
A forced native redraw emits another plan without inventing texture
changes.

Each bitmap draw preserves destination rotation or affine quad, normalized
source rectangle, clipping, native source alpha, opacity, sampling and
blend mode. Text commands are lowered with the same logical-resolution
font/style/glow rasterizer used by the standalone renderer. The typed
blend distinguishes recovered operations from unrecovered raw selectors;
a strict host must reject unsupported selectors or explicitly select an
independently justified fallback. HiDPI and switching a live session
between CPU/device/plan modes are not silently emulated.

`HostTextureSink` is called only on the session owner thread. A borrowed
native image is valid for the call; owned glyph images are transferred
without a second pixel allocation. The host controls the cache budget
and rejects unsupported/over-budget resources rather than silently
dropping a draw. The VM rejects inconsistent stream, identity,
dimensions, revisions and malformed geometry; after a failed packet
session, restart rather than display a partially updated old plan.
