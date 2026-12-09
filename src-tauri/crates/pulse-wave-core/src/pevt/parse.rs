use super::*;
use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::Read,
    path::Path,
};

const FILE_MAX: u64 = 512 * 1024 * 1024;
const MAX_EVENTS: usize = 10_000_000;
const NONE: usize = u32::MAX as usize;

pub(super) struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (prefix, tail) = self
            .0
            .split_at_checked(n)
            .context("truncated PULSEES1 record")?;
        self.0 = tail;
        Ok(prefix)
    }
    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into()?))
    }
    fn u32(&mut self) -> Result<usize> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into()?) as usize)
    }
    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into()?))
    }
    fn f64(&mut self) -> Result<f64> {
        let value = f64::from_bits(self.u64()?);
        ensure!(value.is_finite(), "nonfinite PULSEES1 value");
        Ok(value)
    }
    fn time(&mut self) -> Result<T128> {
        Ok(T128 {
            whole: self.u64()? as i64,
            tick: self.u64()?,
            subtick: self.u64()?,
        })
    }
    fn fixed(&self, count: usize, size: usize) -> Result<()> {
        ensure!(
            count.checked_mul(size) == Some(self.0.len()),
            "incorrect fixed-size record count"
        );
        Ok(())
    }
    fn count_fits(&self, count: usize, minimum: usize) -> Result<()> {
        ensure!(
            count <= self.0.len() / minimum,
            "record count exceeds section length"
        );
        Ok(())
    }
    fn done(self) -> Result<()> {
        ensure!(self.0.is_empty(), "unconsumed PULSEES1 section data");
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Section<'a> {
    count: usize,
    bytes: &'a [u8],
}

fn sections(bytes: &[u8]) -> Result<[Option<Section<'_>>; 11]> {
    let mut r = Reader(bytes);
    let magic = r.take(8)?;
    let version = r.u16()?;
    let count = r.u16()?;
    ensure!(
        magic == b"PULSEES1" && version == 1 && matches!(count, 9 | 10) && r.u32()? == 0,
        "invalid PULSEES1 header"
    );
    let mut sections = [None; 11];
    for _ in 0..count {
        let id = r.u32()?;
        let codec = r.u32()?;
        let stored = usize::try_from(r.u64()?)?;
        let decoded = usize::try_from(r.u64()?)?;
        let count = usize::try_from(r.u64()?)?;
        let digest = r.take(32)?;
        ensure!(
            (1..=10).contains(&id) && sections[id].is_none() && codec == 0 && stored == decoded,
            "invalid or duplicate PULSEES1 section {id}"
        );
        let bytes = r.take(stored)?;
        ensure!(
            Sha256::digest(bytes).as_slice() == digest,
            "SHA-256 mismatch in PULSEES1 section {id}"
        );
        sections[id] = Some(Section { count, bytes });
    }
    r.done()?;
    ensure!(
        sections[1..=9].iter().all(Option::is_some),
        "missing required PULSEES1 section"
    );
    for id in [1, 3, 9] {
        ensure!(
            sections[id].unwrap().count == 1,
            "invalid JSON section {id} record count"
        );
    }
    Ok(sections)
}

#[derive(Deserialize)]
struct Metadata {
    state_dimension: usize,
    value_slot_count: usize,
    modal_component_count: usize,
    initial_event_id: usize,
    boundary_rule: String,
    signals: Vec<Observation>,
    #[serde(default)]
    typed_signal_names: Vec<String>,
}

#[derive(Deserialize)]
struct Observation {
    signal_id: usize,
    name: String,
    unit: String,
}

