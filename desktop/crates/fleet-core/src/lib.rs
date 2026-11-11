//! The fleet contract Fleet Desktop reads, with no UI types: `fleet.snapshot`
//! (docs/snapshot-format.md), the `events` stream, the verb runner, and the
//! theme presets. The snapshot rules mirror `ui/internal/snapshot` (Go), and
//! both parse `tests/fixtures/snapshot/`, so the readers cannot drift.

use std::collections::HashMap;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

pub const WAIT: &str = "wait";
pub const WORKING: &str = "working";
pub const DONE: &str = "done";
pub const IDLE: &str = "idle";

#[derive(Debug, Clone, PartialEq)]
pub struct Client {
    pub name: String,
    pub session: String,
    pub window: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Space {
    pub session: String,
    pub rollup: String,
    pub branch: String,
}

/// One `A` record. Optional fields are "" where the writer put the `-` sentinel.
#[derive(Debug, Clone, PartialEq)]
pub struct Agent {
    pub session: String,
    pub window_id: String,
    pub window_index: String,
    pub window_name: String,
    pub pane: String,
    pub label: String,
    pub state: String,
    pub pane_index: String,
    pub age: Option<u64>,
    pub intent: String,
    pub isolation: String,
    pub diffstat: String,
    pub race: String,
    pub question: String,
    pub index: usize,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Snapshot {
    pub epoch: i64,
    pub interval: i64,
    pub clients: Vec<Client>,
    pub spaces: Vec<Space>,
    pub agents: Vec<Agent>,
}

/// Split on `|`, pad with `-` to `n`, drop fields a newer writer appended.
fn fields(body: &str, n: usize) -> Vec<&str> {
    let mut f: Vec<&str> = body.split('|').collect();
    f.resize(n.max(f.len()), "-");
    f.truncate(n);
    f
}

fn blank(v: &str) -> String {
    if v == "-" { String::new() } else { v.into() }
}

impl Snapshot {
    /// Unknown record types and blank lines are skipped; a malformed `T` is an
    /// error, because every staleness decision hangs off it.
    pub fn parse(text: &str) -> Result<Snapshot, String> {
        let mut s = Snapshot {
            interval: 1,
            ..Default::default()
        };
        for line in text.lines() {
            let Some(body) = line
                .get(2..)
                .filter(|_| line.as_bytes().get(1) == Some(&b' '))
            else {
                continue;
            };
            match &line[..1] {
                "T" => {
                    let mut p = body.split_whitespace();
                    s.epoch = p
                        .next()
                        .and_then(|e| e.parse().ok())
                        .ok_or_else(|| format!("snapshot: malformed T record {line:?}"))?;
                    if let Some(iv) = p.next().and_then(|i| i.parse().ok()).filter(|&i| i > 0) {
                        s.interval = iv;
                    }
                }
                "C" => {
                    let f = fields(body, 3);
                    s.clients.push(Client {
                        name: f[0].into(),
                        session: f[1].into(),
                        window: f[2].into(),
                    });
                }
                "S" => {
                    let f = fields(body, 3);
                    s.spaces.push(Space {
                        session: f[0].into(),
                        rollup: f[1].into(),
                        branch: f[2].into(),
                    });
                }
                "A" => {
                    let f = fields(body, 14);
                    s.agents.push(Agent {
                        session: f[0].into(),
                        window_id: f[1].into(),
                        window_index: f[2].into(),
                        window_name: f[3].into(),
                        pane: f[4].into(),
                        label: f[5].into(),
                        state: f[6].into(),
                        pane_index: f[7].into(),
                        age: f[8].parse().ok(),
                        intent: blank(f[9]),
                        isolation: blank(f[10]),
                        diffstat: blank(f[11]),
                        race: blank(f[12]),
                        question: blank(f[13]),
                        index: s.agents.len(),
                    });
                }
                _ => {}
            }
        }
        Ok(s)
    }

    /// The daemon stopped writing: show a banner, refuse to act.
    pub fn stale(&self, now: i64) -> bool {
        now - self.epoch > self.interval * 3 + 7
    }

    pub fn per_window(&self) -> HashMap<&str, usize> {
        let mut n = HashMap::new();
        for a in &self.agents {
            *n.entry(a.window_id.as_str()).or_default() += 1;
        }
        n
    }
}

pub fn rank(state: &str) -> u8 {
    match state {
        WAIT => 0,
        WORKING => 1,
        DONE => 2,
        IDLE => 3,
        _ => 4,
    }
}

pub fn format_age(sec: u64) -> String {
    match sec {
        0..60 => format!("{sec}s"),
        60..3600 => format!("{}m", sec / 60),
        _ => format!("{}h", sec / 3600),
    }
}

pub const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// The rail's state glyph; shapes differ per state so they read without color.
pub fn glyph(state: &str, frame: usize) -> &'static str {
    match state {
        WAIT => "◆",
        WORKING => SPINNER[frame % SPINNER.len()],
        DONE => "✓",
        IDLE => "○",
        _ => "·",
    }
}

pub fn is_remote(id: &str) -> bool {
    id.contains('/')
}

impl Agent {
    fn suffix(&self, per: &HashMap<&str, usize>) -> String {
        if per.get(self.window_id.as_str()).copied().unwrap_or(0) > 1
            && !self.pane_index.is_empty()
            && self.pane_index != "-"
        {
            format!(".{}", self.pane_index)
        } else {
            String::new()
        }
    }

