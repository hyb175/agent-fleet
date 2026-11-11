//! The fleet window, read-only: the rail, one terminal tile for the selected
//! agent, the inbox, toasts from the events stream, and the stale banner.

use crate::session::{self, Session};
use crate::tile::TileView;
use fleet_core::{self as core, Events, Row, Snapshot, Theme};
use gpui_kit::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub struct Config {
    pub af: Option<PathBuf>,
    pub snapshot: PathBuf,
    /// The `events` log to watch; None runs without toasts.
    pub events: Option<PathBuf>,
    pub socket: String,
    pub theme: Theme,
}

pub struct Fleet {
    cfg: Config,
    snap: Result<Snapshot, String>,
    now: i64,
    frame: usize,
    selected: Option<String>,
    /// One control client per workspace with a tile, and the panes it feeds.
    attached: HashMap<String, (Session, Vec<String>)>,
    tiles: HashMap<String, Entity<TileView>>,
    tile_err: Option<String>,
    toasts: Vec<(Instant, String)>,
}

const TOAST_FOR: Duration = Duration::from_secs(6);

fn epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn mtime(p: &PathBuf) -> Option<(SystemTime, u64)> {
    std::fs::metadata(p)
        .ok()
        .map(|m| (m.modified().unwrap_or(UNIX_EPOCH), m.len()))
}