#[derive(Deserialize)]
struct Definition {
    definition_id: usize,
    state_matrix: usize,
    observation_rows: Vec<Row>,
    #[serde(default)]
    dynamic_bindings: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct Row {
    signal_id: usize,
    row_block_id: usize,
}

#[derive(Deserialize)]
struct Run {
    status: String,
    last_event_id: usize,
    diagnostic: Option<String>,
    steady_state_loop: Option<Loop>,
}

#[derive(Deserialize)]
struct Loop {
    loop_start_t128: [String; 3],
    loop_end_t128: [String; 3],
    period_t128: [String; 3],
    target_end_t128: [String; 3],
    loop_start_event_id: usize,
    loop_end_event_id: usize,
}

pub(super) fn open(path: &Path) -> Result<Pevt> {
    let file = File::open(path)?;
    let length = file.metadata()?.len();
    ensure!(length <= FILE_MAX, "PULSEES1 archive exceeds 512 MiB");
    let mut bytes = Vec::with_capacity(length as usize);
    file.take(FILE_MAX + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == length,
        "PULSEES1 changed while reading"
    );
    let data = sections(&bytes)?;
    let get = |id: usize| data[id].unwrap();
    let catalog: Metadata = serde_json::from_slice(get(1).bytes).context("PULSEES1 metadata")?;
    let n = catalog.state_dimension;
    ensure!(
        (1..=10_000).contains(&n)
            && catalog.boundary_rule == "POST_MODE"
            && catalog.initial_event_id == 0
            && catalog.value_slot_count == 0,
        "unsupported PULSEES1 metadata"
    );
    let mut signals = Vec::new();
    let mut indexes = HashMap::new();
    let mut names = HashSet::new();
    for signal in catalog.signals {
        ensure!(
            !signal.name.is_empty()
                && names.insert(signal.name.clone())
                && indexes.insert(signal.signal_id, signals.len()).is_none(),
            "invalid analog signal catalog"
        );
        signals.push(Signal {
            id: format!("a{}", signal.signal_id),
            original: signal.name.clone(),
            name: signal.name,
            unit: signal.unit,
            kind: SignalKind::Analog,
        });
    }
    let analog_count = signals.len();

    let modes = parse_modes(get(2), get(3), n, &indexes)?;
    let equations = parse_equations(get(5), modes.len())?;
    let mut values = Reader(get(4).bytes);
    ensure!(
        get(4).count == 1 && values.u32()? == 0,
        "unsupported dynamic PULSEES1 value table"
    );
    values.done()?;
    let states = parse_states(get(6), n)?;
    let events = parse_events(
        get(7),
        catalog.modal_component_count,
        states.len() / n,
        equations.len(),
        get(8).count,
    )?;
    let flows = parse_flows(get(8), &events)?;
    let end: Run = serde_json::from_slice(get(9).bytes).context("PULSEES1 run status")?;
    ensure!(
        end.last_event_id == events.len() - 1
            && matches!(
                end.status.as_str(),
                "COMPLETED" | "STOPPED_UNRESOLVED" | "STOPPED_ERROR" | "TIMEOUT"
            ),
        "invalid PULSEES1 run status"
    );
    let recorded_end = events.last().unwrap().time;
    let steady = end
        .steady_state_loop
        .map(|entry| -> Result<_> {
            let start = T128::parse(entry.loop_start_t128)?;
            let end = T128::parse(entry.loop_end_t128)?;
            let target = T128::parse(entry.target_end_t128)?;
            let period = T128::parse(entry.period_t128)?.ticks();
            ensure!(
                start < end
                    && end <= recorded_end
                    && recorded_end <= target
                    && end.ticks() - start.ticks() == period
                    && events
                        .get(entry.loop_start_event_id)
                        .is_some_and(|event| event.time == start)
                    && events
                        .get(entry.loop_end_event_id)
                        .is_some_and(|event| event.time == end),
                "invalid PULSEES1 steady-state loop"
            );
            Ok(Steady {
                start,
                end,
                target,
                period,
            })
        })
        .transpose()?;
    let typed = parse_digital(data[10], &events, catalog.typed_signal_names)?;
    for stream in &typed {
        signals.push(Signal {
            id: format!("d{}", stream.id),
            name: stream.name.clone(),
            original: stream.name.clone(),
            unit: if stream.kind == SignalKind::Time {
                "s".into()
            } else {
                String::new()
            },
            kind: stream.kind,
        });
    }
    let meta: serde_json::Value = serde_json::from_slice(get(1).bytes)?;
    Ok(Pevt {
        n,
        signals,
        analog_count,
        modes,
        equations,
        states,
        events,
        flows,
        typed,
        steady,
        status: end.status,
        diagnostic: end.diagnostic,
        metadata: meta,
        raw_digital_count: data[10].map_or(0, |s| s.count),
        overview: Overview::default(),
        replay: std::sync::Mutex::new(Replay::new(n)),
    })
}

fn parse_modes(
    section: Section<'_>,
    definitions: Section<'_>,
    n: usize,
    indexes: &HashMap<usize, usize>,
) -> Result<Vec<Mode>> {
    let mut r = Reader(section.bytes);
    r.count_fits(section.count, 12)?;
    let mut blocks = Vec::with_capacity(section.count);
    for i in 0..section.count {
        let id = r.u32()?;
        let rows = r.u32()?;
        let cols = r.u32()?;
        ensure!(
            id == i
                && rows <= 10_000
                && cols <= 10_000
                && rows * cols <= 1_000_000
                && (i != 0 || rows == 0 && cols == 0),
            "invalid matrix block {i}"
        );
        r.count_fits(rows * cols, 8)?;
        let values = (0..rows * cols)
            .map(|_| r.f64())
            .collect::<Result<Vec<_>>>()?;
        blocks.push(DMatrix::from_vec(rows, cols, values));
    }
    r.done()?;
    ensure!(!blocks.is_empty(), "missing matrix blocks");
    let entries: Vec<Definition> = serde_json::from_slice(definitions.bytes)?;
    let mut modes = Vec::with_capacity(entries.len());
    for (id, entry) in entries.into_iter().enumerate() {
        ensure!(
            entry.definition_id == id && entry.dynamic_bindings.is_empty(),
            "invalid static mode definition {id}"
        );
        let a = blocks
            .get(entry.state_matrix)
            .context("invalid generator block ID")?;
        ensure!(a.shape() == (n, n), "invalid generator dimensions");
        let mut observations = vec![None; indexes.len()];
        for row in entry.observation_rows {
            let k = *indexes
                .get(&row.signal_id)
                .context("invalid observation signal ID")?;
            let block = blocks
                .get(row.row_block_id)
                .context("invalid observation block ID")?;
            ensure!(
                block.shape() == (n, 1) && observations[k].is_none(),
                "invalid observation row"
            );
            observations[k] = Some(block.as_slice().to_vec());
        }
        let rows = observations
            .into_iter()
            .collect::<Option<_>>()
            .context("incomplete observations")?;
        modes.push(Mode {
            a: a.clone(),
            norm: norm_one(a),
            rows,
        });
    }
    Ok(modes)
}

fn parse_equations(section: Section<'_>, mode_count: usize) -> Result<Vec<usize>> {
    let mut r = Reader(section.bytes);
    r.fixed(section.count, 12)?;
    (0..section.count)
        .map(|i| {
            let id = r.u32()?;
            let definition = r.u32()?;
            ensure!(
                id == i && definition < mode_count && r.u32()? == 0,
                "invalid equation instance {i}"
            );
            Ok(definition)
        })
        .collect()
}

fn parse_states(section: Section<'_>, n: usize) -> Result<Vec<f64>> {
    let mut r = Reader(section.bytes);
    r.fixed(section.count, 8 + 8 * n)?;
    let mut states = Vec::with_capacity(section.count * n);
    for i in 0..section.count {
        ensure!(r.u32()? == i, "invalid slice ID");
        for _ in 0..n {
            states.push(r.f64()?);
        }
        ensure!(r.u32()? == 0, "unsupported dynamic state values");
    }
    Ok(states)
}

fn parse_events(
    section: Section<'_>,
    modal_count: usize,
    slices: usize,
    equations: usize,
    flows: usize,
) -> Result<Vec<Event>> {
    let mut r = Reader(section.bytes);
    ensure!(
        modal_count <= 10_000 && (2..=MAX_EVENTS).contains(&section.count),
        "invalid PULSEES1 event count"
    );
    r.count_fits(section.count, 72 + 8 * modal_count)?;
    let mut events = Vec::<Event>::with_capacity(section.count);
    for i in 0..section.count {
        let id = r.u64()?;
        let time = r.time()?;
        let version = r.u64()?;
        let repeated = r.u32()?;
        let kind = r.u32()?;
        let slice = r.u32()?;
        let before = r.u32()?;
        let equation = r.u32()?;
        let incoming = r.u32()?;
        let flow = r.u32()?;
        r.take(8 * modal_count)?;
        let members = r.u32()?;
        r.count_fits(members, 8)?;
        r.take(members * 8)?;
        let last = i + 1 == section.count;
        let valid_kind = if i == 0 {
            kind == 1 && time == T128::ZERO
        } else if last {
            kind == 6 && members == 0
        } else {
            matches!(kind, 2 | 4 | 5)
        };
        ensure!(
            id == i as u64
                && valid_kind
                && repeated <= 1
                && slice < slices
                && equation < equations
                && (before < equations || before == NONE)
                && (flow < flows || flow == NONE)
                && (incoming < flows || incoming == NONE)
                && events
                    .last()
                    .is_none_or(|previous| previous.time <= time && previous.version <= version),
            "invalid PULSEES1 event {i}"
        );
        events.push(Event {
            time,
            version,
            slice,
            equation,
            flow,
        });
    }
    r.done()?;
    Ok(events)
}

fn parse_flows(section: Section<'_>, events: &[Event]) -> Result<Vec<Flow>> {
    let mut r = Reader(section.bytes);
    r.fixed(section.count, 52)?;
    let mut flows = Vec::with_capacity(section.count);
    for i in 0..section.count {
        let id = r.u32()?;
        let reference = usize::try_from(r.u64()?)?;
        let origin = usize::try_from(r.u64()?)?;
        let seed = r.u32()?;
        let equation = r.u32()?;
        let offset = r.time()?;
        let current = events
            .get(reference)
            .context("invalid flow reference event")?;
        ensure!(
            id == i
                && current.flow == i
                && origin <= reference
                && events[origin].slice == seed
                && equation == current.equation
                && events
                    .get(reference + 1)
                    .is_some_and(|next| next.time > current.time),
            "invalid flow reference in PULSEES1 flow {i}"
        );
        flows.push(Flow {
            reference,
            seed,
            equation,
            offset,
        });
    }
    for (i, event) in events.iter().enumerate() {
        let positive = events.get(i + 1).is_some_and(|next| next.time > event.time);
        ensure!(
            if positive {
                flows
                    .get(event.flow)
                    .is_some_and(|flow| flow.reference == i)
            } else {
                event.flow == NONE
            },
            "invalid outgoing flow at event {i}"
        );
    }
    Ok(flows)
}

fn parse_digital(
    section: Option<Section<'_>>,
    events: &[Event],
    names: Vec<String>,
) -> Result<Vec<DigitalStream>> {
    let Some(section) = section else {
        return Ok(Vec::new());
    };
    ensure!(
        names.iter().collect::<HashSet<_>>().len() == names.len(),
        "duplicate typed-signal name"
    );
    let mut streams: Vec<Option<DigitalStream>> = (0..names.len()).map(|_| None).collect();
    let mut r = Reader(section.bytes);
    r.count_fits(section.count, 20)?;
    let mut previous = (0, 0);
    let mut event = 0;
    for _ in 0..section.count {
        let version = r.u64()?;
        let microstep = r.u32()?;
        let id = r.u32()?;
        let kind = r.u32()?;
        ensure!(
            (version, microstep) >= previous && id < names.len(),
            "invalid typed-signal order or ID"
        );
        previous = (version, microstep);
        while event + 1 < events.len() && events[event].version < version {
            event += 1;
        }
        ensure!(
            events[event].version == version,
            "typed signal refers to unknown checkpoint {version}"
        );
        let value = match kind {
            0 => DigitalValue::Event,
            1 => DigitalValue::Real(r.f64()?),
            2 => {
                let boolean = r.u32()?;
                ensure!(boolean <= 1, "invalid BOOL payload");
                DigitalValue::Bool(boolean == 1)
            }
            3 => {
                let value = r.time()?;
                ensure!(value >= T128::ZERO, "invalid TIME payload");
                DigitalValue::Time(value)
            }
            _ => bail!("unknown typed-signal kind {kind}"),
        };
        let stream = streams[id].get_or_insert_with(|| DigitalStream {
            id,
            name: names[id].clone(),
            kind: value.kind(),
            records: Vec::new(),
        });
        ensure!(stream.kind == value.kind(), "typed-signal kind changed");
        stream.records.push(DigitalRecord {
            version,
            microstep,
            time: events[event].time,
            value,
        });
    }
    r.done()?;
    Ok(streams.into_iter().flatten().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn rejects_digest_corruption_and_extra_bytes() {
        let mut data = Vec::new();
        write!(&mut data, "PULSEES1").unwrap();
        data.extend([1, 0, 9, 0, 0, 0, 0, 0]);
        for id in 1u32..=9 {
            data.extend(id.to_le_bytes());
            data.extend([0; 28]);
            data.extend(Sha256::digest([]));
        }
        data[16 + 24] = 1;
        data[16 + 64 * 2 + 24] = 1;
        data[16 + 64 * 8 + 24] = 1;
        assert!(sections(&data).is_ok());
        let mut extra = data.clone();
        extra.push(0);
        assert!(sections(&extra).is_err());
        data[16 + 45] ^= 1;
        assert!(sections(&data)
            .err()
            .unwrap()
            .to_string()
            .contains("SHA-256"));
    }
}
