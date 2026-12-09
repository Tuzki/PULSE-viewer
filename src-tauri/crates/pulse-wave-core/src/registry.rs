use crate::{
    csv_data::{discover_shards, shard_number, CsvData},
    envelope::{buckets, Envelope},
    Markers, Pevt, Signal, Viewport, Wave, T128,
};
use anyhow::{ensure, Context, Result};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{canonicalize, File},
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Source {
    PEVT,
    CSV,
}

enum Data {
    Pevt(Pevt),
    Csv(CsvData),
}

pub struct Dataset {
    inputs: Vec<PathBuf>,
    paths: Vec<PathBuf>,
    data: Data,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DatasetInfo {
    pub id: u64,
    pub revision: u64,
    pub name: String,
    pub source: Source,
    pub paths: Vec<PathBuf>,
    pub offset: f64,
    pub range: [f64; 2],
    pub steady: Option<[f64; 3]>,
    pub signals: Vec<Signal>,
    pub records: usize,
    pub digital_records: usize,
    pub modes: Option<usize>,
    pub dimension: Option<usize>,
    pub status: String,
    pub diagnostic: Option<String>,
    pub metadata: serde_json::Value,
}

pub struct Entry {
    pub id: u64,
    pub revision: u64,
    pub offset: f64,
    pub dataset: Arc<Dataset>,
}

#[derive(Default)]
pub struct DatasetRegistry {
    sequence: u64,
    entries: BTreeMap<u64, Entry>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Trace {
    Signal { id: String },
    Difference { a: String, b: String },
}

impl Dataset {
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    pub fn input_paths(&self) -> &[PathBuf] {
        &self.inputs
    }

    pub fn open_plan(paths: Vec<PathBuf>) -> Result<Vec<Vec<PathBuf>>> {
        let mut groups: Vec<Vec<PathBuf>> = Vec::new();
        for path in paths {
            let path = if path.is_absolute() {
                path
            } else {
                std::env::current_dir()?.join(path)
            };
            ensure!(path.is_file(), "file not found: {}", path.display());
            // Canonicalize the directory while keeping the user-visible file name
            // so replacing a watched symlink or archive reopens the original path.
            let path = canonicalize(path.parent().context("missing file directory")?)?
                .join(path.file_name().context("missing file name")?);
            if !is_csv(&path) {
                groups.push(vec![path]);
                continue;
            }
            if let Some((prefix, _)) = shard_number(&path) {
                if let Some(group) = groups.iter_mut().find(|g| {
                    is_csv(&g[0])
                        && g[0].parent() == path.parent()
                        && shard_number(&g[0]).is_some_and(|(key, _)| key == prefix)
                }) {
                    group.push(path);
                    continue;
                }
            }
            groups.push(vec![path]);
        }
        Ok(groups)
    }

    pub fn open(paths: Vec<PathBuf>) -> Result<Self> {
        let inputs = paths.clone();
        let first = paths.first().context("no files selected")?;
        let mut file = File::open(first)?;
        let mut magic = [0u8; 8];
        let count = file.read(&mut magic)?;
        if count == magic.len() && &magic == b"PULSEES1" || has_extension(first, "pevt") {
            ensure!(paths.len() == 1, "PEVT dataset must contain one file");
            let data = Pevt::open(first).with_context(|| first.display().to_string())?;
            return Ok(Self {
                inputs,
                paths,
                data: Data::Pevt(data),
            });
        }
        ensure!(
            is_csv(first),
            "unsupported file format: {}",
            first.display()
        );
        let mut paths: BTreeSet<_> = paths.into_iter().collect();
        if let Some(first) = paths
            .iter()
            .find(|p| shard_number(p).is_some_and(|(_, n)| n == 1))
        {
            paths.extend(discover_shards(first));
        }
        let mut paths: Vec<_> = paths.into_iter().collect();
        paths.sort_by_key(|p| shard_number(p).map_or(0, |(_, n)| n));
        let data = CsvData::open(&paths)?;
        Ok(Self {
            inputs,
            paths,
            data: Data::Csv(data),
        })
    }

    pub fn watch_paths(&self) -> Vec<PathBuf> {
        let mut paths = self.paths.clone();
        if let Data::Csv(csv) = &self.data {
            if let Some(path) = &csv.provenance_path {
                paths.push(path.clone());
            }
        }
        paths
    }