impl Fleet {
    pub fn new(cfg: Config, cx: &mut Context<Self>) -> Self {
        // Snapshot and clock: an mtime check every 100 ms, which also steps
        // the spinner. ponytail: polled stat, a file watch if this ever shows up in a profile.
        let path = cfg.snapshot.clone();
        cx.spawn(async move |this, cx| {
            let mut seen = None;
            loop {
                let m = mtime(&path);
                let fresh = (m != seen).then(|| {
                    seen = m;
                    std::fs::read_to_string(&path)
                        .map_err(|e| format!("{}: {e}", path.display()))
                        .and_then(|t| Snapshot::parse(&t))
                });
                let ok = this.update(cx, |f, cx| {
                    let now = epoch();
                    let spinning = f
                        .snap
                        .as_ref()
                        .is_ok_and(|s| s.agents.iter().any(|a| a.state == core::WORKING));
                    let mut dirty = spinning || now != f.now;
                    f.frame += spinning as usize;
                    f.now = now;
                    f.toasts.retain(|(t, _)| t.elapsed() < TOAST_FOR);
                    if let Some(s) = fresh {
                        f.snap = s;
                        dirty = true;
                        if f.selected.is_none() {
                            let first = f.snap.as_ref().ok().and_then(|s| {
                                core::inbox(s)
                                    .first()
                                    .copied()
                                    .or(s.agents.first())
                                    .map(|a| a.pane.clone())
                            });
                            if let Some(p) = first {
                                f.select(p, cx);
                            }
                        }
                    }
                    if dirty {
                        cx.notify();
                    }
                });
                if ok.is_err() {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
            }
        })
        .detach();

        // Events: run `agent-fleet events --since` when the log changes, off
        // the UI thread (one call is ~30 ms of bash).
        if let (Some(af), Some(log)) = (cfg.af.clone(), cfg.events.clone()) {
            cx.spawn(async move |this, cx| {
                let mut events = Events::default();
                let mut seen = None;
                loop {
                    let m = mtime(&log);
                    if m != seen || seen.is_none() {
                        seen = m;
                        let af = af.clone();
                        let (e, got) = cx
                            .background_executor()
                            .spawn(async move {
                                let got = events.poll(&af);
                                (events, got)
                            })
                            .await;
                        events = e;
                        if let Ok(got) = got
                            && !got.is_empty()
                            && this.update(cx, |f, cx| f.toast(&got, cx)).is_err()
                        {
                            break;
                        }
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(200))
                        .await;
                }
            })
            .detach();
        }

        Fleet {
            cfg,
            snap: Err("reading the snapshot…".into()),
            now: epoch(),
            frame: 0,
            selected: None,
            attached: HashMap::new(),
            tiles: HashMap::new(),
            tile_err: None,
            toasts: Vec::new(),
        }
    }

    fn toast(&mut self, events: &[core::Event], cx: &mut Context<Self>) {
        let Ok(s) = &self.snap else { return };
        let per = s.per_window();
        for e in events {
            let what = match (e.kind.as_str(), e.fields.first().map(String::as_str)) {
                ("question", _) | ("state", Some(core::WAIT)) => "needs you".to_string(),
                ("turn_end", _) => "finished its turn".to_string(),
                ("delivery", _) => format!("message {}", e.fields.get(1).map_or("?", |s| s)),
                _ => continue,
            };
            let who = s
                .agents
                .iter()
                .find(|a| a.pane == e.pane)
                .map_or(e.pane.clone(), |a| {
                    format!("{} · {}", a.session, a.name(&per))
                });
            self.toasts.push((Instant::now(), format!("{who}: {what}")));
        }
        // Keep the newest few: a resync after a cold boot can bring a burst.
        let n = self.toasts.len().saturating_sub(4);
        self.toasts.drain(..n);
        cx.notify();
    }

    /// Show `pane` in the tile, attaching its workspace if no client feeds it.
    fn select(&mut self, pane: String, cx: &mut Context<Self>) {
        self.selected = Some(pane.clone());
        self.tile_err = None;
        cx.notify();
        if self.tiles.contains_key(&pane) {
            return;
        }
        let Ok(s) = &self.snap else { return };
        let Some(a) = s.agents.iter().find(|a| a.pane == pane) else {
            return;
        };
        if core::is_remote(&a.pane) {
            self.tile_err = Some("a remote agent: open it over ssh".into());
            return;
        }
        // Every local agent of the workspace, so the others stay warm (5.5).
        let panes: Vec<(String, String)> = s
            .agents
            .iter()
            .filter(|b| b.session == a.session && !core::is_remote(&b.pane))
            .map(|b| (b.pane.clone(), b.window_id.clone()))
            .collect();
        let session = a.session.clone();
        if let Some((_, old)) = self.attached.remove(&session) {
            for p in old {
                self.tiles.remove(&p);
            }
        }
        match session::attach(&self.cfg.socket, &session, &panes) {
            Ok((client, feeds)) => {
                for ((id, _), (p, dirty)) in panes.iter().zip(feeds) {
                    self.tiles
                        .insert(id.clone(), cx.new(|cx| TileView::new(p, dirty, None, cx)));
                }
                self.attached
                    .insert(session, (client, panes.into_iter().map(|p| p.0).collect()));
            }
            Err(e) => self.tile_err = Some(format!("cannot attach to {session}: {e}")),
        }
    }
}

fn c(x: u32) -> Rgba {
    rgb(x)
}

impl Render for Fleet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.cfg.theme;
        let mut root = div()
            .size_full()
            .relative()
            .flex()
            .bg(c(t.bg))
            .text_color(c(t.fg))
            .font_family(crate::tile::family())
            .text_size(px(13.));
        let snap = match &self.snap {
            Ok(s) => s,
            Err(e) => return root.child(div().p_4().text_color(c(t.muted)).child(e.clone())),
        };
        let stale = snap.stale(self.now);
        let per = snap.per_window();
        let sel = self.selected.clone();
        let row = |id: SharedString,
                   on: bool,
                   guide: &str,
                   state: &str,
                   name: String,
                   sub: String,
                   pane: Option<String>,
                   cx: &mut Context<Self>| {
            let name_color = match state {
                core::WAIT => t.wait,
                core::DONE => t.done,
                core::WORKING => t.fg,
                _ => t.muted,
            };
            let mut d = div()
                .id(id)
                .px_2()
                .py(px(1.))
                .flex()
                .flex_col()
                .cursor_pointer();
            if on {
                d = d.bg(c(t.hl));
            }
            if let Some(p) = pane {
                d = d.on_click(cx.listener(move |f, _, _, cx| f.select(p.clone(), cx)));
            }
            let (g1, g2) = match guide {
                "" => ("", ""),
                "last" => ("└ ", "  "),
                _ => ("├ ", "│ "),
            };
            d.child(
                div()
                    .flex()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(div().text_color(c(t.muted)).child(g1.to_string()))
                    .child(
                        div()
                            .text_color(c(t.state(state)))
                            .child(core::glyph(state, self.frame).to_string()),
                    )
                    .child(
                        div()
                            .pl(px(8.))
                            .text_color(c(name_color))
                            .truncate()
                            .child(name),
                    ),
            )
            .child(
                div()
                    .flex()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_color(c(t.muted))
                    .child(g2.to_string())
                    .child(div().pl(px(16.)).truncate().child(sub)),
            )
        };

