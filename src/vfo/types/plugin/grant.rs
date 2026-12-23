//! What ShellSDR gives for a plugin's plan (spec 47.6): which channels, at
//! which rate, and how each is cut out of the band (an oscillator, the
//! halving channelizer, a resampler when the rate must be exact or no
//! halving lands in the accepted range).

use num_complex::Complex32;
use shellsdr_plugin::{Grant, GrantedChannel, Plan, Refused};

use crate::dsp::channelizer::Channelizer;
use crate::dsp::nco::Nco;
use crate::dsp::resampler::Resampler;

/// The part of the band channels may lie in (as HFDL and ALE).
pub const SPAN_OF_RATE: f64 = 0.9;
/// The most channels one VFO is given (as ALE's limit).
pub const MAX_CHANNELS: usize = 64;

/// How one granted channel is made.
#[derive(Debug, Clone, PartialEq)]
pub struct Recipe {
    pub key: String,
    pub hz: f64,
    /// The rate after halving (`source / 2^k`).
    pub halved_hz: f64,
    /// The rate given: `halved_hz`, or a resampler's output.
    pub rate_hz: f64,
}

impl Recipe {
    pub fn resampled(&self) -> bool {
        self.rate_hz != self.halved_hz
    }
}

/// The grant for `plan` of a VFO at `vfo_hz` in IQ at `rate` centred at
/// `center_hz`, with the recipes of the granted channels (same order).
pub fn grant(plan: &Plan, vfo_hz: f64, center_hz: f64, rate: f64) -> (Grant, Vec<Recipe>) {
    let half = rate * SPAN_OF_RATE / 2.0;
    let (lo, hi) = (center_hz - half, center_hz + half);
    let mut g = Grant {
        vfo_hz,
        center_hz,
        source_rate_hz: rate,
        audio: plan.audio,
        stereo: plan.audio && plan.stereo,
        wideband: plan.wideband,
        ..Grant::default()
    };
    let mut recipes = Vec::new();
    let refuse = |g: &mut Grant, key: &str, why: String| {
        g.refused.push(Refused {
            key: key.to_string(),
            reason: why,
        })
    };
    if plan.wideband {
        return (g, recipes);
    }
    for c in &plan.channels {
        if recipes.len() >= MAX_CHANNELS {
            let n = plan.channels.len();
            refuse(&mut g, &c.key, format!("{MAX_CHANNELS} of {n} channels"));
            continue;
        }
        let w = c.bandwidth_hz.max(0.0) / 2.0;
        if c.hz - w < lo || c.hz + w > hi {
            refuse(&mut g, &c.key, "outside the band".into());
            continue;
        }
        match pick_rate(rate, c.rate_hz, c.min_rate_hz, c.max_rate_hz, c.exact) {
            Some((halved, given)) => {
                g.channels.push(GrantedChannel {
                    key: c.key.clone(),
                    hz: c.hz,
                    rate_hz: given,
                });
                recipes.push(Recipe {
                    key: c.key.clone(),
                    hz: c.hz,
                    halved_hz: halved,
                    rate_hz: given,
                });
            }
            None => refuse(
                &mut g,
                &c.key,
                format!(
                    "the band's rate {rate:.0} Hz is below {:.0} Hz",
                    c.min_rate_hz
                ),
            ),
        }
    }
    (g, recipes)
}

/// The halved rate and the rate given for a channel wanting `want` Hz
/// (`min..=max` accepted) from `source` Hz: the halving inside the range
/// closest to `want`; else (or when `exact`) `want` from the lowest halving
/// at or above it, through a resampler. None when the source is too slow.
pub fn pick_rate(source: f64, want: f64, min: f64, max: f64, exact: bool) -> Option<(f64, f64)> {
    let min = min.min(want);
    let max = max.max(want);
    if source < min || want <= 0.0 {
        return None;
    }
    let mut halvings = vec![source];
    while halvings.last().is_some_and(|&r| r / 2.0 >= min.min(want)) {
        let r = halvings[halvings.len() - 1] / 2.0;
        halvings.push(r);
    }
    let lowest_above = |x: f64| halvings.iter().copied().rfind(|&r| r >= x);
    if exact {
        return lowest_above(want).map(|r| (r, want));
    }
    let inside = halvings
        .iter()
        .copied()
        .filter(|&r| r >= min && r <= max)
        .min_by(|a, b| (a - want).abs().total_cmp(&(b - want).abs()));
    match inside {
        Some(r) => Some((r, r)),
        None => lowest_above(want).map(|r| (r, want)),
    }
}

/// Cuts one granted channel out of the band.
pub struct Extractor {
    pub recipe: Recipe,
    /// Its center now (moves with a retune that keeps the grant).
    pub hz: f64,
    source_rate: f64,
    nco: Nco,
    halver: Channelizer,
    resampler: Option<(Resampler, Resampler)>,
    pub out: Vec<Complex32>,
}

impl Extractor {
    pub fn new(recipe: Recipe, center_hz: f64, source_rate: f64) -> Self {
        let resampler = recipe.resampled().then(|| {
            (
                Resampler::new(recipe.halved_hz, recipe.rate_hz),
                Resampler::new(recipe.halved_hz, recipe.rate_hz),
            )
        });
        Self {
            hz: recipe.hz,
            nco: Nco::new(-(recipe.hz - center_hz), source_rate),
            halver: Channelizer::new(source_rate, recipe.halved_hz),
            source_rate,
            resampler,
            out: Vec::new(),
            recipe,
        }
    }

