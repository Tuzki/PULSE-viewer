use crate::{
    envelope::{buckets, Envelope},
    Markers, Signal, SignalKind, Viewport, Wave,
};
use anyhow::{ensure, Context, Result};
use csv::{ByteRecord, ReaderBuilder};
use rayon::prelude::*;
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    fs,
    ops::Range,
    path::{Path, PathBuf},
};

pub(crate) struct CsvData {
    pub signals: Vec<Signal>,
    pub times: Vec<f64>,
    pub values: Vec<Vec<f64>>,
    pub provenance: Option<serde_json::Value>,
    pub provenance_path: Option<PathBuf>,
    pub diagnostic: Option<String>,
    indexes: Vec<Envelope>,
}

#[derive(Default, Deserialize)]
struct Channel {
    pulse: String,
    #[serde(default)]
    resolved_component: String,
    #[serde(default)]
    plecs_component: String,
    #[serde(default)]
    resolved_signal: String,
    #[serde(default)]
    plecs_signal: String,
    #[serde(default)]
    unit: String,
}

pub(crate) fn provenance_path(path: &Path) -> Option<PathBuf> {
    let parent = path.parent()?;
    let direct = parent.join("provenance.json");
    if direct.is_file() {
        return Some(direct);
    }
    // The Case Set stores provenance one level above its plecs/ export.
    parent
        .file_name()
        .filter(|name| name.eq_ignore_ascii_case("plecs"))?;
    parent
        .parent()
        .map(|p| p.join("provenance.json"))
        .filter(|p| p.is_file())
}

fn number(bytes: &[u8]) -> Result<f64> {
    let value: f64 = std::str::from_utf8(bytes)?.trim().parse()?;
    ensure!(value.is_finite(), "nonfinite CSV value");
    Ok(value)
}

fn is_time(header: &str) -> bool {
    let lower = header.to_ascii_lowercase();
    matches!(lower.as_str(), "time_s" | "time" | "time / s" | "time [s]")
}