        // Rail.
        let counts = |s: Option<&str>| {
            core::summary(snap, s)
                .iter()
                .map(|(g, n)| format!("{g}{n}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        let mut rail = div()
            .id("rail")
            .w(px(300.))
            .flex_none()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .py_2()
            .child(
                div()
                    .px_2()
                    .pb_1()
                    .text_color(c(t.muted))
                    .child(format!("fleet  {}", counts(None))),
            );
        if stale {
            rail = rail.child(
                div()
                    .px_2()
                    .pb_1()
                    .text_color(c(t.wait))
                    .child("⚠ stale — daemon down?"),
            );
        }
        if snap.spaces.is_empty() {
            rail = rail.child(div().px_2().text_color(c(t.muted)).child("(no workspaces)"));
        }
        for (i, r) in core::rail(snap).into_iter().enumerate() {
            rail = rail.child(match r {
                Row::Space(sp) => {
                    let first = snap
                        .agents
                        .iter()
                        .find(|a| a.session == sp.session)
                        .map(|a| a.pane.clone());
                    let mut sub = sp.branch.clone();
                    let n = counts(Some(&sp.session));
                    if !n.is_empty() {
                        sub += &format!(" · {n}");
                    }
                    div().pt_2().child(row(
                        format!("r{i}").into(),
                        false,
                        "",
                        &sp.rollup,
                        sp.session.clone(),
                        sub,
                        first,
                        cx,
                    ))
                }
                Row::Agent(a, last) => div().child(row(
                    format!("r{i}").into(),
                    sel.as_deref() == Some(&a.pane),
                    if last { "last" } else { "mid" },
                    &a.state,
                    format!("{}:{}", a.window_index, a.name(&per)),
                    a.subtitle(),
                    Some(a.pane.clone()),
                    cx,
                )),
            });
        }
        if snap.agents.is_empty() {
            rail = rail.child(
                div()
                    .px_2()
                    .pt_2()
                    .text_color(c(t.muted))
                    .child("(no agents)"),
            );
        }

        // The tile and its header.
        let shown = sel
            .as_deref()
            .and_then(|p| snap.agents.iter().find(|a| a.pane == p));
        let header = match shown {
            Some(a) => div()
                .flex()
                .gap_2()
                .px_2()
                .py_1()
                .bg(c(t.surface))
                .whitespace_nowrap()
                .overflow_hidden()
                .child(
                    div()
                        .text_color(c(t.state(&a.state)))
                        .child(core::glyph(&a.state, self.frame).to_string()),
                )
                .child(format!(
                    "{} · {}:{}",
                    a.session,
                    a.window_index,
                    a.name(&per)
                ))
                .child(div().text_color(c(t.muted)).truncate().child(format!(
                    "{} · {}",
                    a.subtitle(),
                    a.intent
                ))),
            None => div()
                .px_2()
                .py_1()
                .bg(c(t.surface))
                .text_color(c(t.muted))
                .child("no agent selected"),
        };
        let body = match (&self.tile_err, sel.as_ref().and_then(|p| self.tiles.get(p))) {
            (Some(e), _) => div().p_4().text_color(c(t.muted)).child(e.clone()),
            (None, Some(tile)) => div()
                .flex_1()
                .overflow_hidden()
                .child(tile.clone().cached(StyleRefinement::default().size_full())),
            (None, None) => div().flex_1(),
        };
        let center = div()
            .flex_1()
            .flex()
            .flex_col()
            .overflow_hidden()
            .border_x_1()
            .border_color(c(t.surface))
            .child(header)
            .child(body);

        // Inbox.
        let items = core::inbox(snap);
        let mut inbox = div()
            .id("inbox")
            .w(px(340.))
            .flex_none()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .py_2()
            .child(
                div()
                    .px_2()
                    .pb_1()
                    .text_color(c(t.muted))
                    .child(format!("inbox  {}", items.len())),
            );
        for (i, a) in items.iter().enumerate() {
            let title = if a.state == core::WAIT && !a.question.is_empty() {
                a.question.clone()
            } else {
                a.title(&per)
            };
            let age = a.age.map(core::format_age).unwrap_or_default();
            inbox = inbox.child(row(
                format!("i{i}").into(),
                sel.as_deref() == Some(&a.pane),
                "",
                &a.state,
                title,
                format!(
                    "{} · {}:{} · {age}",
                    a.session,
                    a.window_index,
                    a.name(&per)
                ),
                Some(a.pane.clone()),
                cx,
            ));
        }
        if items.is_empty() {
            inbox = inbox.child(
                div()
                    .px_2()
                    .text_color(c(t.muted))
                    .child("nothing needs you"),
            );
        }

        let toasts = div()
            .absolute()
            .top(px(36.))
            .right(px(352.))
            .flex()
            .flex_col()
            .gap_1()
            .children(self.toasts.iter().map(|(_, m)| {
                div()
                    .px_3()
                    .py_2()
                    .bg(c(t.surface))
                    .border_1()
                    .border_color(c(t.accent))
                    .rounded_md()
                    .child(m.clone())
            }));
        root = root.child(rail).child(center).child(inbox).child(toasts);
        root
    }
}
