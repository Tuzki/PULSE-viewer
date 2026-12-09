mod parse;

use crate::{
    envelope::Envelope,
    expm::{norm_one, Replay},
    time::TICK_SCALE,
    Markers, Signal, SignalKind, Viewport, Wave, MAX_MARKERS, T128,
};
use anyhow::{ensure, Context, Result};
use ethnum::I256;
use nalgebra::{DMatrix, DVector};
use rayon::prelude::*;
use std::{path::Path, sync::Mutex};

struct Mode {
    a: DMatrix<f64>,
    norm: f64,
    rows: Vec<Vec<f64>>,
}
struct Event {
    time: T128,
    version: u64,
    slice: usize,
    equation: usize,
    flow: usize,
}
struct Flow {
    reference: usize,
    seed: usize,
    equation: usize,
    offset: T128,
}
struct Steady {
    start: T128,
    end: T128,
    target: T128,
    period: I256,
}

#[derive(Clone, Copy, Debug)]
pub enum DigitalValue {
    Event,
    Real(f64),
    Bool(bool),
    Time(T128),
}

impl DigitalValue {
    fn kind(self) -> SignalKind {
        match self {
            Self::Event => SignalKind::Event,
            Self::Real(_) => SignalKind::Real,
            Self::Bool(_) => SignalKind::Bool,
            Self::Time(_) => SignalKind::Time,
        }
    }