impl CsvData {
    pub fn open(paths: &[PathBuf]) -> Result<Self> {
        let provenance_path = provenance_path(&paths[0]);
        let (provenance, mut diagnostic) = match provenance_path
            .as_ref()
            .map(|p| -> Result<_> {
                ensure!(
                    fs::metadata(p)?.len() <= 8 * 1024 * 1024,
                    "provenance.json exceeds 8 MiB"
                );
                Ok(serde_json::from_reader(fs::File::open(p)?)?)
            })
            .transpose()
        {
            Ok(value) => (value, None),
            Err(error) => (None, Some(format!("provenance.json: {error:#}"))),
        };
        let channels: HashMap<_, _> = if let Some(entries) = provenance
            .as_ref()
            .and_then(|p: &serde_json::Value| p.get("channels"))
        {
            match serde_json::from_value::<Vec<Channel>>(entries.clone()) {
                Ok(channels) => channels
                    .into_iter()
                    .map(|entry| (entry.pulse.clone(), entry))
                    .collect(),
                Err(error) => {
                    diagnostic = Some(format!("provenance.json channels: {error}"));
                    HashMap::new()
                }
            }
        } else {
            HashMap::new()
        };
        let mut data = Self {
            signals: Vec::new(),
            times: Vec::new(),
            values: Vec::new(),
            provenance,
            provenance_path,
            diagnostic,
            indexes: Vec::new(),
        };
        let mut schema = Vec::new();
        for (index, path) in paths.iter().enumerate() {
            let mut csv = ReaderBuilder::new()
                .comment(Some(b'#'))
                .trim(csv::Trim::All)
                .buffer_capacity(128 * 1024)
                .from_path(path)?;
            let headers: Vec<_> = csv
                .headers()?
                .iter()
                .map(|name| name.trim_start_matches('\u{feff}').to_owned())
                .collect();
            ensure!(
                headers.len() >= 2
                    && headers.iter().all(|name| !name.is_empty())
                    && headers.iter().collect::<HashSet<_>>().len() == headers.len(),
                "CSV requires a time column and unique named channels: {}",
                path.display()
            );
            let time = headers.iter().position(|name| is_time(name)).unwrap_or(0);
            if index == 0 {
                schema = headers.clone();
                for (col, original) in headers.iter().enumerate() {
                    if col == time {
                        continue;
                    }
                    let mapped = channels.get(original);
                    let (name, unit) = mapped.map_or_else(
                        || (original.clone(), String::new()),
                        |mapping| {
                            let component = if mapping.resolved_component.is_empty() {
                                &mapping.plecs_component
                            } else {
                                &mapping.resolved_component
                            };
                            let signal = if mapping.resolved_signal.is_empty() {
                                &mapping.plecs_signal
                            } else {
                                &mapping.resolved_signal
                            };
                            let name = [component.as_str(), signal.as_str()]
                                .into_iter()
                                .filter(|s| !s.is_empty())
                                .collect::<Vec<_>>()
                                .join(" / ");
                            (
                                if name.is_empty() {
                                    original.clone()
                                } else {
                                    name
                                },
                                mapping.unit.clone(),
                            )
                        },
                    );
                    data.signals.push(Signal {
                        id: format!("c:{original}"),
                        original: original.clone(),
                        name,
                        unit,
                        kind: SignalKind::Analog,
                    });
                    data.values.push(Vec::new());
                }
            } else {
                ensure!(
                    schema == headers,
                    "CSV shard header mismatch: {}",
                    path.display()
                );
            }
            let mut row = ByteRecord::new();
            let mut sample = Vec::with_capacity(data.values.len());
            let mut first = true;
            while csv
                .read_byte_record(&mut row)
                .with_context(|| path.display().to_string())?
            {
                let parse = || {
                    format!(
                        "{} line {}",
                        path.display(),
                        row.position().map_or(0, csv::Position::line)
                    )
                };
                let at = number(&row[time]).with_context(parse)?;
                ensure!(
                    data.times.last().is_none_or(|last| at >= *last),
                    "CSV time decreases at {}",
                    parse()
                );
                sample.clear();
                for (col, field) in row.iter().enumerate() {
                    if col != time {
                        sample.push(number(field).with_context(parse)?);
                    }
                }
                // Only deduplicate identical boundary rows between shards. A CSV
                // can carry a genuine pre/post switch pair at the same time.
                if !(first
                    && data.times.last() == Some(&at)
                    && data
                        .values
                        .iter()
                        .zip(&sample)
                        .all(|(y, v)| y.last() == Some(v)))
                {
                    data.times.push(at);
                    for (column, value) in data.values.iter_mut().zip(&sample) {
                        column.push(*value);
                    }
                }
                first = false;
            }
            ensure!(!first, "CSV shard has no samples: {}", path.display());
        }
        data.indexes = data
            .values
            .par_iter()
            .map(|column| Envelope::new(column))
            .collect();
        Ok(data)
    }

    pub fn slice(&self, start: f64, end: f64, offset: f64) -> Range<usize> {
        self.times.partition_point(|&t| t + offset < start)
            ..self.times.partition_point(|&t| t + offset <= end)
    }

    pub fn wave(&self, channel: usize, view: Viewport, offset: f64) -> Wave {
        let full = self.slice(view.start, view.end, offset);
        let mut wave = Wave::default();
        let values = &self.values[channel];
        if Markers::fits(full.len()) {
            wave.markers = Some(Markers {
                time: self.times[full.clone()]
                    .iter()
                    .map(|t| t + offset)
                    .collect(),
                value: values[full.clone()].to_vec(),
            });
        }
        if full.len() <= 2 * view.width {
            wave.time = self.times[full.clone()]
                .iter()
                .map(|t| t + offset)
                .collect();
            wave.value.extend_from_slice(&values[full]);
            return wave;
        }
        let mut from = full.start;
        for (i, (_, stop)) in buckets(view.start, view.end, view.width).enumerate() {
            let to = if i + 1 == view.width {
                full.end
            } else {
                self.times.partition_point(|&t| t + offset < stop)
            };
            if let Some([first, second]) = self.indexes[channel].range(values, from, to) {
                wave.push(self.times[first] + offset, values[first]);
                if second != first {
                    wave.push(self.times[second] + offset, values[second]);
                }
            }
            from = to;
        }
        wave
    }

