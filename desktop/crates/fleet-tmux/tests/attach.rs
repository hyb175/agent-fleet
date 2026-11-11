//! Against a real tmux on a throwaway socket: attach, stream a pane's output,
//! get a command's reply.

use fleet_tmux::{Client, Event};
use std::process::Command;
use std::time::{Duration, Instant};

fn tmux(sock: &str, args: &[&str]) -> String {
    let out = Command::new("tmux")
        .args(["-L", sock, "-f", "/dev/null"])
        .args(args)
        .output()
        .expect("tmux runs");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

struct Server(String);
impl Drop for Server {
    fn drop(&mut self) {
        tmux(&self.0, &["kill-server"]);
    }
}

#[test]
fn streams_output_and_replies() {
    let srv = Server(format!("fleet-tmux-test-{}", std::process::id()));
    tmux(
        &srv.0,
        &[
            "new-session",
            "-d",
            "-s",
            "w",
            "-x",
            "80",
            "-y",
            "24",
            "cat",
        ],
    );
    let pane = tmux(
        &srv.0,
        &["display-message", "-p", "-t", "=w:", "#{pane_id}"],
    );
    let id: u32 = pane.trim_start_matches('%').parse().unwrap();

    let (mut c, rx) = Client::attach(&srv.0, "w").unwrap();
    let seq = c
        .send(&[
            "display-message -p 'first'",
            &format!("display-message -p -t {pane} '#{{pane_width}}x#{{pane_height}}'"),
        ])
        .unwrap();
    c.send(&[&format!("send-keys -t {pane} -l 'hello'")])
        .unwrap();

    let (mut size, mut echoed) = (None, Vec::new());
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline && (size.is_none() || !echoed.windows(5).any(|w| w == b"hello"))
    {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(Event::Reply {
                seq: s,
                ok: true,
                lines,
            }) if s == seq + 1 => size = Some(lines),
            Ok(Event::Output { pane: p, bytes }) if p == id => echoed.extend(bytes),
            Ok(Event::Exit(r)) => panic!("control client exited: {r:?}"),
            _ => {}
        }
    }
    assert_eq!(size, Some(vec![b"80x24".to_vec()]));
    assert!(
        echoed.windows(5).any(|w| w == b"hello"),
        "no echo in {:?}",
        String::from_utf8_lossy(&echoed)
    );
}

/// Wait for the reply to `seq`, returning its status and lines.
fn reply(rx: &std::sync::mpsc::Receiver<Event>, seq: u64) -> (bool, Vec<Vec<u8>>) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(Event::Reply { seq: s, ok, lines }) if s == seq => return (ok, lines),
            Ok(Event::Exit(r)) => panic!("control client exited: {r:?}"),
            _ => {}
        }
    }
    panic!("no reply to {seq}")
}

#[test]
fn keys_arrive_byte_exact_and_replies_stay_numbered_after_an_error() {
    let srv = Server(format!("fleet-tmux-keys-{}", std::process::id()));
    // The pane prints the hex of the first 9 bytes it reads, raw.
    tmux(
        &srv.0,
        &[
            "new-session",
            "-d",
            "-s",
            "k",
            "-x",
            "80",
            "-y",
            "24",
            "stty raw -echo; head -c 9 | od -An -tx1 | tr -d ' \\n'; echo; sleep 30",
        ],
    );
    let pane = tmux(
        &srv.0,
        &["display-message", "-p", "-t", "=k:", "#{pane_id}"],
    );
    let (mut c, rx) = Client::attach(&srv.0, "k").unwrap();

    // A failing command drops the rest of its line; the next line's reply
    // must still carry the next line's seq.
    let bad = c
        .send(&["resize-window -t @999 -x 5", "display-message -p never"])
        .unwrap();
    let good = c.send(&["display-message -p after"]).unwrap();
    assert!(!reply(&rx, bad).0);
    assert_eq!(reply(&rx, good), (true, vec![b"after".to_vec()]));

    let text = "it's \"$HOME\" \\ é\n✓";
    let s = c
        .send(&[
            &format!("set-buffer -b t -- {}", fleet_tmux::quote(text)),
            "show-buffer -b t",
        ])
        .unwrap();
    let (_, lines) = reply(&rx, s + 1);
    assert_eq!(lines.join(&b'\n'), text.as_bytes());

    std::thread::sleep(Duration::from_millis(300)); // stty raw before the keys
    for cmd in fleet_tmux::send_keys(&pane, "a\x1bé✓b\x7f".as_bytes()) {
        c.send(&[&cmd]).unwrap();
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut screen = String::new();
    while Instant::now() < deadline && !screen.contains("7f") {
        std::thread::sleep(Duration::from_millis(100));
        screen = tmux(&srv.0, &["capture-pane", "-p", "-t", &pane]);
    }
    assert_eq!(screen.trim(), "611bc3a9e29c93627f");
}
