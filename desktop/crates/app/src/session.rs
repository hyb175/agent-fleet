//! One control-mode client per tmux session, feeding the `Term` of every tile
//! that shows one of its panes.

use fleet_tmux::{Client, Event};
use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use term::{PaneState, SEED_FORMAT, Tile};

pub struct Pane {
    pub tile: Tile,
    pub id: String,
    pub window: String,
    /// The pane's and its window's size at the last seed: `(cols, rows, win_w, win_h)`.
    pub size: Option<(usize, usize, usize, usize)>,
    /// The first `seq` of an in-flight seed; output is dropped until it lands,
    /// because everything before the capture's reply is already in the capture.
    pending: Option<u64>,
    state: Option<PaneState>,
}

/// A tile's screen and the signal that it changed (at most one queued).
pub type Feed = (Arc<Mutex<Pane>>, async_channel::Receiver<()>);

/// The control client; dropping it detaches, which ends the reader thread.
pub struct Session(Arc<Mutex<Client>>);

impl Session {
    /// Each command on its own line, so one failing does not drop the others.
    pub fn send(&self, cmds: &[String]) {
        let mut c = self.0.lock().unwrap();
        for cmd in cmds {
            let _ = c.send(&[cmd]);
        }
    }
}

/// Attach to `session` and stream `panes` (`(%pane, @window)`), each seeded first.
pub fn attach(
    socket: &str,
    session: &str,
    panes: &[(String, String)],
) -> io::Result<(Session, Vec<Feed>)> {
    let (client, events) = Client::attach(socket, session)?;
    let strong = Arc::new(Mutex::new(client));
    let client = Arc::downgrade(&strong);
    let mut routes = HashMap::new();
    let mut feeds = Vec::new();
    for (id, window) in panes {
        let n: u32 = id[1..]
            .parse()
            .map_err(|_| io::Error::other(format!("bad pane id {id}")))?;
        let pane = Arc::new(Mutex::new(Pane {
            tile: Tile::new(80, 24),
            id: id.clone(),
            window: window.clone(),
            pending: None,
            state: None,
            size: None,
        }));
        reseed(&client, &mut pane.lock().unwrap());
        let (tx, rx) = async_channel::bounded(1);
        routes.insert(n, (pane.clone(), tx));
        feeds.push((pane, rx));
    }
    thread::spawn(move || {
        while let Ok(first) = events.recv() {
            let mut touched = Vec::new();
            for ev in std::iter::once(first).chain(events.try_iter()) {
                match ev {
                    Event::Output { pane, bytes } => {
                        if let Some((p, _)) = routes.get(&pane) {
                            let mut p = p.lock().unwrap();
                            if p.pending.is_none() {
                                p.tile.feed(&bytes);
                                touched.push(pane);
                            }
                        }
                    }
                    Event::Reply { seq, ok, lines } => {
                        for (n, (p, _)) in &routes {
                            let mut p = p.lock().unwrap();
                            let Some(first) = p.pending else { continue };
                            if seq == first {
                                p.state = lines
                                    .first()
                                    .filter(|_| ok)
                                    .and_then(|l| PaneState::parse(l));
                            } else if seq == first + 1 {
                                if let (true, Some(st)) = (ok, p.state.take()) {
                                    p.size = Some((st.cols, st.rows, st.window.0, st.window.1));
                                    p.tile.seed(&st, &lines);
                                }
                                p.pending = None;
                                touched.push(*n);
                            }
                        }
                    }
                    Event::Notification(line) => {
                        // `%layout-change @W …`: a pane in W may have a new size.
                        let mut words = line.split(|&b| b == b' ');
                        if words.next() == Some(b"%layout-change") {
                            let w = words.next().unwrap_or_default();
                            for (p, _) in routes.values() {
                                let mut p = p.lock().unwrap();
                                if p.window.as_bytes() == w {
                                    reseed(&client, &mut p);
                                }
                            }
                        }
                    }
                    Event::Exit(reason) => {
                        for (n, (p, _)) in &routes {
                            p.lock().unwrap().tile.feed(
                                format!(
                                    "\r\n[tmux client exited{}]",
                                    reason
                                        .as_ref()
                                        .map(|r| format!(": {r}"))
                                        .unwrap_or_default()
                                )
                                .as_bytes(),
                            );
                            touched.push(*n);
                        }
                        ping(&routes, &touched);
                        return;
                    }
                }
            }
            ping(&routes, &touched);
        }
    });
    Ok((Session(strong), feeds))
}

fn reseed(client: &Weak<Mutex<Client>>, p: &mut Pane) {
    let Some(client) = client.upgrade() else {
        return;
    };
    let id = &p.id;
    p.pending = client
        .lock()
        .unwrap()
        .send(&[
            &format!("display-message -p -t {id} '{SEED_FORMAT}'"),
            &format!("capture-pane -p -e -t {id}"),
        ])
        .ok();
}

fn ping(routes: &HashMap<u32, (Arc<Mutex<Pane>>, async_channel::Sender<()>)>, touched: &[u32]) {
    for n in touched {
        if let Some((_, tx)) = routes.get(n) {
            let _ = tx.try_send(());
        }
    }
}
