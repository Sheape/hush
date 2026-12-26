# GPUI measurements

The prototype ran on an M1 Pro on 2026-12-25. Rust 1.99.1 failed to compile `gpui-pre-macros` with E0658. Rust 1.100.0 built it. Software Vulkan also rendered offscreen on Debian 13 arm64.

## Avatars

The original 200-avatar test measured 0.2 ms of CPU time with cached image objects, 4.7–5.6 ms with prebuilt paths and 13–14 ms with paths rebuilt each frame. A 28-point avatar took 0.7–1.1 ms and 12 KB to rasterize. An unsized SVG with the 2400-unit view box took 145–200 ms and about 90 MB. Size the SVG before rasterizing.

## Rendering

GPUI Fast can reuse a root while repainting a child. GPUI Base 1.1.0 then accumulates text snapshots in test builds until the root renders again. `Stage::run` starts a fresh observation frame on every simulated step. The release build excludes these snapshots.

`examples/frames.rs` warms up for 100 steps, then measures main-thread CPU over 1,200 simulated 50 ms steps. Each step may draw multiple frames. Use the same build profile and workload when comparing results. Measure native GPU timing separately.

The real macOS compositor draws the glass and native players on separate surfaces. Offscreen PNGs exercise the fallback. Check placement and playback in a native window.
