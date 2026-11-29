//! Matching the bus arrangements a host proposes in `setBusArrangements()` against the plugin's
//! [`AUDIO_IO_LAYOUTS`][nice_plug_core::plugin::Plugin::AUDIO_IO_LAYOUTS].
//!
//! This is a pure function over slices so it can be tested without a COM object. The wrapper only
//! builds the slices and maps the result to a return code: [`LayoutMatch::Exact`] to `kResultOk`
//! and [`LayoutMatch::Adapted`] to `kResultFalse` (the VST3 contract for "the plugin does not
//! accept these arrangements, but adapted its own buses to them").

use nice_plug_core::audio_setup::AudioIOLayout;
use std::num::NonZeroU32;
use vst3::Steinberg::Vst::SpeakerArrangement;

/// How a layout was found for a host's proposed arrangements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutMatch {
    /// The layout's bus counts and per-bus channel counts equal the request.
    Exact,
    /// No layout equals the request; the plugin switched to the nearest layout it has. Only the
    /// empty-main-buses-to-mono fallback produces this, see [`adapt_empty_main_to_mono()`].
    Adapted,
}

/// The number of input and output busses a layout has.
fn bus_counts(layout: &AudioIOLayout) -> (usize, usize) {
    (
        usize::from(layout.main_input_channels.is_some()) + layout.aux_input_ports.len(),
        usize::from(layout.main_output_channels.is_some()) + layout.aux_output_ports.len(),
    )
}

/// Find the layout for the host's proposed input and output arrangements. The first layout that
/// matches exactly wins. If none does, the narrow fallback in [`adapt_empty_main_to_mono()`]
/// may pick one.
pub fn match_layout(
    layouts: &[AudioIOLayout],
    ins: &[SpeakerArrangement],
    outs: &[SpeakerArrangement],
) -> Option<(AudioIOLayout, LayoutMatch)> {
    if let Some(layout) = layouts
        .iter()
        .find(|layout| matches_exactly(layout, ins, outs))
    {
        return Some((*layout, LayoutMatch::Exact));
    }

    adapt_empty_main_to_mono(layouts, ins, outs).map(|layout| (layout, LayoutMatch::Adapted))
}

/// nice-plug 0.4.2's matching rule, unchanged: the bus counts must be equal, and every bus's
/// channel count must equal the number of set speaker bits. The speaker bits themselves are
/// ignored.
fn matches_exactly(
    layout: &AudioIOLayout,
    ins: &[SpeakerArrangement],
    outs: &[SpeakerArrangement],
) -> bool {
    // If the number of ports/busses doesn't match then we can immediately discard the layout.
    // VST3 doesn't allow for optional switchable ports like CLAP does. Only the channel counts can
    // change.
    if bus_counts(layout) != (ins.len(), outs.len()) {
        return false;
    }

    // NOTE: We completely ignore the speaker arrangements and only look at the channel counts
    //       here. This may cause issues at some point, but it works for now.
    let has_main_input = layout.main_input_channels.is_some();
    // N1 (0.8): inverted, everywhere else in the wrapper this is `{ 1 } else { 0 }`. Kept as in
    // 0.4.2 here; the sidechain work fixes it.
    let aux_input_start_idx = if has_main_input { 0 } else { 1 };
    if let Some(channels) = layout.main_input_channels
        && ins.first().map(|arr| arr.count_ones()) != Some(channels.get())
    {
        return false;
    }
    for (aux_input_idx, channel_count) in layout.aux_input_ports.iter().enumerate() {
        if ins
            .get(aux_input_idx + aux_input_start_idx)
            .map(|arr| arr.count_ones())
            != Some(channel_count.get())
        {
            return false;
        }
    }

    let has_main_output = layout.main_output_channels.is_some();
    // N1 (0.8): inverted, as above.
    let aux_output_start_idx = if has_main_output { 0 } else { 1 };
    if outs.first().map_or(0, |arr| arr.count_ones())
        != layout
            .main_output_channels
            .map(NonZeroU32::get)
            .unwrap_or_default()
    {
        return false;
    }
    for (aux_output_idx, channel_count) in layout.aux_output_ports.iter().enumerate() {
        if outs
            .get(aux_output_idx + aux_output_start_idx)
            .map(|arr| arr.count_ones())
            != Some(channel_count.get())
        {
            return false;
        }
    }

    true
}

