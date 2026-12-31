//! What can be changed here. A new one needs a line in `KNOBS` and nothing else.

use glaze_common::config::GlazeConfig;
use toml_edit::{value, DocumentMut, Item, Table};

pub enum Range {
    /// Steps that feel alike all the way, from the slowest to the fastest.
    Steps(&'static [f64]),
    Switch,
}

pub struct Knob {
    pub name: &'static str,
    /// What it does, in one line.
    pub help: &'static str,
    /// Table and key in config.toml.
    pub key: (&'static str, &'static str),
    pub range: Range,
    pub unit: &'static str,
    get: fn(&GlazeConfig) -> f64,
}

const TENTHS: &[f64] = &[0.0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0];

pub const KNOBS: &[Knob] = &[
    Knob {
        name: "Animation speed",
        help: "0.25 shows every frame of an animation, 1 is normal.",
        key: ("motion", "speed"),
        range: Range::Steps(&[
            0.25, 0.35, 0.5, 0.65, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 2.0, 3.0, 4.0,
        ]),
        unit: "x",
        get: |c| c.motion.speed,
    },
    Knob {
        name: "Bounce",
        help: "How far windows and panels swing past their place.",
        key: ("motion", "bounce"),
        range: Range::Steps(TENTHS),
        unit: "",
        get: |c| c.motion.bounce,
    },
    Knob {
        name: "Log frame times",
        help: "Writes how long each animation frame took to the shell's log.",
        key: ("motion", "log_frame_times"),
        range: Range::Switch,
        unit: "",
        get: |c| f64::from(u8::from(c.motion.log_frame_times)),
    },
];

impl Knob {
    pub fn get(&self, c: &GlazeConfig) -> f64 {
        (self.get)(c)
    }

    pub fn default(&self) -> f64 {
        self.get(&GlazeConfig::default())
    }

    /// The next value up or down from `now`, which may lie between two steps.
    pub fn step(&self, now: f64, up: bool) -> f64 {
        let Range::Steps(steps) = self.range else {
            return f64::from(u8::from(up));
        };
        let next = if up {
            steps.iter().find(|s| **s > now + 1e-6)
        } else {
            steps.iter().rev().find(|s| **s < now - 1e-6)
        };
        next.copied().unwrap_or(now)
    }

    /// How far along its range `v` is, 0 to 1.
    pub fn share(&self, v: f64) -> f64 {
        let Range::Steps(steps) = self.range else {
            return v;
        };
        let last = (steps.len() - 1).max(1) as f64;
        let above = steps
            .iter()
            .position(|s| *s >= v)
            .unwrap_or(steps.len() - 1);
        if above == 0 {
            return 0.0;
        }
        let (a, b) = (steps[above - 1], steps[above]);
        ((above - 1) as f64 + ((v - a) / (b - a)).clamp(0.0, 1.0)) / last
    }

    pub fn say(&self, v: f64) -> String {
        match self.range {
            Range::Switch if v > 0.5 => "on".into(),
            Range::Switch => "off".into(),
            Range::Steps(_) => {
                let text = format!("{v:.2}");
                let text = text.trim_end_matches('0').trim_end_matches('.');
                format!("{text}{}", self.unit)
            }
        }
    }

    /// Put it into `doc`, and leave everything else there as it is.
    pub fn write(&self, doc: &mut DocumentMut, v: f64) -> Result<(), String> {
        let (table, key) = self.key;
        let table = doc
            .entry(table)
            .or_insert_with(|| Item::Table(Table::new()))
            .as_table_like_mut()
            .ok_or_else(|| format!("{table} in config.toml is not a table"))?;
        let mut new = match self.range {
            Range::Switch => value(v > 0.5),
            Range::Steps(_) => value(v),
        };
        let old = table.get(key).and_then(Item::as_value);
        if let (Some(old), Some(new)) = (old, new.as_value_mut()) {
            *new.decor_mut() = old.decor().clone();
        }
        table.insert(key, new);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn speed() -> &'static Knob {
        &KNOBS[0]
    }

    #[test]
    fn every_knob_reads_back_what_it_wrote() {
        for k in KNOBS {
            for up in [false, true] {
                let v = k.step(k.default(), up);
                let mut doc = DocumentMut::new();
                k.write(&mut doc, v).unwrap();
                let c = GlazeConfig::from_toml_str(&doc.to_string()).unwrap();
                assert_eq!(k.get(&c), v, "{}", k.name);
            }
        }
    }

    #[test]
    fn steps_stop_at_the_ends_and_pick_up_odd_values() {
        assert_eq!(speed().step(1.0, true), 1.1);
        assert_eq!(speed().step(1.05, false), 1.0);
        assert_eq!(speed().step(4.0, true), 4.0);
        assert_eq!(speed().step(0.25, false), 0.25);
        assert_eq!((speed().share(0.25), speed().share(4.0)), (0.0, 1.0));
    }

    #[test]
    fn the_rest_of_the_file_stays() {
        let mut doc: DocumentMut = "# mine\n[motion]\nspeed = 2.0 # fast\nbounce = 0.5\n"
            .parse()
            .unwrap();
        speed().write(&mut doc, 0.5).unwrap();
        let want = "# mine\n[motion]\nspeed = 0.5 # fast\nbounce = 0.5\n";
        assert_eq!(doc.to_string(), want);
    }

    #[test]
    fn values_read_well() {
        assert_eq!(speed().say(1.0), "1x");
        assert_eq!(speed().say(0.25), "0.25x");
        assert_eq!(KNOBS[2].say(1.0), "on");
    }
}
