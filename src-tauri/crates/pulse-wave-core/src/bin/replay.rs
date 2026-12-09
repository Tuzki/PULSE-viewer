use anyhow::{ensure, Context, Result};
use pulse_wave_core::{
    encode_window, Dataset, DatasetRegistry, DigitalValue, Pevt, Trace, Viewport, Wave, T128,
};
use serde_json::{json, Value};
use std::{
    io::{self, BufRead, BufWriter, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mode = args
        .next()
        .context("usage: replay sample ARCHIVE | bench ARCHIVE CSV")?;
    let path = PathBuf::from(args.next().context("missing archive path")?);
    if mode == "sample" {
        let data = Pevt::open(&path)?;
        let stdout = io::stdout();
        let mut out = BufWriter::new(stdout.lock());
        writeln!(
            out,
            "{}",
            json!({
                "channels": data.signals().iter().filter(|s| s.kind == pulse_wave_core::SignalKind::Analog)
                    .map(|s| &s.name).collect::<Vec<_>>(),
                "digital": data.digital_records().map(|(name, r)| {
                    let array = |t: T128| [t.whole.to_string(), t.tick.to_string(), t.subtick.to_string()];
                    let (kind, value) = match r.value {
                        DigitalValue::Event => ("EVENT", Value::Null),
                        DigitalValue::Real(y) => ("REAL", json!(y)),
                        DigitalValue::Bool(y) => ("BOOL", json!(u8::from(y))),
                        DigitalValue::Time(y) => ("TIME", json!(array(y))),
                    };
                    json!([r.version, array(r.time), r.microstep, name, kind, value])
                }).collect::<Vec<_>>(),
            })
        )?;
        for line in io::stdin().lock().lines() {
            let words: [String; 3] = serde_json::from_str(&line?)?;
            let t = T128 {
                whole: words[0].parse()?,
                tick: words[1].parse()?,
                subtick: words[2].parse()?,
            };
            writeln!(out, "{}", serde_json::to_string(&data.sample_exact(t)?)?)?;
        }
    } else if mode == "bench" {
        bench(
            &path,
            &PathBuf::from(args.next().context("missing first CSV shard")?),
        )?;
    } else {
        anyhow::bail!("unknown replay mode");
    }
    Ok(())
}

fn elapsed(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.
}

fn times(f: impl Fn() -> Result<usize>) -> Result<Value> {
    let mut durations = Vec::new();
    let mut points = 0;
    let mut first = Duration::ZERO;
    for i in 0..10 {
        let start = Instant::now();
        points = f()?;
        let duration = start.elapsed();
        if i == 0 {
            first = duration;
        }
        durations.push(duration.as_secs_f64() * 1000.);
    }
    durations.sort_by(f64::total_cmp);
    Ok(
        json!({"first_ms": first.as_secs_f64() * 1000., "p50_ms": (durations[4] + durations[5]) / 2.,
        "max_ms": durations[9], "points": points}),
    )
}

fn bench(path: &Path, csv_path: &Path) -> Result<()> {
    let mut registry = DatasetRegistry::default();
    let start = Instant::now();
    let pevt = Dataset::open(vec![path.into()])?;
    let pevt_ms = elapsed(start);
    registry.import(vec![pevt], false);
    let start = Instant::now();
    let csv = Dataset::open(vec![csv_path.into()])?;
    let csv_ms = elapsed(start);
    registry.import(vec![csv], true);
    let meta = registry.list();
    let analog = |id: usize| {
        meta[id - 1usize]
            .signals
            .iter()
            .filter(|s| s.kind == pulse_wave_core::SignalKind::Analog)
            .map(move |s| Trace::Signal {
                id: format!("DS-{id}::{}", s.id),
            })
            .collect::<Vec<_>>()
    };
    let pevt_q = registry.plan(analog(1))?;
    let csv_q = registry.plan(analog(2))?;
    let view = Viewport {
        start: 0.,
        end: 0.3,
        width: 1200,
    };
    let deep = Viewport {
        start: 0.2001,
        end: 0.200125,
        ..view
    };
    let mixed = registry.plan(vec![
        Trace::Signal {
            id: "DS-1::a2".into(),
        },
        Trace::Signal {
            id: "DS-2::c:CH003".into(),
        },
        Trace::Difference {
            a: "DS-1::a2".into(),
            b: "DS-2::c:CH003".into(),
        },
    ])?;
    let bench = |query: &pulse_wave_core::QueryPlan, view| {
        times(|| {
            let waves = query.window(view)?;
            let points = waves.iter().map(|w| w.time.len()).sum();
            std::hint::black_box(encode_window(waves));
            Ok(points)
        })
    };
    let start = Instant::now();
    let wave = mixed.window(view)?;
    let diff_ms = elapsed(start);
    let [a, b, diff]: &[Wave; 3] = wave.as_slice().try_into()?;
    ensure!(
        !a.time.is_empty() && !b.time.is_empty() && diff.count == meta[1].records,
        "missing replay rows"
    );
    let overlap = mixed.cursor([0.100001, 0.200001])?;
    ensure!(
        overlap.iter().flatten().all(|v| v.is_finite()),
        "missing cursor samples"
    );
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "archive_bytes": std::fs::metadata(path)?.len(), "events": meta[0].records, "modes": meta[0].modes,
            "pevt_open_ms": pevt_ms, "pevt_overview": bench(&pevt_q, view)?, "pevt_deep": bench(&pevt_q, deep)?,
            "csv_bytes": meta[1].paths.iter().map(|p| std::fs::metadata(p).map(|m| m.len())).collect::<io::Result<Vec<_>>>()?,
            "csv_samples": meta[1].records, "csv_load_ms": csv_ms, "csv_overview": bench(&csv_q, view)?,
            "mixed_and_difference_ms": diff_ms, "difference_detail": bench(&mixed, deep)?,
            "difference_rows": diff.count, "difference_rms": diff.rms, "difference_max_abs": diff.max_abs,
            "cursor": overlap,
        }))?
    );
    Ok(())
}
