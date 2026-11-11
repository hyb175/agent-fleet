//! The snapshot fixtures the Go and bash readers parse, read by the Rust one.

use fleet_core::*;
use std::path::PathBuf;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../tests/fixtures/snapshot")
}

fn load(name: &str) -> Snapshot {
    Snapshot::parse(&std::fs::read_to_string(dir().join(name)).unwrap()).unwrap()
}

/// The rail as plain text: `<glyph> <tab>:<name> · <subtitle>` per agent,
/// `<rollup glyph> <session> · <branch>` per workspace.
fn rail_text(s: &Snapshot) -> Vec<String> {
    let per = s.per_window();
    rail(s)
        .into_iter()
        .map(|r| match r {
            Row::Space(sp) => format!("{} {} · {}", glyph(&sp.rollup, 0), sp.session, sp.branch),
            Row::Agent(a, last) => format!(
                "{}{} {}:{} · {}",
                if last { "└" } else { "├" },
                glyph(&a.state, 0),
                a.window_index,
                a.name(&per),
                a.subtitle()
            ),
        })
        .collect()
}

#[test]
fn every_fixture_parses() {
    for e in std::fs::read_dir(dir()).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "snapshot") {
            Snapshot::parse(&std::fs::read_to_string(&p).unwrap())
                .unwrap_or_else(|e| panic!("{p:?}: {e}"));
        }
    }
    assert!(Snapshot::parse("T notanumber\n").is_err());
}

#[test]
fn extra_trailing_field_parses_identically() {
    assert_eq!(load("extra-field.snapshot"), load("mixed.snapshot"));
}

#[test]
fn rail_glyphs_match_the_fixtures() {
    assert_eq!(
        rail_text(&load("mixed.snapshot")),
        [
            "✓ api · main",
            "├◆ 1:api-fix · claude · 15m · +120-8 · sbx",
            "├✓ 2:docs · claude · 2h · +5-0",
            "└✓ 3:scratch · opencode · 30s",
            "◆ webapp · feature/login ↑2",
            "├⠋ 1:code-review · claude · wt",
            "├◆ 2:fix-tests.1 · claude · 4m · +31-2",
            "└○ 2:fix-tests.2 · codex~",
            "· notes · notes",
        ]
    );
    assert_eq!(
        rail_text(&load("race.snapshot")),
        [
            "◆ api · main",
            "├◆ 1:auth-1 · claude · 15m · +120-8 · wt · ⑂1/2",
            "├⠋ 2:auth-2 · claude · wt · ⑂2/2",
            "└○ 3:scratch · claude",
        ]
    );
    assert_eq!(
        rail_text(&load("remote-up.snapshot")),
        [
            "⠋ webapp · main",
            "└⠋ 1:code-review · claude",
            "◆ devbox/build · release",
            "└◆ 1:deploy · claude · 2m · +9-1 · ctr",
        ]
    );
    assert_eq!(
        rail_text(&load("remote-down.snapshot")),
        ["· webapp · main", "· devbox · (unreachable)"]
    );
    assert_eq!(
        rail_text(&load("short-rows.snapshot")),
        [
            "◆ webapp · main",
            "├◆ 1:legacy.1 · claude · 45s",
            "└○ 1:legacy · claude"
        ]
    );
    assert_eq!(
        rail_text(&load("pipe-name.snapshot")),
        ["⠋ webapp · a¦b", "└⠋ 1:fix ¦ retry · claude"]
    );
    assert!(rail_text(&load("empty.snapshot")).is_empty());
    // An agent whose workspace has no S record trails the list.
    let s = Snapshot::parse("T 1 1\nA lost|@1|1|w|%1|claude|done|1|5\n").unwrap();
    assert_eq!(rail_text(&s), ["└✓ 1:w · claude · 5s"]);
}

#[test]
fn picker_order_matches_bash() {
    let s = load("mixed.snapshot");
    let mut v: Vec<&Agent> = s.agents.iter().collect();
    sort_attention(&mut v, &[WAIT]);
    let got: Vec<&str> = v.iter().map(|a| a.pane.as_str()).collect();
    let want = std::fs::read_to_string(dir().join("mixed.picker-order")).unwrap();
    assert_eq!(got, want.split_whitespace().collect::<Vec<_>>());
}

#[test]
fn inbox_is_wait_then_done_longest_first() {
    let s = load("mixed.snapshot");
    let got: Vec<&str> = inbox(&s).iter().map(|a| a.pane.as_str()).collect();
    assert_eq!(got, ["%9", "%4", "%10", "%11"]);
    let q = load("question.snapshot");
    let per = q.per_window();
    let i = inbox(&q);
    assert_eq!(
        i[0].question,
        "Should I drop the legacy_users table or keep a backup¦view?"
    );
    assert_eq!(i[0].title(&per), "migrate the auth table");
    assert_eq!(summary(&s, None), [("◆", 2), ("⠿", 1), ("✓", 2)]);
    assert_eq!(summary(&s, Some("webapp")), [("◆", 1), ("⠿", 1)]);
}

#[test]
fn short_rows_and_staleness() {
    let s = load("short-rows.snapshot");
    assert_eq!(s.interval, 1);
    assert_eq!((s.agents[0].age, s.agents[1].age), (Some(45), None));
    assert_eq!(s.agents[1].intent, "");
    let fresh = load("mixed.snapshot");
    assert!(!fresh.stale(fresh.epoch + 10) && fresh.stale(fresh.epoch + 11));
    assert!(load("stale.snapshot").stale(1789500000));
    let slow = Snapshot::parse("T 1000 5\n").unwrap();
    assert!(!slow.stale(1022) && slow.stale(1023));
    for (sec, want) in [
        (0, "0s"),
        (45, "45s"),
        (60, "1m"),
        (3599, "59m"),
        (3600, "1h"),
        (7300, "2h"),
    ] {
        assert_eq!(format_age(sec), want);
    }
}

#[test]
fn events_and_status_lines() {
    let e = Event::parse("1794375172 %21 turn_end c06f").unwrap();
    assert_eq!(
        (e.epoch, e.pane.as_str(), e.kind.as_str()),
        (1794375172, "%21", "turn_end")
    );
    assert_eq!(e.fields, ["c06f"]);
    assert!(Event::parse("cursor=1-2:3").is_none());
    let v = Verb {
        code: Some(0),
        lines: vec!["x".into(), "status=consumed turn=abc".into()],
    };
    assert_eq!(v.status()["status"], "consumed");
}

#[test]
fn every_theme_preset_parses() {
    let themes = dir().join("../../../conf/themes");
    for e in std::fs::read_dir(&themes).unwrap() {
        let p = e.unwrap().path();
        assert!(
            Theme::parse(&std::fs::read_to_string(&p).unwrap()).is_some(),
            "{p:?}"
        );
    }
    let t =
        Theme::parse(&std::fs::read_to_string(themes.join("rose-pine-moon.sh")).unwrap()).unwrap();
    assert_eq!((t.bg, t.fg), (0x232136, 0xe0def4));
}