    /// Window name, `.<pane index>` in a window holding several agents.
    pub fn name(&self, per: &HashMap<&str, usize>) -> String {
        self.window_name.clone() + &self.suffix(per)
    }

    /// The intent when there is one, else `name`: the inbox's title.
    pub fn title(&self, per: &HashMap<&str, usize>) -> String {
        if self.intent.is_empty() {
            self.name(per)
        } else {
            self.intent.clone() + &self.suffix(per)
        }
    }

    /// The rail's second line: kind, then age and diffstat for wait/done, rung, race.
    pub fn subtitle(&self) -> String {
        let mut sub = self.label.clone();
        let attention = self.state == WAIT || self.state == DONE;
        if let (true, Some(age)) = (attention, self.age) {
            sub += &format!(" · {}", format_age(age));
        }
        if attention && !self.diffstat.is_empty() {
            sub += &format!(" · {}", self.diffstat);
        }
        if !self.isolation.is_empty() {
            sub += &format!(" · {}", self.isolation);
        }
        if !self.race.is_empty() {
            sub += &format!(" · ⑂{}", self.race);
        }
        sub
    }
}

/// Most urgent first: rank, then longest in state for `age_states`, then file order.
pub fn sort_attention(agents: &mut [&Agent], age_states: &[&str]) {
    agents.sort_by_key(|a| {
        let age = if age_states.contains(&a.state.as_str()) {
            a.age.unwrap_or(0)
        } else {
            0
        };
        (rank(&a.state), std::cmp::Reverse(age), a.index)
    });
}

pub enum Row<'a> {
    Space(&'a Space),
    /// An agent, and whether it is the last one under its workspace.
    Agent(&'a Agent, bool),
}

/// The rail's rows: each workspace, then its agents in snapshot order; agents
/// whose workspace has no `S` record trail the list rather than vanish.
pub fn rail(s: &Snapshot) -> Vec<Row<'_>> {
    fn group<'a>(rows: &mut Vec<Row<'a>>, agents: Vec<&'a Agent>) {
        let n = agents.len();
        for (i, a) in agents.into_iter().enumerate() {
            rows.push(Row::Agent(a, i + 1 == n));
        }
    }
    let mut rows = Vec::new();
    for sp in &s.spaces {
        rows.push(Row::Space(sp));
        group(
            &mut rows,
            s.agents
                .iter()
                .filter(|a| a.session == sp.session)
                .collect(),
        );
    }
    let orphans = s
        .agents
        .iter()
        .filter(|a| !s.spaces.iter().any(|sp| sp.session == a.session))
        .collect();
    group(&mut rows, orphans);
    rows
}

/// Agents in wait or done, waiting longest first: the inbox.
pub fn inbox(s: &Snapshot) -> Vec<&Agent> {
    let mut v: Vec<&Agent> = s
        .agents
        .iter()
        .filter(|a| a.state == WAIT || a.state == DONE)
        .collect();
    sort_attention(&mut v, &[WAIT, DONE]);
    v
}

/// `◆2 ⠿1 ✓3` for a workspace (or the fleet, when `session` is None).
pub fn summary(s: &Snapshot, session: Option<&str>) -> Vec<(&'static str, usize)> {
    [(WAIT, "◆"), (WORKING, "⠿"), (DONE, "✓")]
        .into_iter()
        .map(|(st, g)| {
            let n = s
                .agents
                .iter()
                .filter(|a| a.state == st && session.is_none_or(|x| a.session == x))
                .count();
            (g, n)
        })
        .filter(|&(_, n)| n > 0)
        .collect()
}

// ---------- verbs ----------

pub struct Verb {
    /// None when killed by the timeout or a signal: the outcome is unknown.
    pub code: Option<i32>,
    pub lines: Vec<String>,
}

impl Verb {
    /// The last line's `key=value` tokens.
    pub fn status(&self) -> HashMap<&str, &str> {
        self.lines
            .last()
            .map(|l| {
                l.split_whitespace()
                    .filter_map(|t| t.split_once('='))
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// Run `agent-fleet <args>`; past `timeout` it is killed and `code` is None.
pub fn run(af: &Path, args: &[&str], timeout: Duration) -> io::Result<Verb> {
    let mut child = Command::new(af)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut out = child.stdout.take().expect("piped");
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        let _ = tx.send(s);
    });
    let text = match rx.recv_timeout(timeout) {
        Ok(s) => s,
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(Verb {
                code: None,
                lines: Vec::new(),
            });
        }
    };
    let code = child.wait()?.code();
    Ok(Verb {
        code,
        lines: text.lines().map(String::from).collect(),
    })
}

/// `agent-fleet`: `$AGENT_FLEET_BIN`, else the first on `$PATH`.
pub fn locate() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("AGENT_FLEET_BIN") {
        return Some(p.into());
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join("agent-fleet"))
        .find(|p| p.is_file())
}

