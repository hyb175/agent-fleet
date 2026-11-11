//! Fleet Desktop: a native window over a running fleet, read-only for now.
//!
//!   fleet-desktop              the fleet: rail, the selected agent's terminal, inbox
//!   fleet-desktop target …     a grid of terminal tiles, each target a pane (%12),
//!                              window or session
//!
//! FLEET_DESKTOP_SNAPSHOT=<file> reads that snapshot instead of the live one
//! (and shows no toasts). FLEET_DESKTOP_STATS=<secs> prints frame timing after
//! <secs> and quits (grid).

mod fleet;
mod session;
mod stats;
mod tile;

use gpui_kit::*;
use stats::Stats;
use std::cell::RefCell;
use std::process::Command;
use std::rc::Rc;
use std::time::Duration;
use tile::TileView;

fn main() {
    let targets: Vec<Option<String>> = std::env::args().skip(1).map(Some).collect();
    if targets.is_empty() {
        return fleet_window();
    }
    let socket = std::env::var("AGENT_FLEET_SOCKET").unwrap_or_else(|_| "agent-fleet".into());
    let fail = |e: String| -> ! {
        eprintln!("fleet-desktop: {e}");
        std::process::exit(1)
    };

    // Group panes by session, keeping the targets' order for the grid.
    let mut sessions: Vec<(String, Vec<(String, String)>)> = Vec::new();
    let mut order = Vec::new();
    for t in &targets {
        let (s, p, w) = resolve(&socket, t.as_deref()).unwrap_or_else(|e| fail(e));
        let i = sessions
            .iter()
            .position(|(n, _)| *n == s)
            .unwrap_or_else(|| {
                sessions.push((s.clone(), Vec::new()));
                sessions.len() - 1
            });
        order.push((i, sessions[i].1.len()));
        sessions[i].1.push((p, w));
    }
    let (clients, feeds): (Vec<session::Session>, Vec<Vec<session::Feed>>) = sessions
        .iter()
        .map(|(s, panes)| {
            session::attach(&socket, s, panes)
                .unwrap_or_else(|e| fail(format!("cannot attach to {s} on -L {socket}: {e}")))
        })
        .unzip();
    let mut feeds: Vec<Vec<Option<session::Feed>>> = feeds
        .into_iter()
        .map(|v| v.into_iter().map(Some).collect())
        .collect();
    let feeds: Vec<session::Feed> = order
        .iter()
        .map(|&(s, k)| feeds[s][k].take().expect("each pane once"))
        .collect();
    let title = format!(
        "Fleet — {}",
        sessions
            .iter()
            .map(|(s, _)| s.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    let stats_secs: Option<f64> = std::env::var("FLEET_DESKTOP_STATS")
        .ok()
        .and_then(|s| s.parse().ok());

    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some(title.into()),
                ..Default::default()
            }),
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1400.), px(900.)),
                cx,
            ))),
            ..Default::default()
        };
        let stats = stats_secs.map(|_| Rc::new(RefCell::new(Stats::default())));
        gpui_kit::open_window(options, cx, |_, cx| {
            let tiles = feeds
                .into_iter()
                .map(|(pane, dirty)| cx.new(|cx| TileView::new(pane, dirty, stats.clone(), cx)))
                .collect();
            cx.new(|_| Grid {
                tiles,
                stats: stats.clone(),
                _clients: clients,
            })
        })
        .expect("open window");
        if let (Some(secs), Some(stats)) = (stats_secs, stats) {
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(Duration::from_secs_f64(secs))
                    .await;
                println!("{}", stats.borrow_mut().report());
                cx.update(|cx| cx.quit());
            })
            .detach();
        }
        cx.activate(true);
    });
}

/// The fleet window over the live fleet, found through `agent-fleet capabilities`.
fn fleet_window() {
    let af = fleet_core::locate();
    let caps = af
        .as_deref()
        .and_then(|a| fleet_core::capabilities(a).ok())
        .unwrap_or_default();
    let fixture = std::env::var_os("FLEET_DESKTOP_SNAPSHOT").map(std::path::PathBuf::from);
    let Some(snapshot) = fixture
        .clone()
        .or_else(|| caps.get("discovery").map(Into::into))
    else {
        eprintln!(
            "fleet-desktop: no agent-fleet on PATH (or AGENT_FLEET_BIN), and no FLEET_DESKTOP_SNAPSHOT"
        );
        std::process::exit(1)
    };
    let theme = af
        .as_deref()
        .and_then(|a| std::fs::canonicalize(a).ok())
        .and_then(|a| Some(a.parent()?.parent()?.to_path_buf()))
        .and_then(|root| fleet_core::Theme::resolve(&root))
        .or_else(|| {
            fleet_core::Theme::parse(include_str!("../../../../conf/themes/tokyo-night.sh"))
        })
        .expect("the default theme parses");
    let cfg = fleet::Config {
        events: caps
            .get("events")
            .filter(|_| fixture.is_none())
            .map(Into::into),
        // `capabilities` already honours AGENT_FLEET_SOCKET.
        socket: caps
            .get("socket")
            .cloned()
            .or_else(|| std::env::var("AGENT_FLEET_SOCKET").ok())
            .unwrap_or_else(|| "agent-fleet".into()),
        cache_dir: caps.get("cache_dir").map(Into::into),
        af,
        snapshot,
        theme,
    };
    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some("Fleet".into()),
                ..Default::default()
            }),
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1500.), px(900.)),
                cx,
            ))),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            let f = cx.new(|cx| fleet::Fleet::new(cfg, cx));
            window.focus(&f.read(cx).focus(), cx);
            f
        })
        .expect("open window");
        cx.activate(true);
    });
}

/// `(session, %pane, @window)` of a tmux target on the fleet socket.
fn resolve(socket: &str, target: Option<&str>) -> Result<(String, String, String), String> {
    let mut cmd = Command::new("tmux");
    cmd.args(["-L", socket, "display-message", "-p"])
        .env_remove("TMUX");
    if let Some(t) = target {
        cmd.args(["-t", t]);
    }
    let out = cmd
        .arg("#{session_name}\t#{pane_id}\t#{window_id}")
        .output()
        .map_err(|e| format!("tmux: {e}"))?;
    let line = String::from_utf8_lossy(&out.stdout).trim().to_string();
    match line.split('\t').collect::<Vec<_>>()[..] {
        [s, p, w] if !s.is_empty() => Ok((s.into(), p.into(), w.into())),
        _ => Err(format!(
            "no pane for {} on -L {socket}: {}",
            target.unwrap_or("the current pane"),
            String::from_utf8_lossy(&out.stderr).trim()
        )),
    }
}

/// The tiles in a near-square grid.
struct Grid {
    tiles: Vec<Entity<TileView>>,
    stats: Option<Rc<RefCell<Stats>>>,
    _clients: Vec<session::Session>,
}

impl Render for Grid {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if let Some(s) = &self.stats {
            s.borrow_mut().frame();
        }
        let cols = (self.tiles.len() as f32).sqrt().ceil().max(1.) as usize;
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_px()
            .bg(rgb(0x000000))
            .children(self.tiles.chunks(cols).map(|row| {
                div()
                    .flex()
                    .flex_1()
                    .gap_px()
                    // Cached: a tile that did not change reuses its last frame.
                    .children(row.iter().map(|t| {
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .child(t.clone().cached(StyleRefinement::default().size_full()))
                    }))
            }))
    }
}