/// The fallback for a request that matched nothing: if every proposed main arrangement is empty
/// (`0`, or the bus is absent), pick the first layout with the request's bus counts and one main
/// input and one main output channel.
///
/// Ardour 9.10 sends exactly this for a mono track: it builds the `kMono` bit (`1 << 19`) and then
/// masks it with the bus width cached from the default layout, which leaves `0` on both main
/// busses (`libs/ardour/vst3_plugin.cc`, `VST3PI::request_bus_layout()`). Without this fallback
/// the request is refused and the plugin stays on its default (usually stereo) layout, and Ardour
/// copies the mono signal into both inputs.
///
/// Only the main busses are judged; a chosen layout keeps its aux ports. Bus 0 is taken as the
/// main bus: a layout without a main bus can never be chosen here (it needs one main input and one
/// main output channel), so for every layout this can select, bus 0 is its main bus.
fn adapt_empty_main_to_mono(
    layouts: &[AudioIOLayout],
    ins: &[SpeakerArrangement],
    outs: &[SpeakerArrangement],
) -> Option<AudioIOLayout> {
    let main_input_empty = ins.first().copied().unwrap_or(0) == 0;
    let main_output_empty = outs.first().copied().unwrap_or(0) == 0;
    if !(main_input_empty && main_output_empty) {
        return None;
    }

    layouts
        .iter()
        .find(|layout| {
            bus_counts(layout) == (ins.len(), outs.len())
                && layout.main_input_channels.map(NonZeroU32::get) == Some(1)
                && layout.main_output_channels.map(NonZeroU32::get) == Some(1)
        })
        .copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use nice_plug_core::audio_setup::new_nonzero_u32;

    /// VST3's `kMono` speaker bit, `vstspeaker.h` (`kSpeakerM = 1 << 19`).
    const K_MONO: SpeakerArrangement = 1 << 19;
    /// VST3's `kStereo`, left and right (`kSpeakerL | kSpeakerR`).
    const K_STEREO: SpeakerArrangement = 0b11;
    /// VST3's `kEmpty`.
    const K_EMPTY: SpeakerArrangement = 0;

    const STEREO: AudioIOLayout = AudioIOLayout {
        main_input_channels: Some(new_nonzero_u32(2)),
        main_output_channels: Some(new_nonzero_u32(2)),
        ..AudioIOLayout::const_default()
    };
    const MONO: AudioIOLayout = AudioIOLayout {
        main_input_channels: Some(new_nonzero_u32(1)),
        main_output_channels: Some(new_nonzero_u32(1)),
        ..AudioIOLayout::const_default()
    };
    const STEREO_THEN_MONO: &[AudioIOLayout] = &[STEREO, MONO];

    #[test]
    fn stereo_request_matches_stereo_exactly() {
        assert_eq!(
            match_layout(STEREO_THEN_MONO, &[K_STEREO], &[K_STEREO]),
            Some((STEREO, LayoutMatch::Exact))
        );
    }

    #[test]
    fn mono_request_matches_mono_exactly() {
        assert_eq!(
            match_layout(STEREO_THEN_MONO, &[K_MONO], &[K_MONO]),
            Some((MONO, LayoutMatch::Exact))
        );
    }

    #[test]
    fn empty_main_busses_adapt_to_mono() {
        assert_eq!(
            match_layout(STEREO_THEN_MONO, &[K_EMPTY], &[K_EMPTY]),
            Some((MONO, LayoutMatch::Adapted))
        );
    }

    #[test]
    fn a_non_empty_refused_request_stays_refused() {
        // Ardour sends `[0x3], [0]` and `[0], [0x3]` for custom pin configurations (2 in / 1 out
        // and 1 in / 2 out masked with a cached width of 2). Neither may take the fallback.
        assert_eq!(
            match_layout(STEREO_THEN_MONO, &[K_STEREO], &[K_EMPTY]),
            None
        );
        assert_eq!(
            match_layout(STEREO_THEN_MONO, &[K_EMPTY], &[K_STEREO]),
            None
        );
        assert_eq!(match_layout(STEREO_THEN_MONO, &[0b111], &[0b111]), None);
    }

    #[test]
    fn empty_request_without_a_mono_layout_is_refused() {
        assert_eq!(match_layout(&[STEREO], &[K_EMPTY], &[K_EMPTY]), None);
    }

    #[test]
    fn empty_request_with_other_bus_counts_is_refused() {
        // No busses at all, or one bus too many: the bus counts must still equal a layout's.
        assert_eq!(match_layout(STEREO_THEN_MONO, &[], &[]), None);
        assert_eq!(
            match_layout(STEREO_THEN_MONO, &[K_EMPTY, K_EMPTY], &[K_EMPTY]),
            None
        );
    }

    #[test]
    fn the_fallback_keeps_the_aux_port() {
        const AUX: &[NonZeroU32] = &[new_nonzero_u32(2)];
        const STEREO_AUX: AudioIOLayout = AudioIOLayout {
            aux_input_ports: AUX,
            ..STEREO
        };
        const MONO_AUX: AudioIOLayout = AudioIOLayout {
            aux_input_ports: AUX,
            ..MONO
        };
        // A mono track with a stereo sidechain, as Ardour 9.10 masks it: main empty, aux stereo.
        assert_eq!(
            match_layout(&[STEREO_AUX, MONO_AUX], &[K_EMPTY, K_STEREO], &[K_EMPTY]),
            Some((MONO_AUX, LayoutMatch::Adapted))
        );
    }
}
