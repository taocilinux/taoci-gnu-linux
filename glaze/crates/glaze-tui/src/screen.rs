//! Keys, mouse and drawing.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use glaze_common::config_check::load_checked;
use glaze_common::paths;
use rustix::event::{poll, PollFd, PollFlags, Timespec};
use rustix::termios::{self, OptionalActions, Termios};
use toml_edit::DocumentMut;

use crate::knobs::{Range, KNOBS};

const BAR: usize = 24;
/// Column where the bars start, from 0.
const BAR_AT: usize = 22;
/// The first row with a knob, from 0. Each takes one.
const FIRST: usize = 2;

const HINT: &str = "up/down choose   left/right change   r reset   q quit";

/// Puts the terminal back, however this ends.
struct Raw(Termios);

impl Raw {
    fn new() -> Result<Raw, String> {
        let input = rustix::stdio::stdin();
        let was = termios::tcgetattr(input).map_err(|_| "needs a terminal".to_string())?;
        let mut raw = was.clone();
        raw.make_raw();
        termios::tcsetattr(input, OptionalActions::Now, &raw).map_err(|e| e.to_string())?;
        // Other screen, no cursor, mouse with drags in plain numbers.
        print!("\x1b[?1049h\x1b[?25l\x1b[?1002h\x1b[?1006h");
        Ok(Raw(was))
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        print!("\x1b[?1006l\x1b[?1002l\x1b[?25h\x1b[?1049l");
        let _ = std::io::stdout().flush();
        let _ = termios::tcsetattr(rustix::stdio::stdin(), OptionalActions::Now, &self.0);
    }
}

#[derive(Debug, PartialEq)]
enum Input {
    Up,
    Down,
    Less,
    More,
    Reset,
    Quit,
    /// Pressed or dragged at a column and row, from 0.
    At(usize, usize),
}

/// What was typed. Unknown sequences are skipped whole.
fn read(bytes: &[u8]) -> Vec<Input> {
    let mut out = Vec::new();
    let mut rest = bytes;
    while let Some((&first, after)) = rest.split_first() {
        rest = after;
        let found = match first {
            0x1b if matches!(rest.first(), Some(b'[' | b'O')) => {
                let end = rest[1..].iter().position(|b| (0x40..0x7f).contains(b));
                let Some(end) = end.map(|e| e + 1) else {
                    return out;
                };
                let (body, last) = (&rest[1..end], rest[end]);
                rest = &rest[end + 1..];
                match last {
                    b'A' => Some(Input::Up),
                    b'B' => Some(Input::Down),
                    b'C' => Some(Input::More),
                    b'D' => Some(Input::Less),
                    b'M' => mouse(body),
                    _ => None,
                }
            }
            0x1b | b'q' | 0x03 => Some(Input::Quit),
            b'k' => Some(Input::Up),
            b'j' | b'\t' => Some(Input::Down),
            b'h' | b'-' => Some(Input::Less),
            b'l' | b'+' | b'=' | b' ' | b'\r' => Some(Input::More),
            b'r' => Some(Input::Reset),
            _ => None,
        };
        out.extend(found);
    }
    out
}

/// `<button;column;row` of a press or drag with the left button.
fn mouse(body: &[u8]) -> Option<Input> {
    let text = std::str::from_utf8(body).ok()?.strip_prefix('<')?;
    let mut parts = text.split(';').map(|p| p.parse::<usize>().ok());
    let (button, x, y) = (parts.next()??, parts.next()??, parts.next()??);
    matches!(button, 0 | 32).then(|| Input::At(x.saturating_sub(1), y.saturating_sub(1)))
}

struct Panel {
    path: PathBuf,
    values: Vec<f64>,
    here: usize,
    note: String,
}

impl Panel {
    fn new(path: PathBuf) -> Panel {
        let mut me = Panel {
            path,
            values: Vec::new(),
            here: 0,
            note: String::new(),
        };
        me.load();
        me
    }

    /// `true` when something changed, here or in Glaze Settings.
    fn load(&mut self) -> bool {
        let config = load_checked(&self.path).config;
        let values: Vec<f64> = KNOBS.iter().map(|k| k.get(&config)).collect();
        let changed = values != self.values;
        self.values = values;
        changed
    }

    fn set(&mut self, i: usize, v: f64) {
        if self.values[i] == v {
            return;
        }
        match save(&self.path, |doc| KNOBS[i].write(doc, v)) {
            Ok(()) => {
                self.values[i] = v;
                self.note.clear();
            }
            Err(e) => self.note = format!("Not saved: {e}"),
        }
    }

    /// `false` to leave.
    fn take(&mut self, input: Input) -> bool {
        let i = self.here;
        let (knob, now) = (&KNOBS[i], self.values[i]);
        match input {
            Input::Quit => return false,
            Input::Up => self.here = i.saturating_sub(1),
            Input::Down => self.here = (i + 1).min(KNOBS.len() - 1),
            Input::Less => self.set(i, knob.step(now, false)),
            Input::More => self.set(i, knob.step(now, true)),
            Input::Reset => self.set(i, knob.default()),
            Input::At(x, y) => {
                let Some(i) = y.checked_sub(FIRST).filter(|i| *i < KNOBS.len()) else {
                    return true;
                };
                self.here = i;
                let Some(x) = x.checked_sub(BAR_AT).filter(|x| *x < BAR) else {
                    return true;
                };
                let v = match KNOBS[i].range {
                    Range::Switch => 1.0 - self.values[i],
                    Range::Steps(steps) => {
                        let share = x as f64 / (BAR - 1) as f64;
                        steps[(share * (steps.len() - 1) as f64).round() as usize]
                    }
                };
                self.set(i, v);
            }
        }
        true
    }