    pub fn number(self) -> f64 {
        match self {
            Self::Event => 1.0,
            Self::Real(value) => value,
            Self::Bool(value) => f64::from(value),
            Self::Time(value) => value.seconds(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct DigitalRecord {
    pub version: u64,
    pub microstep: usize,
    pub time: T128,
    pub value: DigitalValue,
}

struct DigitalStream {
    id: usize,
    name: String,
    kind: SignalKind,
    records: Vec<DigitalRecord>,
}

#[derive(Default)]
struct Overview {
    time: Vec<T128>,
    values: Vec<Vec<f64>>,
    indexes: Vec<Envelope>,
}

pub struct Pevt {
    n: usize,
    signals: Vec<Signal>,
    analog_count: usize,
    modes: Vec<Mode>,
    equations: Vec<usize>,
    states: Vec<f64>,
    events: Vec<Event>,
    flows: Vec<Flow>,
    typed: Vec<DigitalStream>,
    steady: Option<Steady>,
    pub status: String,
    pub diagnostic: Option<String>,
    pub metadata: serde_json::Value,
    pub raw_digital_count: usize,
    overview: Overview,
    replay: Mutex<Replay>,
}

#[derive(Clone, Copy)]
struct Piece {
    lo: T128,
    hi: T128,
    shift: I256,
    repeated: bool,
}

fn time(ticks: I256) -> T128 {
    // Piece and sample arithmetic stays between validated archive endpoints.
    T128::from_ticks(ticks).unwrap()
}

fn display(ticks: I256) -> f64 {
    ticks.as_f64() * TICK_SCALE
}

impl Pevt {
    pub fn open(path: &Path) -> Result<Self> {
        let mut data = parse::open(path)?;
        data.overview = data.make_overview()?;
        Ok(data)
    }

    pub fn signals(&self) -> &[Signal] {
        &self.signals
    }
    pub fn event_count(&self) -> usize {
        self.events.len()
    }
    pub fn mode_count(&self) -> usize {
        self.modes.len()
    }
    pub fn dimension(&self) -> usize {
        self.n
    }
    pub fn loop_times(&self) -> Option<[T128; 3]> {
        self.steady
            .as_ref()
            .map(|cycle| [cycle.start, cycle.end, cycle.target])
    }
    pub fn end(&self) -> T128 {
        self.steady
            .as_ref()
            .map_or_else(|| self.events.last().unwrap().time, |s| s.target)
    }

    pub fn digital_records(&self) -> impl Iterator<Item = (&str, DigitalRecord)> {
        self.typed
            .iter()
            .flat_map(|stream| stream.records.iter().map(|r| (stream.name.as_str(), *r)))
    }

    fn effective(&self, requested: T128) -> T128 {
        match &self.steady {
            Some(cycle) if requested > cycle.end => {
                time(cycle.start.ticks() + (requested.ticks() - cycle.start.ticks()) % cycle.period)
            }
            _ => requested,
        }
    }

    fn pieces(
        &self,
        lo: T128,
        hi: T128,
        whole_cycles: bool,
        mut visit: impl FnMut(Piece) -> Result<()>,
    ) -> Result<()> {
        let archived = self.steady.as_ref().map_or(hi, |s| s.end);
        if lo <= archived {
            visit(Piece {
                lo,
                hi: hi.min(archived),
                shift: I256::ZERO,
                repeated: false,
            })?;
        }
        if let Some(cycle) = &self.steady {
            if hi > cycle.end {
                let begin = cycle.start.ticks();
                let from = lo.max(cycle.end).ticks();
                let until = hi.ticks();
                let first = (from - begin) / cycle.period;
                let last = (until - begin) / cycle.period;
                let mut index = first;
                while index <= last {
                    let shift = index * cycle.period;
                    visit(Piece {
                        lo: time((from - shift).max(begin)),
                        hi: time((until - shift).min(cycle.end.ticks())),
                        shift,
                        repeated: true,
                    })?;
                    index = if whole_cycles || index == first || index == last {
                        index + 1
                    } else {
                        last // A complete period has already supplied its extrema.
                    };
                }
            }
        }
        Ok(())
    }

    fn mode(&self, equation: usize) -> (usize, &Mode) {
        let id = self.equations[equation];
        (id, &self.modes[id])
    }

    fn state(&self, slice: usize) -> &[f64] {
        &self.states[slice * self.n..(slice + 1) * self.n]
    }

    fn observe(mode: &Mode, channel: usize, state: &[f64]) -> f64 {
        mode.rows[channel]
            .iter()
            .zip(state)
            .map(|(a, b)| a * b)
            .sum()
    }

    fn segment_state<'a>(
        &'a self,
        flow: &Flow,
        at: T128,
        replay: &'a mut Replay,
    ) -> Result<(&'a Mode, &'a [f64])> {
        let (id, mode) = self.mode(flow.equation);
        let elapsed = at.ticks() - self.events[flow.reference].time.ticks() + flow.offset.ticks();
        let seed = self.state(flow.seed);
        let state = if elapsed == I256::ZERO {
            seed
        } else {
            replay.evolve(id, &mode.a, mode.norm, display(elapsed), seed)?
        };
        Ok((mode, state))
    }

    fn point<'a>(&'a self, at: T128, replay: &'a mut Replay) -> Result<(&'a Mode, &'a [f64])> {
        let i = self
            .events
            .partition_point(|e| e.time <= at)
            .saturating_sub(1);
        let event = &self.events[i];
        if event.time == at {
            return Ok((self.mode(event.equation).1, self.state(event.slice)));
        }
        let flow = self
            .flows
            .get(event.flow)
            .context("missing outgoing propagation")?;
        self.segment_state(flow, at, replay)
    }

    pub fn sample_exact(&self, at: T128) -> Result<Vec<f64>> {
        ensure!(at >= T128::ZERO && at <= self.end(), "time outside PEVT");
        let mut replay = self.replay.lock().unwrap();
        let (mode, state) = self.point(self.effective(at), &mut replay)?;
        Ok((0..self.analog_count)
            .map(|k| Self::observe(mode, k, state))
            .collect())
    }

    pub(crate) fn worker(&self) -> Replay {
        Replay::new(self.n)
    }

    pub(crate) fn sample_analog(
        &self,
        channel: usize,
        at: T128,
        replay: &mut Replay,
    ) -> Result<f64> {
        let (mode, state) = self.point(self.effective(at), replay)?;
        Ok(Self::observe(mode, channel, state))
    }

    pub(crate) fn sample_shifted(
        &self,
        channel: usize,
        at: f64,
        shift: f64,
        replay: &mut Replay,
    ) -> Result<Option<f64>> {
        let Some(at) = self.native(at, shift) else {
            return Ok(None);
        };
        if channel < self.analog_count {
            return self.sample_analog(channel, at, replay).map(Some);
        }
        Ok(self.digital_value(channel - self.analog_count, at))
    }

    /// Preserve an exact endpoint when its f64 representation rounds outward.
    fn native(&self, at: f64, shift: f64) -> Option<T128> {
        if at == shift {
            return Some(T128::ZERO);
        }
        let delta = T128::from_seconds(shift)?.ticks();
        if at == display(self.end().ticks() + delta) {
            return Some(self.end());
        }
        let native = T128::from_ticks(T128::from_seconds(at)?.ticks() - delta)?;
        (native >= T128::ZERO && native <= self.end()).then_some(native)
    }

    pub(crate) fn is_analog(&self, k: usize) -> bool {
        k < self.analog_count
    }

    fn make_overview(&self) -> Result<Overview> {
        // An archive can have many more observations than state dimensions.
        // Bound the eager event × channel index. Wider archives can stream only
        // the selected observations into each pixel's extrema instead.
        if self.analog_count == 0 || self.events.len().saturating_mul(self.analog_count) > 8_000_000
        {
            return Ok(Overview::default());
        }
        let pieces = (0..self.events.len().div_ceil(4096))
            .into_par_iter()
            .map(|chunk| -> Result<Overview> {
                let mut data = Overview {
                    time: Vec::new(),
                    values: (0..self.analog_count).map(|_| Vec::new()).collect(),
                    indexes: Vec::new(),
                };
                let mut replay = self.worker();
                let mut push = |at, mode: &Mode, state: &[f64]| {
                    data.time.push(at);
                    for (k, col) in data.values.iter_mut().enumerate() {
                        col.push(Self::observe(mode, k, state));
                    }
                };
                for i in chunk * 4096..((chunk + 1) * 4096).min(self.events.len()) {
                    let event = &self.events[i];
                    // POST_MODE uses the final checkpoint among equal timestamps.
                    if self
                        .events
                        .get(i + 1)
                        .is_some_and(|next| next.time == event.time)
                    {
                        continue;
                    }
                    push(
                        event.time,
                        self.mode(event.equation).1,
                        self.state(event.slice),
                    );
                    let Some(flow) = self.flows.get(event.flow) else {
                        continue;
                    };
                    let end = self.events[i + 1].time;
                    let elapsed = end.ticks() - event.time.ticks();
                    {
                        let mode = self.mode(flow.equation).1;
                        let mut probes = [elapsed / 2, I256::ZERO, I256::ZERO, I256::ZERO];
                        // Probe fast transients near the beginning of stiff segments
                        // in addition to the midpoint and the exact event limits.
                        if mode.norm * display(elapsed) > 16.0 {
                            for (at, factor) in probes[1..].iter_mut().zip([1., 4., 16.]) {
                                if let Some(delta) = T128::from_seconds(factor / mode.norm) {
                                    *at = delta.ticks();
                                }
                            }
                        }
                        probes.sort_unstable();
                        let mut previous = I256::ZERO;
                        for elapsed_at in probes {
                            if elapsed_at <= previous || elapsed_at >= elapsed {
                                continue;
                            }
                            let at = time(event.time.ticks() + elapsed_at);
                            let (mode, state) = self.segment_state(flow, at, &mut replay)?;
                            push(at, mode, state);
                            previous = elapsed_at;
                        }
                    }
                    let (mode, state) = self.segment_state(flow, end, &mut replay)?;
                    push(end, mode, state);
                }
                Ok(data)
            })
            .collect::<Result<Vec<_>>>()?;
        let point_count = pieces.iter().map(|p| p.time.len()).sum();
        let mut data = Overview {
            time: Vec::with_capacity(point_count),
            values: (0..self.analog_count)
                .map(|_| Vec::with_capacity(point_count))
                .collect(),
            indexes: Vec::new(),
        };
        for mut chunk in pieces {
            data.time.append(&mut chunk.time);
            for (target, col) in data.values.iter_mut().zip(&mut chunk.values) {
                target.append(col);
            }
        }
        ensure!(
            data.values
                .par_iter()
                .all(|v| v.iter().all(|y| y.is_finite())),
            "nonfinite PEVT observations"
        );
        data.indexes = data
            .values
            .par_iter()
            .map(|col| Envelope::new(col))
            .collect();
        Ok(data)
    }

    pub(crate) fn waves(
        &self,
        channels: &[usize],
        request: Viewport,
        shift: f64,
    ) -> Result<Vec<Wave>> {
        let offset = T128::from_seconds(shift)
            .context("time offset out of range")?
            .ticks();
        let mut waves: Vec<_> = channels.iter().map(|_| Wave::default()).collect();
        let display_lo = request.start.max(shift);
        let display_hi = request.end.min(display(self.end().ticks() + offset));
        if display_hi < display_lo {
            return Ok(waves);
        }
        let Some(lo) = self.native(display_lo, shift) else {
            return Ok(waves);
        };
        let Some(hi) = self.native(display_hi, shift) else {
            return Ok(waves);
        };
        let analog: Vec<_> = channels
            .iter()
            .enumerate()
            .filter(|(_, k)| self.is_analog(**k))
            .map(|(i, k)| (i, *k))
            .collect();
        if !analog.is_empty() {
            self.mark_events(&mut waves, &analog, lo, hi, offset)?;
            let budget = request.width * 2;
            let ordinary = self.events.partition_point(|e| e.time <= hi)
                - self.events.partition_point(|e| e.time < lo);
            let folded_upper = self.steady.as_ref().filter(|s| hi > s.end).map_or(0, |s| {
                let periods = ((hi.ticks() - lo.max(s.end).ticks()) / s.period + 2)
                    .min(I256::from((budget + 1) as u64))
                    .as_usize();
                let cycle_events = self.events.partition_point(|e| e.time <= s.end)
                    - self.events.partition_point(|e| e.time < s.start);
                periods.saturating_mul(cycle_events.max(1))
            });
            if ordinary + folded_upper <= budget {
                self.detail(&mut waves, &analog, lo, hi, offset, request.width)?;
            } else {
                self.overview(&mut waves, &analog, lo, hi, offset, request)?;
            }
        }
        for (wave, &channel) in waves.iter_mut().zip(channels) {
            if !self.is_analog(channel) {
                *wave =
                    self.digital_wave(channel - self.analog_count, lo, hi, offset, request.width)?;
            }
        }
        Ok(waves)
    }

    fn mark_events(
        &self,
        waves: &mut [Wave],
        channels: &[(usize, usize)],
        lo: T128,
        hi: T128,
        offset: I256,
    ) -> Result<()> {
        if let Some(cycle) = self.steady.as_ref().filter(|cycle| hi > cycle.end) {
            let first = (lo.max(cycle.end).ticks() - cycle.start.ticks()) / cycle.period;
            let last = (hi.ticks() - cycle.start.ticks()) / cycle.period;
            // Each crossed cycle starts at a real event. Avoid unfolding a
            // long steady state just to discover that markers are hidden.
            if last - first > I256::from(MAX_MARKERS as u64) {
                return Ok(());
            }
        }

        let mut picked = Vec::new();
        let mut count = 0;
        self.pieces(lo, hi, true, |piece| {
            if count > MAX_MARKERS {
                return Ok(());
            }
            let mut first = self.events.partition_point(|e| e.time < piece.lo);
            let mut last = self.events.partition_point(|e| e.time <= piece.hi);
            if piece.repeated {
                let cycle = self.steady.as_ref().unwrap();
                first =
                    first
                        .max(self.events.partition_point(|e| {
                            e.time.ticks() <= cycle.end.ticks() - piece.shift
                        }));
                last = last.min(self.events.partition_point(|e| e.time < cycle.end));
            }
            if first >= last {
                return Ok(());
            }
            count += last - first;
            if count <= MAX_MARKERS {
                for i in first..last {
                    let event = &self.events[i];
                    if i + 1 == last || self.events[i + 1].time != event.time {
                        picked.push((display(event.time.ticks() + piece.shift + offset), event));
                    }
                }
            }
            Ok(())
        })?;
        if !Markers::fits(count) {
            return Ok(());
        }
        for &(i, channel) in channels {
            waves[i].markers = Some(Markers {
                time: picked.iter().map(|(at, _)| *at).collect(),
                value: picked
                    .iter()
                    .map(|(_, event)| {
                        Self::observe(
                            self.mode(event.equation).1,
                            channel,
                            self.state(event.slice),
                        )
                    })
                    .collect(),
            });
        }
        Ok(())
    }

    fn detail(
        &self,
        waves: &mut [Wave],
        channels: &[(usize, usize)],
        lo: T128,
        hi: T128,
        offset: I256,
        width: usize,
    ) -> Result<()> {
        let step = ((hi.ticks() - lo.ticks()) / I256::from((width) as u64)).max(I256::ONE);
        let mut replay = self.replay.lock().unwrap();
        self.pieces(lo, hi, true, |piece| {
            let mut push = |at: T128, mode: &Mode, state: &[f64]| {
                let x = display(at.ticks() + offset + piece.shift);
                for &(i, k) in channels {
                    waves[i].push(x, Self::observe(mode, k, state));
                }
            };
            let first = self.events.partition_point(|event| event.time < piece.lo);
            let mut i = first.saturating_sub(1);
            while i < self.events.len() {
                let event = &self.events[i];
                if event.time > piece.hi {
                    break;
                }
                let next = self.events.get(i + 1);
                if next.is_some_and(|e| e.time == event.time) {
                    i += 1;
                    continue;
                }
                if event.time >= piece.lo
                    && !(piece.repeated && event.time == self.steady.as_ref().unwrap().end)
                {
                    push(
                        event.time,
                        self.mode(event.equation).1,
                        self.state(event.slice),
                    );
                }
                if let Some(next) = next.filter(|next| next.time >= piece.lo) {
                    let start = event.time.max(piece.lo);
                    let stop = next.time.min(piece.hi);
                    let flow = &self.flows[event.flow];
                    if start < stop || stop == next.time {
                        let grid_start = if start == event.time {
                            start.ticks() + step
                        } else {
                            start.ticks()
                        };
                        if grid_start < stop.ticks() {
                            let first_sample = time(grid_start);
                            let (mode, state) =
                                self.segment_state(flow, first_sample, &mut replay)?;
                            push(first_sample, mode, state);
                            if grid_start + step < stop.ticks() {
                                let mut state = DVector::from_column_slice(state);
                                let mut next_state = DVector::zeros(self.n);
                                let (id, mode) = self.mode(flow.equation);
                                let matrix = replay.step(id, &mode.a, display(step))?;
                                let mut tick = grid_start + step;
                                while tick < stop.ticks() {
                                    next_state.gemv(1., matrix, &state, 0.);
                                    std::mem::swap(&mut state, &mut next_state);
                                    push(time(tick), mode, state.as_slice());
                                    tick += step;
                                }
                            }
                        }
                        let (mode, state) = self.segment_state(flow, stop, &mut replay)?;
                        push(stop, mode, state);
                    }
                }
                i += 1;
            }
            if piece.lo == piece.hi && first == self.events.partition_point(|e| e.time <= piece.hi)
            {
                let (mode, state) = self.point(piece.hi, &mut replay)?;
                push(piece.hi, mode, state);
            }
            Ok(())
        })
    }

    fn overview(
        &self,
        waves: &mut [Wave],
        channels: &[(usize, usize)],
        lo: T128,
        hi: T128,
        offset: I256,
        request: Viewport,
    ) -> Result<()> {
        let times = &self.overview.time;
        let len = hi.ticks() - lo.ticks();
        let width = (((display(len) / (request.end - request.start)) * request.width as f64).ceil()
            as usize)
            .clamp(1, request.width);
        let start = lo.ticks();
        let mut candidates = vec![Vec::<(I256, f64)>::with_capacity(6); channels.len()];
        let mut streaming = times.is_empty().then(|| self.worker());
        for pixel in 0..width {
            let a = time(start + len * I256::from((pixel) as u64) / I256::from((width) as u64));
            let boundary =
                start + len * I256::from((pixel + 1) as u64) / I256::from((width) as u64);
            if pixel + 1 < width && boundary <= a.ticks() {
                continue;
            }
            let b = time(if pixel + 1 < width {
                boundary - 1
            } else {
                boundary
            });
            self.pieces(a, b, false, |piece| {
                if let Some(replay) = &mut streaming {
                    self.scan_piece(piece, channels, &mut candidates, replay)?;
                    return Ok(());
                }
                let first = times.partition_point(|&at| at < piece.lo);
                let last = if piece.repeated && piece.hi == self.steady.as_ref().unwrap().end {
                    let boundary = times.partition_point(|&at| at < piece.hi);
                    // At a repeated cycle boundary only its left limit is
                    // inherited from the base cycle's end. The next cycle
                    // supplies its own right limit at that same timestamp.
                    boundary + usize::from(times.get(boundary) == Some(&piece.hi))
                } else {
                    times.partition_point(|&at| at <= piece.hi)
                };
                for ((_, k), out) in channels.iter().zip(&mut candidates) {
                    let col = &self.overview.values[*k];
                    if let Some([min, max]) = self.overview.indexes[*k].range(col, first, last) {
                        out.push((times[min].ticks() + piece.shift, col[min]));
                        if min != max {
                            out.push((times[max].ticks() + piece.shift, col[max]));
                        }
                    }
                }
                Ok(())
            })?;
            for ((i, _), out) in channels.iter().zip(&mut candidates) {
                let minimum = out
                    .iter()
                    .enumerate()
                    .min_by(|(_, a), (_, b)| a.1.total_cmp(&b.1))
                    .map(|(i, _)| i);
                let maximum = out
                    .iter()
                    .enumerate()
                    .max_by(|(_, a), (_, b)| a.1.total_cmp(&b.1))
                    .map(|(i, _)| i);
                if let (Some(min), Some(max)) = (minimum, maximum) {
                    for index in [min.min(max), min.max(max)] {
                        let (at, y) = out[index];
                        let wave = &mut waves[*i];
                        let x = display(at + offset);
                        if wave.time.last() != Some(&x) || wave.value.last() != Some(&y) {
                            wave.push(x, y);
                        }
                    }
                }
                out.clear();
            }
        }
        // Include viewport endpoints even when they fall between cached samples.
        let mut replay = self.replay.lock().unwrap();
        for (at, first) in [(lo, true), (hi, false)] {
            let (mode, state) = self.point(self.effective(at), &mut replay)?;
            for &(i, k) in channels {
                let x = display(at.ticks() + offset);
                let y = Self::observe(mode, k, state);
                let wave = &mut waves[i];
                if first {
                    if wave.time.first().is_none_or(|first| x < *first) {
                        wave.time.insert(0, x);
                        wave.value.insert(0, y);
                    }
                } else if wave.time.last().is_none_or(|last| x > *last) {
                    wave.push(x, y);
                }
            }
        }
        Ok(())
    }

    fn scan_piece(
        &self,
        piece: Piece,
        channels: &[(usize, usize)],
        candidates: &mut [Vec<(I256, f64)>],
        replay: &mut Replay,
    ) -> Result<()> {
        let mut extrema = vec![None::<[(I256, f64); 2]>; channels.len()];
        let mut visit = |at: T128, mode: &Mode, state: &[f64]| {
            let tick = at.ticks() + piece.shift;
            for ((_, k), range) in channels.iter().zip(&mut extrema) {
                let y = Self::observe(mode, *k, state);
                let range = range.get_or_insert([(tick, y); 2]);
                if y < range[0].1 {
                    range[0] = (tick, y);
                }
                if y > range[1].1 {
                    range[1] = (tick, y);
                }
            }
        };
        let first = self
            .events
            .partition_point(|e| e.time < piece.lo)
            .saturating_sub(1);
        let last = self.events.partition_point(|e| e.time <= piece.hi);
        for i in first..last {
            let event = &self.events[i];
            let next = self.events.get(i + 1);
            if next.is_some_and(|e| e.time == event.time) {
                continue;
            }
            if event.time >= piece.lo
                && !(piece.repeated && event.time == self.steady.as_ref().unwrap().end)
            {
                visit(
                    event.time,
                    self.mode(event.equation).1,
                    self.state(event.slice),
                );
            }
            if let Some(next) = next {
                let from = piece.lo.max(event.time);
                let until = piece.hi.min(next.time);
                if from > until {
                    continue;
                }
                let flow = &self.flows[event.flow];
                let at = time((from.ticks() + until.ticks()) / 2);
                let (mode, state) = self.segment_state(flow, at, replay)?;
                visit(at, mode, state);
                let (mode, state) = self.segment_state(flow, until, replay)?;
                visit(until, mode, state);
            }
        }
        for (range, output) in extrema.into_iter().zip(candidates) {
            if let Some(mut pair) = range {
                pair.sort_by_key(|point| point.0);
                output.extend(pair);
            }
        }
        Ok(())
    }

    fn digital_value(&self, index: usize, requested: T128) -> Option<f64> {
        let stream = &self.typed[index];
        let records = &stream.records;
        let at = self.effective(requested);
        let position = records.partition_point(|record| record.time <= at);
        if stream.kind == SignalKind::Event {
            return Some(f64::from(position > 0 && records[position - 1].time == at));
        }
        if let Some(cycle) = &self.steady {
            if requested > cycle.end && (position == 0 || records[position - 1].time < cycle.start)
            {
                let base = records.partition_point(|r| r.time < cycle.end);
                if base > 0
                    && records[base - 1].time >= cycle.start
                    && requested.ticks() >= cycle.end.ticks() + cycle.period
                {
                    return Some(records[base - 1].value.number());
                }
                // The first expanded period inherits the final recorded level.
                let initial = records.partition_point(|r| r.time <= cycle.end);
                return initial.checked_sub(1).map(|i| records[i].value.number());
            }
        }
        position.checked_sub(1).map(|i| records[i].value.number())
    }

    fn digital_wave(
        &self,
        index: usize,
        lo: T128,
        hi: T128,
        offset: I256,
        width: usize,
    ) -> Result<Wave> {
        let stream = &self.typed[index];
        let records = &stream.records;
        let event = stream.kind == SignalKind::Event;
        let start = display(lo.ticks() + offset);
        let end = display(hi.ticks() + offset);
        let mut result = Wave::default();
        if !event {
            if let Some(y) = self.digital_value(index, lo) {
                result.push(start, y);
            }
        }
        let render = |a: T128, b: T128, complete: bool, result: &mut Wave| {
            let mut extrema: Option<[(I256, f64); 2]> = None;
            self.pieces(a, b, complete, |piece| {
                let initial = records.partition_point(|r| r.time < piece.lo);
                let last = records.partition_point(|r| r.time <= piece.hi);
                let mut i = initial;
                while i < last {
                    let record = &records[i];
                    if i + 1 < last && records[i + 1].version == record.version {
                        i += 1;
                        continue;
                    }
                    i += 1;
                    let at = record.time.ticks() + piece.shift;
                    if piece.repeated {
                        let cycle = self.steady.as_ref().unwrap();
                        if record.time == cycle.end || at <= cycle.end.ticks() {
                            continue;
                        }
                    }
                    let value = record.value.number();
                    if complete {
                        result.push(display(at + offset), value);
                    } else {
                        let pair = extrema.get_or_insert([(at, value); 2]);
                        if value < pair[0].1 {
                            pair[0] = (at, value);
                        }
                        if value > pair[1].1 {
                            pair[1] = (at, value);
                        }
                    }
                }
                Ok(())
            })?;
            if let Some(mut pair) = extrema {
                pair.sort_by_key(|point| point.0);
                result.push(display(pair[0].0 + offset), pair[0].1);
                if pair[1] != pair[0] {
                    result.push(display(pair[1].0 + offset), pair[1].1);
                }
            }
            Ok::<(), anyhow::Error>(())
        };
        let repeats = self.steady.as_ref().filter(|s| hi > s.end).map_or(1, |s| {
            ((hi.ticks() - lo.max(s.end).ticks()) / s.period + 2)
                .min(I256::from((width + 1) as u64))
                .as_usize()
        });
        let in_window =
            records.partition_point(|r| r.time <= hi) - records.partition_point(|r| r.time < lo);
        let in_cycle = self.steady.as_ref().filter(|s| hi > s.end).map_or(0, |s| {
            records.partition_point(|r| r.time < s.end)
                - records.partition_point(|r| r.time < s.start)
        });
        if in_window + in_cycle.saturating_mul(repeats) <= 4 * width {
            render(lo, hi, true, &mut result)?;
        } else {
            let span = hi.ticks() - lo.ticks();
            for i in 0..width {
                let at = |j| {
                    time(lo.ticks() + span * I256::from((j) as u64) / I256::from((width) as u64))
                };
                render(at(i), at(i + 1), false, &mut result)?;
            }
        }
        if !event {
            if let Some(y) = self.digital_value(index, hi) {
                result.push(end, y);
            }
        }
        Ok(result)
    }
}

pub(crate) fn shifted_end(end: T128, shift: f64) -> f64 {
    T128::from_seconds(shift).map_or(end.seconds() + shift, |delta| {
        display(end.ticks() + delta.ticks())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn archive() -> Result<Pevt> {
        let at = |seconds| T128::from_seconds(seconds).unwrap();
        let mut data = Pevt {
            n: 1,
            signals: Vec::new(),
            analog_count: 1,
            modes: vec![Mode {
                a: DMatrix::zeros(1, 1),
                norm: 0.,
                rows: vec![vec![1.]],
            }],
            equations: vec![0],
            states: (0..=120).map(|i| 2. * f64::from(i)).collect(),
            events: (0..=120)
                .map(|i| Event {
                    time: at(i as f64),
                    version: i as u64,
                    slice: i,
                    equation: 0,
                    flow: i,
                })
                .collect(),
            flows: (0..120)
                .map(|i| Flow {
                    reference: i,
                    seed: i,
                    equation: 0,
                    offset: T128::ZERO,
                })
                .collect(),
            typed: Vec::new(),
            steady: Some(Steady {
                start: at(80.),
                end: at(100.),
                target: at(3000.),
                period: at(20.).ticks(),
            }),
            status: "COMPLETED".into(),
            diagnostic: None,
            metadata: serde_json::Value::Null,
            raw_digital_count: 0,
            overview: Overview::default(),
            replay: Mutex::new(Replay::new(1)),
        };
        data.overview = data.make_overview()?;
        Ok(data)
    }

    #[test]
    fn marks_exact_event_times_with_post_event_values() -> Result<()> {
        let data = archive()?;
        let view = Viewport {
            start: 0.5,
            end: 99.5,
            width: 600,
        };
        let waves = data.waves(&[0], view, 0.5)?;
        let marks = waves[0].markers.as_ref().unwrap();
        assert_eq!(
            marks.time,
            (0..100).map(|i| f64::from(i) + 0.5).collect::<Vec<_>>()
        );
        assert_eq!(
            marks.value,
            (0..100).map(|i| 2. * f64::from(i)).collect::<Vec<_>>()
        );
        assert!(
            waves[0].time.len() > marks.time.len(),
            "smooth samples must stay out of the marker frame"
        );
        let dense = data.waves(&[0], Viewport { end: 100.5, ..view }, 0.5)?;
        assert!(dense[0].markers.is_none());
        let empty = data.waves(
            &[0],
            Viewport {
                start: 0.7,
                end: 1.2,
                ..view
            },
            0.5,
        )?;
        assert!(empty[0].markers.is_none());
        Ok(())
    }

    #[test]
    fn expands_folded_markers_with_offset_and_single_boundary() -> Result<()> {
        let data = archive()?;
        let view = Viewport {
            start: 99.25,
            end: 124.25,
            width: 16,
        };
        let waves = data.waves(&[0], view, 1.25)?;
        let marks = waves[0].markers.as_ref().unwrap();
        assert_eq!(
            marks.time,
            (98..=123).map(|i| f64::from(i) + 1.25).collect::<Vec<_>>()
        );
        assert_eq!(&marks.value[..4], &[196., 198., 200., 162.]);
        assert_eq!(&marks.value[22..], &[160., 162., 164., 166.]);
        let folded_dense = data.waves(
            &[0],
            Viewport {
                start: 101.25,
                end: 201.25,
                width: 30,
            },
            1.25,
        )?;
        assert!(folded_dense[0].markers.is_none());
        let long_view = data.waves(
            &[0],
            Viewport {
                end: 3001.25,
                ..view
            },
            1.25,
        )?;
        assert!(long_view[0].markers.is_none());
        Ok(())
    }
}