    /// The channel moved to `hz` in a band centred at `center_hz`.
    pub fn retune(&mut self, hz: f64, center_hz: f64) {
        self.hz = hz;
        self.nco.set_freq(-(hz - center_hz), self.source_rate);
    }

    /// Cut the channel out of `band` into `out`.
    pub fn process(&mut self, band: &[Complex32]) {
        let mut x = band.to_vec();
        self.nco.mix(&mut x);
        let y = self.halver.process(&x);
        self.out = match &mut self.resampler {
            None => y,
            Some((re, im)) => {
                let r: Vec<f32> = y.iter().map(|c| c.re).collect();
                let i: Vec<f32> = y.iter().map(|c| c.im).collect();
                let (r, i) = (re.process(&r), im.process(&i));
                r.into_iter()
                    .zip(i)
                    .map(|(a, b)| Complex32::new(a, b))
                    .collect()
            }
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shellsdr_plugin::ChannelWant;

    #[test]
    fn the_halving_in_the_range_closest_to_the_wish_is_given() {
        // 2.048 MHz: 16000 and 8000 are both accepted, 8000 is nearer 9600
        assert_eq!(
            pick_rate(2_048_000.0, 9600.0, 7200.0, 16000.0, false),
            Some((8000.0, 8000.0))
        );
        // 250 kHz: 15625 and 7812.5
        assert_eq!(
            pick_rate(250_000.0, 9600.0, 7200.0, 16000.0, false),
            Some((7812.5, 7812.5))
        );
    }

    #[test]
    fn exact_or_no_halving_in_range_resamples_from_the_lowest_above() {
        assert_eq!(
            pick_rate(250_000.0, 12_000.0, 12_000.0, 12_000.0, true),
            Some((15625.0, 12_000.0))
        );
        // nothing between 10 and 11 kHz from 250 kHz: resample from 15625
        assert_eq!(
            pick_rate(250_000.0, 10_000.0, 10_000.0, 11_000.0, false),
            Some((15625.0, 10_000.0))
        );
        // the source itself is exact
        assert_eq!(
            pick_rate(48_000.0, 48_000.0, 48_000.0, 48_000.0, true),
            Some((48_000.0, 48_000.0))
        );
        assert_eq!(pick_rate(8000.0, 9600.0, 9000.0, 16000.0, false), None);
    }

    #[test]
    fn channels_outside_the_span_and_past_64_are_refused_with_the_reason() {
        let mut channels = vec![
            ChannelWant::new("in", 7_010_000.0, 9600.0, 3000.0),
            ChannelWant::new("edge", 7_000_000.0 + 112_000.0, 9600.0, 3000.0),
        ];
        for i in 0..70 {
            channels.push(ChannelWant::new(
                format!("c{i}"),
                6_950_000.0 + 1000.0 * i as f64,
                9600.0,
                500.0,
            ));
        }
        let plan = Plan {
            stereo: false,
            channels,
            wideband: false,
            audio: false,
        };
        let (g, r) = grant(&plan, 7_000_000.0, 7_000_000.0, 250_000.0);
        assert_eq!(r.len(), 64);
        assert_eq!(g.channels.len(), 64);
        assert_eq!(g.channels[0].key, "in");
        let edge = g.refused.iter().find(|x| x.key == "edge").unwrap();
        assert_eq!(
            edge.reason, "outside the band",
            "112.5 kHz is past 90 % of 125"
        );
        assert_eq!(g.refused.len(), 1 + 7);
        assert_eq!(g.refused.last().unwrap().reason, "64 of 72 channels");
    }

    #[test]
    fn wideband_gives_no_channels() {
        let plan = Plan {
            stereo: false,
            channels: vec![ChannelWant::new("x", 7e6, 9600.0, 3000.0)],
            wideband: true,
            audio: false,
        };
        let (g, r) = grant(&plan, 7e6, 7e6, 250_000.0);
        assert!(g.wideband && g.channels.is_empty() && r.is_empty());
    }

    /// Power at DC of the channel after extraction.
    fn dc_power(x: &[Complex32]) -> f32 {
        let s: Complex32 = x.iter().sum();
        (s / x.len() as f32).norm_sqr()
    }

    #[test]
    fn an_extracted_channel_has_its_carrier_at_dc_and_the_granted_count() {
        let rate = 250_000.0;
        let center = 7_000_000.0;
        let hz = 7_031_000.0;
        let band: Vec<Complex32> = (0..250_000)
            .map(|i| {
                let p = std::f64::consts::TAU * (hz - center) * i as f64 / rate;
                Complex32::new(p.cos() as f32, p.sin() as f32)
            })
            .collect();
        for exact in [false, true] {
            let mut want = ChannelWant::new("k", hz, 12_000.0, 3000.0);
            if exact {
                want = want.exact();
            }
            let (_, recipes) = grant(
                &Plan {
                    channels: vec![want],
                    ..Plan::default()
                },
                hz,
                center,
                rate,
            );
            let mut e = Extractor::new(recipes[0].clone(), center, rate);
            let mut out = Vec::new();
            for chunk in band.chunks(1250) {
                e.process(chunk);
                out.extend_from_slice(&e.out);
            }
            let expect = e.recipe.rate_hz;
            assert!(
                (out.len() as f64 - expect).abs() < 50.0,
                "{} samples in a second at {expect}",
                out.len()
            );
            assert!(dc_power(&out[out.len() / 2..]) > 0.8, "exact {exact}");
        }
    }
}