    pub fn matches_change(&self, path: &Path) -> bool {
        if self.paths.iter().any(|existing| existing == path) {
            return true;
        }
        if let Data::Csv(csv) = &self.data {
            let first = &self.paths[0];
            if csv.provenance_path.as_deref() == Some(path) {
                return true;
            }
            if path
                .file_name()
                .is_some_and(|name| name == "provenance.json")
            {
                return path.parent() == first.parent()
                    || first
                        .parent()
                        .filter(|p| p.ends_with("plecs"))
                        .and_then(Path::parent)
                        == path.parent();
            }
            return is_csv(path)
                && path.parent() == first.parent()
                && shard_number(first).is_some_and(|(prefix, n)| {
                    n == 1 && shard_number(path).is_some_and(|(key, _)| key == prefix)
                });
        }
        false
    }

    pub fn signals(&self) -> &[Signal] {
        match &self.data {
            Data::Pevt(data) => data.signals(),
            Data::Csv(data) => &data.signals,
        }
    }

    pub fn bounds(&self) -> [f64; 2] {
        match &self.data {
            Data::Pevt(data) => [0., data.end().seconds()],
            Data::Csv(data) => [data.times[0], *data.times.last().unwrap()],
        }
    }

    fn at(&self, channel: usize, x: f64, shift: f64) -> Result<Option<f64>> {
        match &self.data {
            Data::Pevt(data) => data.sample_shifted(channel, x, shift, &mut data.worker()),
            Data::Csv(data) => Ok(data.at(channel, x, shift)),
        }
    }
}

fn has_extension(path: &Path, goal: &str) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(goal))
}
fn is_csv(path: &Path) -> bool {
    has_extension(path, "csv")
}

impl Entry {
    pub fn info(&self) -> DatasetInfo {
        let dataset = &self.dataset;
        let source = match &dataset.data {
            Data::Pevt(_) => Source::PEVT,
            Data::Csv(_) => Source::CSV,
        };
        let first = dataset.paths[0]
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let name = if dataset.paths.len() == 1 {
            first.into_owned()
        } else {
            format!("{first} +{}", dataset.paths.len() - 1)
        };
        let (records, digital_records, modes, dimension, steady, status, diagnostic, metadata) =
            match &dataset.data {
                Data::Pevt(data) => (
                    data.event_count(),
                    data.raw_digital_count,
                    Some(data.mode_count()),
                    Some(data.dimension()),
                    data.loop_times().map(|a| a.map(T128::seconds)),
                    data.status.clone(),
                    data.diagnostic.clone(),
                    data.metadata.clone(),
                ),
                Data::Csv(data) => (
                    data.times.len(),
                    0,
                    None,
                    None,
                    None,
                    "READY".into(),
                    data.diagnostic.clone(),
                    data.provenance.clone().unwrap_or(serde_json::Value::Null),
                ),
            };
        DatasetInfo {
            id: self.id,
            revision: self.revision,
            name,
            source,
            paths: dataset.paths.clone(),
            offset: self.offset,
            range: dataset.bounds(),
            steady,
            signals: dataset.signals().to_vec(),
            records,
            digital_records,
            modes,
            dimension,
            status,
            diagnostic,
            metadata,
        }
    }
}