/// `agent-fleet capabilities` as a map (`events`, `discovery`, `send_receipts`, …).
pub fn capabilities(af: &Path) -> io::Result<HashMap<String, String>> {
    let v = run(af, &["capabilities"], Duration::from_secs(5))?;
    if v.code != Some(0) {
        return Err(io::Error::other("agent-fleet capabilities failed"));
    }
    Ok(v.lines
        .iter()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.into(), v.into()))
        .collect())
}

// ---------- events ----------

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub epoch: i64,
    pub pane: String,
    pub kind: String,
    pub fields: Vec<String>,
}

impl Event {
    pub fn parse(line: &str) -> Option<Event> {
        let mut w = line.split_whitespace();
        Some(Event {
            epoch: w.next()?.parse().ok()?,
            pane: w.next()?.into(),
            kind: w.next()?.into(),
            fields: w.map(String::from).collect(),
        })
    }
}

/// The events cursor loop. The first `poll` only takes the cursor, so history
/// is not replayed; an expired cursor (the log rotated on a cold boot)
/// restarts at the cursor it returns.
#[derive(Default)]
pub struct Events {
    cursor: Option<String>,
}

impl Events {
    pub fn poll(&mut self, af: &Path) -> io::Result<Vec<Event>> {
        let since;
        let mut args = vec!["events"];
        if let Some(c) = &self.cursor {
            since = c.clone();
            args.extend(["--since", &since]);
        }
        let v = run(af, &args, Duration::from_secs(5))?;
        let Some(cursor) = v.lines.last().and_then(|l| l.strip_prefix("cursor=")) else {
            return Err(io::Error::other("events: no cursor line"));
        };
        let first = self.cursor.is_none();
        self.cursor = Some(cursor.into());
        if first || v.code != Some(0) {
            return Ok(Vec::new());
        }
        Ok(v.lines.iter().filter_map(|l| Event::parse(l)).collect())
    }
}

// ---------- theme ----------

/// The fleet's nine palette slots, as `0xrrggbb` (`conf/themes/*.sh`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    pub bg: u32,
    pub surface: u32,
    pub hl: u32,
    pub fg: u32,
    pub muted: u32,
    pub accent: u32,
    pub wait: u32,
    pub working: u32,
    pub done: u32,
}

pub const DEFAULT_THEME: &str = "tokyo-night";

impl Theme {
    /// `$AGENT_FLEET_THEME`, else the persisted choice, else tokyo-night; a
    /// missing or broken preset falls back to tokyo-night, as `theme.sh` does.
    pub fn resolve(root: &Path) -> Option<Theme> {
        let name = std::env::var("AGENT_FLEET_THEME")
            .ok()
            .filter(|n| !n.is_empty())
            .or_else(|| {
                let cfg = std::env::var_os("XDG_CONFIG_HOME")
                    .map(PathBuf::from)
                    .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".config")))?;
                let s = std::fs::read_to_string(cfg.join("agent-fleet/theme")).ok()?;
                Some(s.lines().next()?.trim().to_string()).filter(|n| !n.is_empty())
            });
        let load = |n: &str| {
            Theme::parse(&std::fs::read_to_string(root.join(format!("conf/themes/{n}.sh"))).ok()?)
        };
        name.as_deref()
            .and_then(load)
            .or_else(|| load(DEFAULT_THEME))
    }

    pub fn parse(text: &str) -> Option<Theme> {
        let mut m = HashMap::new();
        for l in text.lines() {
            let Some((k, v)) = l
                .strip_prefix("AF_THEME_")
                .and_then(|r| r.split_once("=\"#"))
            else {
                continue;
            };
            if let Some(hex) = v.get(..6).and_then(|h| u32::from_str_radix(h, 16).ok()) {
                m.insert(k, hex);
            }
        }
        let g = |k: &str| m.get(k).copied();
        Some(Theme {
            bg: g("BG")?,
            surface: g("SURFACE")?,
            hl: g("HL")?,
            fg: g("FG")?,
            muted: g("MUTED")?,
            accent: g("ACCENT")?,
            wait: g("WAIT")?,
            working: g("WORKING")?,
            done: g("DONE")?,
        })
    }

    pub fn state(&self, state: &str) -> u32 {
        match state {
            WAIT => self.wait,
            WORKING => self.working,
            DONE => self.done,
            _ => self.muted,
        }
    }
}