    pub fn at(&self, channel: usize, time: f64, offset: f64) -> Option<f64> {
        let upper = self.times.partition_point(|&t| t + offset <= time);
        let lower = upper.checked_sub(1)?;
        let x = self.times[lower] + offset;
        let y = &self.values[channel];
        if x == time {
            return Some(y[lower]);
        }
        let next = self.times.get(upper)? + offset;
        Some(y[lower] + (y[upper] - y[lower]) * ((time - x) / (next - x)))
    }
}

pub(crate) fn shard_number(path: &Path) -> Option<(&str, usize)> {
    let (prefix, suffix) = path.file_stem()?.to_str()?.rsplit_once('_')?;
    if suffix.len() != 3 || !suffix.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((prefix, suffix.parse().ok()?))
}

pub(crate) fn discover_shards(first: &Path) -> Vec<PathBuf> {
    let Some((prefix, 1)) = shard_number(first) else {
        return vec![first.to_path_buf()];
    };
    let mut shards = vec![first.to_path_buf()];
    let extension = first.extension().unwrap().to_string_lossy();
    for i in 2..=999 {
        let path = first.with_file_name(format!("{prefix}_{i:03}.{extension}"));
        if !path.is_file() {
            break;
        }
        shards.push(path);
    }
    shards
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn marks_only_up_to_one_hundred_original_rows() {
        let times: Vec<_> = (0..=100).map(f64::from).collect();
        let values: Vec<_> = times.iter().map(|t| t * t).collect();
        let data = CsvData {
            signals: Vec::new(),
            times,
            indexes: vec![Envelope::new(&values)],
            values: vec![values],
            provenance: None,
            provenance_path: None,
            diagnostic: None,
        };
        let view = Viewport {
            start: 0.25,
            end: 99.25,
            width: 10,
        };
        let wave = data.wave(0, view, 0.25);
        assert!(wave.time.len() <= 20);
        let markers = wave.markers.unwrap();
        assert_eq!(
            markers.time,
            (0..100).map(|x| f64::from(x) + 0.25).collect::<Vec<_>>()
        );
        assert_eq!(markers.value, data.values[0][..100]);
        assert!(data
            .wave(
                0,
                Viewport {
                    end: 100.25,
                    ..view
                },
                0.25
            )
            .markers
            .is_none());
        assert!(data
            .wave(
                0,
                Viewport {
                    start: -2.,
                    end: -1.,
                    ..view
                },
                0.25
            )
            .markers
            .is_none());
    }

    #[test]
    fn stitches_csv_and_preserves_spike() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("pulse-wave-csv-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        let first = dir.join("waveforms_001.csv");
        let second = dir.join("waveforms_002.csv");
        let mut f = fs::File::create(&first)?;
        write!(f, "# export\r\n\"Time / s\",\"CH003\"\r\n")?;
        for i in 0..80 {
            writeln!(f, "{i}e-6,{}", if i == 51 { 932.1 } else { 0.0 })?;
        }
        fs::write(&second, "\"Time / s\",\"CH003\"\n79e-6,0\n80e-6,-2\n")?;
        fs::write(
            dir.join("provenance.json"),
            r#"{"channels":[{"pulse":"CH003","resolved_component":"V_ac1","unit":"V"}]}"#,
        )?;
        let data = CsvData::open(&discover_shards(&first))?;
        assert_eq!(data.times.len(), 81);
        assert_eq!(data.signals[0].name, "V_ac1");
        let wave = data.wave(
            0,
            Viewport {
                start: 0.,
                end: 80e-6,
                width: 2,
            },
            0.,
        );
        assert!(wave.value.contains(&932.1));
        assert!(wave.value.contains(&-2.));
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}