impl DatasetRegistry {
    pub fn import(&mut self, datasets: Vec<Dataset>, append: bool) {
        if !append {
            self.entries.clear();
            self.sequence = 0;
        }
        for dataset in datasets {
            self.sequence += 1;
            let id = self.sequence;
            self.entries.insert(
                id,
                Entry {
                    id,
                    revision: 0,
                    offset: 0.,
                    dataset: Arc::new(dataset),
                },
            );
        }
    }

    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries.values()
    }
    pub fn get(&self, id: u64) -> Result<&Entry> {
        self.entries.get(&id).context("unknown dataset")
    }
    pub fn list(&self) -> Vec<DatasetInfo> {
        self.entries().map(Entry::info).collect()
    }
    pub fn remove(&mut self, id: u64) {
        self.entries.remove(&id);
    }

    pub fn set_offset(&mut self, id: u64, offset: f64) -> Result<()> {
        let entry = self.entries.get_mut(&id).context("unknown dataset")?;
        let [a, b] = entry.dataset.bounds();
        ensure!(
            T128::from_seconds(offset).is_some()
                && (a + offset).is_finite()
                && (b + offset).is_finite()
                && (a == b || a + offset < b + offset),
            "time offset out of range"
        );
        entry.offset = offset;
        Ok(())
    }

    pub fn replace(&mut self, id: u64, previous: &Arc<Dataset>, dataset: Dataset) -> bool {
        let Some(entry) = self.entries.get_mut(&id) else {
            return false;
        };
        if !Arc::ptr_eq(&entry.dataset, previous) {
            return false;
        }
        entry.revision += 1;
        entry.dataset = Arc::new(dataset);
        true
    }

    fn resolve(&self, key: &str) -> Result<Channel> {
        let (dataset, signal) = key.split_once("::").context("missing dataset namespace")?;
        let id = dataset
            .strip_prefix("DS-")
            .context("invalid dataset namespace")?
            .parse::<u64>()?;
        let entry = self.get(id)?;
        let index = entry
            .dataset
            .signals()
            .iter()
            .position(|s| s.id == signal)
            .with_context(|| format!("unknown signal {key}"))?;
        Ok(Channel {
            id,
            data: entry.dataset.clone(),
            index,
            shift: entry.offset,
        })
    }

    pub fn plan(&self, traces: Vec<Trace>) -> Result<QueryPlan> {
        ensure!(traces.len() <= 256, "too many channels in one query");
        Ok(QueryPlan(
            traces
                .into_iter()
                .map(|trace| match trace {
                    Trace::Signal { id } => Ok(Resolved::Signal(self.resolve(&id)?)),
                    Trace::Difference { a, b } => {
                        let (a, b) = (self.resolve(&a)?, self.resolve(&b)?);
                        ensure!(
                            a.id != b.id && a.analog() && b.analog(),
                            "difference needs analog channels from different datasets"
                        );
                        Ok(Resolved::Difference(a, b))
                    }
                })
                .collect::<Result<_>>()?,
        ))
    }
}

struct Channel {
    id: u64,
    data: Arc<Dataset>,
    index: usize,
    shift: f64,
}

impl Channel {
    fn analog(&self) -> bool {
        match &self.data.data {
            Data::Pevt(data) => data.is_analog(self.index),
            Data::Csv(_) => true,
        }
    }
    fn at(&self, x: f64) -> Result<Option<f64>> {
        self.data.at(self.index, x, self.shift)
    }
    fn bounds(&self) -> [f64; 2] {
        let range = self.data.bounds();
        if let Data::Pevt(data) = &self.data.data {
            return [self.shift, crate::pevt::shifted_end(data.end(), self.shift)];
        }
        range.map(|x| x + self.shift)
    }
}

enum Resolved {
    Signal(Channel),
    Difference(Channel, Channel),
}

pub struct QueryPlan(Vec<Resolved>);

impl QueryPlan {
    pub fn window(&self, view: Viewport) -> Result<Vec<Wave>> {
        view.validate()?;
        let mut groups = BTreeMap::new();
        let mut waves: Vec<_> = self.0.iter().map(|_| Wave::default()).collect();
        for (i, trace) in self.0.iter().enumerate() {
            match trace {
                Resolved::Signal(channel) => groups
                    .entry(channel.id)
                    .or_insert_with(Vec::new)
                    .push((i, channel)),
                Resolved::Difference(a, b) => waves[i] = difference(a, b, view)?,
            }
        }
        for group in groups.values() {
            let channel = group[0].1;
            match &channel.data.data {
                Data::Csv(data) => {
                    for (i, col) in group {
                        waves[*i] = data.wave(col.index, view, col.shift);
                    }
                }
                Data::Pevt(data) => {
                    let channels: Vec<_> = group.iter().map(|(_, c)| c.index).collect();
                    for ((i, _), wave) in
                        group
                            .iter()
                            .zip(data.waves(&channels, view, channel.shift)?)
                    {
                        waves[*i] = wave;
                    }
                }
            }
        }
        Ok(waves)
    }

    pub fn cursor(&self, times: [f64; 2]) -> Result<Vec<[f64; 2]>> {
        ensure!(times.iter().all(|x| x.is_finite()), "invalid cursor time");
        self.0
            .iter()
            .map(|trace| {
                let value = |t| match trace {
                    Resolved::Signal(channel) => channel.at(t),
                    Resolved::Difference(a, b) => Ok(a.at(t)?.zip(b.at(t)?).map(|(a, b)| a - b)),
                };
                Ok([
                    value(times[0])?.unwrap_or(f64::NAN),
                    value(times[1])?.unwrap_or(f64::NAN),
                ])
            })
            .collect()
    }
}

