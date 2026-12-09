mod csv_data;
mod envelope;
mod expm;
mod pevt;
mod registry;
mod time;

pub use pevt::{DigitalRecord, DigitalValue, Pevt};
pub use registry::*;
pub use time::T128;

use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SignalKind {
    Analog,
    Event,
    Bool,
    Real,
    Time,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Signal {
    pub id: String,
    pub name: String,
    pub original: String,
    pub unit: String,
    pub kind: SignalKind,
}

#[derive(Clone, Copy, Deserialize)]
pub struct Viewport {
    pub start: f64,
    pub end: f64,
    pub width: usize,
}

impl Viewport {
    pub fn validate(self) -> Result<()> {
        ensure!(
            self.start.is_finite()
                && self.end.is_finite()
                && self.start < self.end
                && (self.end - self.start).is_finite()
                && (1..=8192).contains(&self.width),
            "invalid viewport"
        );
        Ok(())
    }
}

pub(crate) const MAX_MARKERS: usize = 100;

#[derive(Debug, PartialEq)]
pub struct Markers {
    pub time: Vec<f64>,
    pub value: Vec<f64>,
}

impl Markers {
    pub(crate) fn fits(count: usize) -> bool {
        (1..=MAX_MARKERS).contains(&count)
    }
}

#[derive(Default)]
pub struct Wave {
    pub time: Vec<f64>,
    pub value: Vec<f64>,
    pub count: usize,
    pub rms: Option<f64>,
    pub max_abs: Option<f64>,
    pub markers: Option<Markers>,
}

impl Wave {
    pub(crate) fn push(&mut self, x: f64, y: f64) {
        self.time.push(x);
        self.value.push(y);
    }
}