    fn draw(&self, width: usize) -> String {
        let mut rows = vec!["\x1b[1mGlaze experiments\x1b[0m".to_string(), String::new()];
        for (i, (knob, v)) in KNOBS.iter().zip(&self.values).enumerate() {
            let on = i == self.here;
            let bar = match knob.range {
                Range::Switch => " ".repeat(BAR),
                Range::Steps(_) => {
                    let full = (knob.share(*v) * (BAR - 1) as f64).round() as usize;
                    let (a, b) = ("━".repeat(full), "─".repeat(BAR - 1 - full));
                    format!("\x1b[36m{a}●\x1b[0;2m{b}\x1b[0m")
                }
            };
            let (mark, look) = if on { (">", "\x1b[1m") } else { (" ", "") };
            let name = format!("{mark} {:<w$}", knob.name, w = BAR_AT - 2);
            rows.push(format!(
                "{look}{name}\x1b[0m{bar}  {look}{}\x1b[0m",
                knob.say(*v)
            ));
        }
        rows.push(String::new());
        let line = |text: &str| text.chars().take(width).collect::<String>();
        rows.push(line(KNOBS[self.here].help));
        rows.push(String::new());
        rows.push(format!("\x1b[2m{}\x1b[0m", line(HINT)));
        rows.push(line(&self.note));
        format!("\x1b[H{}\x1b[K\x1b[J", rows.join("\x1b[K\r\n"))
    }
}

/// Change config.toml through a file beside it, so nobody reads half of it.
fn save(
    path: &Path,
    change: impl FnOnce(&mut DocumentMut) -> Result<(), String>,
) -> Result<(), String> {
    let old = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.to_string()),
    };
    // One with mistakes in it is left for its owner to mend.
    let mut doc: DocumentMut = old.parse().map_err(|_| "config.toml has a mistake in it")?;
    change(&mut doc)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let part = path.with_extension("toml.glaze-tui");
    std::fs::write(&part, doc.to_string())
        .and_then(|()| std::fs::rename(&part, path))
        .map_err(|e| e.to_string())
}

pub fn run() -> Result<(), String> {
    let mut panel = Panel::new(paths::config_file());
    let _raw = Raw::new()?;
    let input = rustix::stdio::stdin();
    let (mut size, mut dirty) = (0, true);
    loop {
        let width = termios::tcgetwinsize(rustix::stdio::stdout())
            .map_or(80, |s| usize::from(s.ws_col))
            .max(1);
        if dirty || width != size {
            size = width;
            print!("{}", panel.draw(width));
            std::io::stdout().flush().map_err(|e| e.to_string())?;
        }
        let mut wait = [PollFd::new(&input, PollFlags::IN)];
        let half = Timespec {
            tv_sec: 0,
            tv_nsec: 500_000_000,
        };
        match poll(&mut wait, Some(&half)) {
            Ok(0) => {
                dirty = panel.load();
                continue;
            }
            Ok(_) => {}
            Err(rustix::io::Errno::INTR) => continue,
            Err(e) => return Err(e.to_string()),
        }
        let mut bytes = [0; 256];
        let n = std::io::stdin()
            .read(&mut bytes)
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(());
        }
        for input in read(&bytes[..n]) {
            if !panel.take(input) {
                return Ok(());
            }
        }
        dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel(name: &str) -> Panel {
        let dir = std::env::temp_dir().join(format!("glaze-tui-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Panel::new(dir.join("config.toml"))
    }

    #[test]
    fn keys_and_clicks_are_understood() {
        assert_eq!(
            read(b"\x1b[A\x1b[Cq"),
            [Input::Up, Input::More, Input::Quit]
        );
        assert_eq!(read(b"\x1b[<0;23;3M"), [Input::At(22, 2)]);
        // Let go, the wheel, and a key that means nothing here.
        assert_eq!(read(b"\x1b[<0;23;3m\x1b[<64;1;1M\x1b[5~"), []);
        assert_eq!(read(b"\x1b"), [Input::Quit]);
    }

    #[test]
    fn a_change_is_saved_and_can_be_undone() {
        let mut p = panel("save");
        assert!(p.take(Input::Less));
        assert_eq!(load_checked(&p.path).config.motion.speed, 0.9);
        p.take(Input::Reset);
        assert_eq!(load_checked(&p.path).config.motion.speed, 1.0);
        // The left end of the bar is the slowest.
        p.take(Input::At(BAR_AT, FIRST));
        assert_eq!(load_checked(&p.path).config.motion.speed, 0.25);
        assert!(!p.take(Input::Quit));
    }

    #[test]
    fn a_broken_file_is_not_overwritten() {
        let mut p = panel("broken");
        std::fs::write(&p.path, "[motion\nspeed = 2").unwrap();
        p.take(Input::Less);
        assert!(p.note.starts_with("Not saved"));
        assert_eq!(
            std::fs::read_to_string(&p.path).unwrap(),
            "[motion\nspeed = 2"
        );
    }
}