fn difference(a: &Channel, b: &Channel, view: Viewport) -> Result<Wave> {
    let av = a.bounds();
    let bv = b.bounds();
    let lo = view.start.max(av[0]).max(bv[0]);
    let hi = view.end.min(av[1]).min(bv[1]);
    if lo > hi {
        return Ok(Wave::default());
    }
    let (grid, other, sign) = if matches!(&a.data.data, Data::Csv(_)) {
        (a, b, 1.)
    } else {
        (b, a, -1.)
    };
    let (times, values): (Vec<_>, Vec<_>) = match &grid.data.data {
        Data::Csv(csv) => {
            let rows = csv.slice(lo, hi, grid.shift);
            let times = &csv.times[rows.clone()];
            let base = &csv.values[grid.index][rows];
            let values = match &other.data.data {
                Data::Csv(data) => times
                    .par_iter()
                    .zip(base)
                    .map(|(&t, &y)| {
                        Ok(sign
                            * (y - data
                                .at(other.index, t + grid.shift, other.shift)
                                .context("CSV overlap changed")?))
                    })
                    .collect::<Result<Vec<_>>>()?,
                Data::Pevt(pevt) => {
                    let offset = T128::from_seconds(grid.shift)
                        .context("invalid CSV offset")?
                        .ticks()
                        - T128::from_seconds(other.shift)
                            .context("invalid PEVT offset")?
                            .ticks();
                    times
                        .par_chunks(4096)
                        .zip(base.par_chunks(4096))
                        .map_init(
                            || pevt.worker(),
                            |replay, (xs, ys)| {
                                xs.iter()
                                    .zip(ys)
                                    .map(|(&t, &y)| {
                                        let at = if t + grid.shift == other.bounds()[1] {
                                            pevt.end()
                                        } else {
                                            T128::from_ticks(
                                                T128::from_seconds(t)
                                                    .context("CSV time outside T128")?
                                                    .ticks()
                                                    + offset,
                                            )
                                            .context("shifted CSV time outside T128")?
                                        };
                                        let model = pevt.sample_analog(
                                            other.index,
                                            at.max(T128::ZERO).min(pevt.end()),
                                            replay,
                                        )?;
                                        Ok(sign * (y - model))
                                    })
                                    .collect::<Result<Vec<_>>>()
                            },
                        )
                        .collect::<Result<Vec<_>>>()?
                        .into_iter()
                        .flatten()
                        .collect()
                }
            };
            (times.iter().map(|t| t + grid.shift).collect(), values)
        }
        Data::Pevt(_) => {
            let times: Vec<_> = (0..=view.width)
                .map(|i| lo + (hi - lo) * (i as f64 / view.width as f64))
                .collect();
            let mut values = Vec::with_capacity(times.len());
            for &x in &times {
                let value = a
                    .at(x)?
                    .zip(b.at(x)?)
                    .map(|(a, b)| a - b)
                    .context("PEVT overlap changed")?;
                values.push(value);
            }
            (times, values)
        }
    };
    ensure!(
        values.iter().all(|y| y.is_finite()),
        "nonfinite difference sample"
    );
    if values.is_empty() {
        return Ok(Wave::default());
    }
    let count = values.len();
    let max = values.iter().map(|x| x.abs()).fold(0., f64::max);
    let rms = if max == 0. {
        0.
    } else {
        max * (values.iter().map(|x| (x / max).powi(2)).sum::<f64>() / count as f64).sqrt()
    };
    let mut wave = Wave {
        count,
        rms: Some(rms),
        max_abs: Some(max),
        markers: Markers::fits(count).then(|| Markers {
            time: times.clone(),
            value: values.clone(),
        }),
        ..Wave::default()
    };
    if count <= view.width * 2 {
        wave.time = times;
        wave.value = values;
        return Ok(wave);
    }
    let envelope = Envelope::new(&values);
    let mut from = 0;
    for (i, (_, end)) in buckets(view.start, view.end, view.width).enumerate() {
        let to = if i + 1 == view.width {
            count
        } else {
            times.partition_point(|&t| t < end)
        };
        if let Some([a, b]) = envelope.range(&values, from, to) {
            wave.push(times[a], values[a]);
            if b != a {
                wave.push(times[b], values[b]);
            }
        }
        from = to;
    }
    Ok(wave)
}

