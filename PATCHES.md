# Patches against nice-plug 0.4.2

This branch (`sauceeq/0.4.2-mono`) starts at `91ba75d2`, the commit the `nice-plug` 0.4.2 crate was
published from, and carries the changes below. SauceEQ pins it by `rev` through
`[patch.crates-io]` for `nice-plug`, `nice-plug-core` and `nice-plug-derive` (one copy of each in
its `Cargo.lock`). Only `crates/nice-plug` changes; the other crates are as published.

## 1. VST3: empty main arrangements adapt to a mono layout

Files: `crates/nice-plug/src/wrapper/vst3/bus_layout.rs` (new),
`crates/nice-plug/src/wrapper/vst3/wrapper.rs` (`setBusArrangements()`),
`crates/nice-plug/src/wrapper/vst3.rs` (the module line).

Symptom: in Ardour 9.10 a plugin whose default layout is stereo and which also offers mono stays
stereo on a mono track; Ardour copies the one channel into both inputs ("Split").

Cause: for a mono track Ardour builds VST3's `kMono` bit (`1 << 19`) and then masks it with the bus
width it cached from the default layout (2, mask `0b11`), so both main arrangements arrive as `0`
(`libs/ardour/vst3_plugin.cc`, `VST3PI::request_bus_layout()`). nice-plug matches layouts by
counting set bits, nothing matches, and the request is refused, so the default layout stays.

Change:
- The matcher moves, unchanged in its rule, into a pure function over slices,
  `bus_layout::match_layout(layouts, ins, outs) -> Option<(AudioIOLayout, LayoutMatch)>`.
  `setBusArrangements()` builds the slices from the host's pointers and maps `Exact` to
  `kResultOk` and `Adapted` to `kResultFalse`.
- A fallback runs only when no layout matched: if every proposed **main** arrangement is empty
  (`0`, or the bus is absent) and a layout exists with the request's bus counts and one main input
  and one main output channel, the first such layout is selected and stored, and the call returns
  `kResultFalse`. That is the VST3 contract for "not accepted, but adapted"
  (`ivstaudioprocessor.h`, `setBusArrangements`); hosts re-read the busses. Aux arrangements are not
  judged and the chosen layout keeps its aux ports.
- Side effect of the slices: where 0.4.2 read past the host's arrays (a layout without a main
  output when `num_outs == 0`; an aux index past the end), the slice version reads nothing and
  treats the bus as absent (`0`) or as not matching. Every in-bounds request gets the 0.4.2 answer.

Not changed: the inverted aux start index (`if has_main { 0 } else { 1 }`, the opposite of the rest
of the wrapper) is kept as in 0.4.2 and marked `N1 (0.8)`; SauceEQ's sidechain work fixes it.

Tests: `cargo test -p nice-plug --lib bus_layout` (7 tests: stereo and `kMono` match exactly; an
empty request adapts to mono; `[0x3],[0]`, `[0],[0x3]` and a 3-channel request stay refused; an
empty request on a plugin without a 1 / 1 layout, or with other bus counts, is refused; the
fallback keeps an aux port).

Drop this patch once Ardour applies its mono special case per bus after the mask (as its
`enable_io()` already does), or upstream nice-plug takes an equivalent fallback.