/// Little-endian f64 slots. A frame starts with the series count, followed
/// by point count, raw stats count, RMS, max |Δ|, and marker count.
/// Each series then contains t[N], y[N], marker t[M], and marker y[M].
pub fn encode_window(waves: Vec<Wave>) -> Vec<u8> {
    let slots = 1 + waves
        .iter()
        .map(|wave| {
            5 + 2
                * (wave.time.len()
                    + wave
                        .markers
                        .as_ref()
                        .map_or(0, |markers| markers.time.len()))
        })
        .sum::<usize>();
    let mut bytes = Vec::with_capacity(slots * 8);
    let mut push = |value: f64| bytes.extend_from_slice(&value.to_le_bytes());
    push(waves.len() as f64);
    for wave in waves {
        push(wave.time.len() as f64);
        push(wave.count as f64);
        push(wave.rms.unwrap_or(f64::NAN));
        push(wave.max_abs.unwrap_or(f64::NAN));
        push(
            wave.markers
                .as_ref()
                .map_or(0, |markers| markers.time.len()) as f64,
        );
        for value in wave.time.into_iter().chain(wave.value) {
            push(value);
        }
        if let Some(markers) = wave.markers {
            for value in markers.time.into_iter().chain(markers.value) {
                push(value);
            }
        }
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_marker_columns_and_zero_count_in_little_endian() {
        let bytes = encode_window(vec![
            Wave {
                time: vec![0.25, 0.75],
                value: vec![-2., 3.],
                count: 3,
                rms: Some(2.),
                max_abs: Some(3.),
                markers: Some(Markers {
                    time: vec![0.25, 0.5, 0.75],
                    value: vec![-2., 1., 3.],
                }),
            },
            Wave::default(),
        ]);
        let expected = [
            2_f64, // Series
            2.,
            3.,
            2.,
            3.,
            3., // Wave and marker headers
            0.25,
            0.75,
            -2.,
            3., // Wave columns
            0.25,
            0.5,
            0.75,
            -2.,
            1.,
            3., // Marker columns
            0.,
            0.,
            f64::NAN,
            f64::NAN,
            0., // Empty next series
        ];
        assert_eq!(&bytes[8..16], &2_f64.to_le_bytes());
        assert_eq!(bytes.len(), expected.len() * 8);
        for (slot, expected) in bytes.chunks_exact(8).zip(expected) {
            let value = f64::from_le_bytes(slot.try_into().unwrap());
            assert_eq!(value.to_bits(), expected.to_bits());
        }
    }

    #[test]
    fn difference_markers_use_raw_values_before_downsampling() -> Result<()> {
        let root =
            std::env::temp_dir().join(format!("pulse-markers-difference-{}", std::process::id()));
        std::fs::create_dir_all(&root)?;
        let paths = [root.join("a.csv"), root.join("b.csv")];
        for (path, multiplier) in paths.iter().zip([2, 1]) {
            let mut table = String::from("time_s,y\n");
            use std::fmt::Write;
            for i in 0..=100 {
                writeln!(table, "{i},{}", multiplier * i)?;
            }
            std::fs::write(path, table)?;
        }
        let mut registry = DatasetRegistry::default();
        registry.import(
            paths
                .into_iter()
                .map(|p| Dataset::open(vec![p]))
                .collect::<Result<_>>()?,
            false,
        );
        std::fs::remove_dir_all(root)?;
        let plan = registry.plan(vec![Trace::Difference {
            a: "DS-1::c:y".into(),
            b: "DS-2::c:y".into(),
        }])?;
        let view = Viewport {
            start: 0.,
            end: 99.,
            width: 8,
        };
        let waves = plan.window(view)?;
        let wave = &waves[0];
        let expected: Vec<_> = (0..100).map(f64::from).collect();
        assert!(wave.time.len() <= 16);
        assert_eq!(wave.count, 100);
        let markers = wave.markers.as_ref().unwrap();
        assert_eq!(markers.time, expected);
        assert_eq!(markers.value, expected);
        assert!(plan.window(Viewport { end: 100., ..view })?[0]
            .markers
            .is_none());
        Ok(())
    }
}
