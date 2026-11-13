package rail

import (
	"os"
	"regexp"
	"strings"
	"testing"

	tea "github.com/charmbracelet/bubbletea"
	"github.com/charmbracelet/lipgloss"
	"github.com/muesli/termenv"

	"github.com/hyb175/agent-fleet/ui/internal/snapshot"
	"github.com/hyb175/agent-fleet/ui/internal/theme"
)

var ansi = regexp.MustCompile(`\x1b\[[0-9;]*m`)

func plain(s string) string { return ansi.ReplaceAllString(s, "") }

func load(t *testing.T, name string) *snapshot.Snapshot {
	t.Helper()
	f, err := os.Open("../../../tests/fixtures/snapshot/" + name)
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	s, err := snapshot.Parse(f)
	if err != nil {
		t.Fatal(err)
	}
	return s
}

func view(t *testing.T, fixture string, win, sess string, h int) View {
	t.Helper()
	lipgloss.SetColorProfile(termenv.TrueColor)
	th, err := theme.Load("../../..", "tokyo-night")
	if err != nil {
		t.Fatal(err)
	}
	s := load(t, fixture)
	return View{Cfg: Config{Window: win, Session: sess, Theme: th, Width: 30, Height: h}, Snap: s, Now: s.Epoch + 1, Visible: true}
}

func TestParityLayout(t *testing.T) {
	out := plain(Render(view(t, "mixed.snapshot", "@2", "webapp", 0)))
	lines := strings.Split(out, "\n")
	want := []string{
		"─ fleet ─────────── ◆2 ⠿1 ✓2 ─", // the fleet's counts ride in the rule
		" ✓ api",
		"   main · ◆1 ✓2",                // each workspace's counts in its subtitle...
		" ├ ◆ 1:api-fix",                 // ...and its agents on tree guides under it,
		" │   claude · 15m · +120-8 · …", // tab-numbered, no "api ·" repeated
		" ├ ✓ 2:docs",
		" │   claude · 2h · +5-0",
		" └ ✓ 3:scratch", // the last one closes the branch
		"     opencode · 30s",
		"",          // a breath between groups
		"▎◆ webapp", // selected workspace: bar on both lines
		"▎  feature/login ↑2 · ◆1 ⠿1",
		" ├ ⠋ 1:code-review",
		" │   claude · wt",
		"▎├ ◆ 2:fix-tests.1", // shared window: .pidx suffix, selected (window @2)
		"▎│   claude · 4m · +31-2",
		"▎└ ○ 2:fix-tests.2",
		"▎    codex~",
		"",
		" · notes", // no agents: no counts, nothing nested
		"   notes",
		"",
		" prefix+o open · prefix+b hide",
	}
	for i, w := range want {
		if i >= len(lines) {
			t.Fatalf("line %d missing; got %d lines:\n%s", i, len(lines), out)
		}
		if strings.TrimRight(lines[i], " ") != w {
			t.Errorf("line %d\n got  %q\n want %q", i, strings.TrimRight(lines[i], " "), w)
		}
	}
	if len(lines) != len(want) {
		t.Errorf("got %d lines, want %d:\n%s", len(lines), len(want), out)
	}
	for _, l := range strings.Split(Render(view(t, "mixed.snapshot", "@2", "webapp", 0)), "\n") {
		if lipgloss.Width(l) > 30 {
			t.Errorf("line wider than the rail: %q", plain(l))
		}
	}
	// Selected rows are padded to the full width so the highlight bg spans the pane.
	for _, l := range strings.Split(Render(view(t, "mixed.snapshot", "@2", "webapp", 0)), "\n") {
		if strings.Contains(l, "▎") && lipgloss.Width(l) != 30 {
			t.Errorf("selected row not padded to width: %q (%d)", plain(l), lipgloss.Width(l))
		}
	}
}

func TestHighlightIsSelfDerived(t *testing.T) {
	a := plain(Render(view(t, "mixed.snapshot", "@5", "api", 0)))
	if !strings.Contains(a, "▎✓ api") || strings.Contains(a, "▎◆ webapp") {
		t.Fatalf("api rail must highlight api only:\n%s", a)
	}
	if !strings.Contains(a, "▎├ ◆ 1:api-fix") || strings.Contains(a, "▎├ ◆ 2:fix-tests") {
		t.Fatalf("api rail must highlight window @5 only:\n%s", a)
	}
}

func TestOverflowCountsTheRest(t *testing.T) {
	out := plain(Render(view(t, "mixed.snapshot", "@9", "none", 16)))
	// 16 rows: one rule, 12 lines of budget — api (2), its three agents (6),
	// the gap + webapp (3) — five rows, then "↓4 more".
	if !strings.Contains(out, "◆ webapp") || !strings.Contains(out, " ↓4 more") {
		t.Fatalf("overflow:\n%s", out)
	}
	if strings.Contains(out, "1:code-review") {
		t.Fatalf("seventh row must be hidden behind the more-line:\n%s", out)
	}
}

func TestScrollAndCursorKeepRowVisible(t *testing.T) {
	v := view(t, "mixed.snapshot", "@9", "none", 16) // 12 lines of rows fit
	v.Scroll(2)
	out := plain(Render(v))
	if !strings.Contains(out, "fix-tests.1") || !strings.Contains(out, " ↑2 ↓2 more") {
		t.Fatalf("wheel scroll:\n%s", out)
	}
	v.Scroll(100)
	if v.Offset != 8 || !strings.Contains(plain(Render(v)), "notes") {
		t.Fatalf("scroll clamps to the last row, offset=%d", v.Offset)
	}
	v.Offset = 0
	v.Cursor = -1
	v.Move(1) // -1 -> 0 (api)
	v.Move(1) // api's first agent
	if got := v.Selected(); got.Kind != AgentTarget || got.ID != "%9" {
		t.Fatalf("cursor after 2 moves: %+v", got)
	}
	for i := 0; i < 6; i++ {
		v.Move(1)
	}
	// Cursor on row 7: the first offset whose window (with webapp's gap) holds it.
	if v.Offset != 3 {
		t.Fatalf("viewport must follow the cursor, offset=%d", v.Offset)
	}
	if !strings.Contains(plain(Render(v)), "›") || !v.Focus {
		t.Fatal("focus mode must mark the cursor row")
	}
}

func TestFiltersAndFold(t *testing.T) {
	v := view(t, "mixed.snapshot", "@2", "webapp", 0)
	v.WaitOnly = true
	rows := v.Rows()
	if len(rows) != 3+2 {
		t.Fatalf("wait-only: %d rows", len(rows))
	}
	if !strings.Contains(plain(Render(v)), "─ fleet ─────────────── wait ─") {
		t.Fatalf("header must show the filter:\n%s", plain(Render(v)))
	}
	v.WaitOnly = false
	v.Filter = "AUTH"
	if rows := v.Rows(); len(rows) != 3+1 || rows[1].Target.ID != "%9" { // under api
		t.Fatalf("text filter is case-insensitive over the title: %+v", rows)
	}
	v.Filter = "codex"
	if rows := v.Rows(); len(rows) != 3+1 || rows[2].Target.ID != "%7" { // under webapp
		t.Fatalf("text filter covers the subtitle: %+v", rows)
	}
	v.Filter = "nothing-matches"
	if !strings.Contains(plain(Render(v)), "(none match)") {
		t.Fatal("empty filter result must say so")
	}
	v.Filter = ""
	v.Cursor = 4 // webapp workspace row (after api and its three agents)
	v.ToggleFold()
	out := plain(Render(v))
	if !strings.Contains(out, "▸ webapp") || !strings.Contains(out, "feature/login ↑2 · 3 fol") {
		t.Fatalf("fold marker:\n%s", out)
	}
	if strings.Contains(out, "fix-tests") || !strings.Contains(out, "api-fix") {
		t.Fatalf("folded workspace hides its agents only:\n%s", out)
	}
	v.ToggleFold()
	if len(v.Rows()) != 3+6 {
		t.Fatal("unfold restores every row")
	}
}

func TestClickMapPointsAtRows(t *testing.T) {
	v := view(t, "mixed.snapshot", "@2", "webapp", 0)
	_, lines := RenderMap(v)
	// 0 is the rule, 9 and 18 the gaps between groups, 21 the one before the footer.
	if lines[0].Kind != NoTarget || lines[9].Kind != NoTarget || lines[18].Kind != NoTarget || lines[21].Kind != NoTarget {
		t.Fatal("the rule and the gaps carry no target")
	}
	if lines[1].Kind != SessionTarget || lines[1].ID != "api" || lines[2].ID != "api" {
		t.Fatalf("workspace row lines: %+v %+v", lines[1], lines[2])
	}
	if lines[3].Kind != AgentTarget || lines[3].ID != "%9" || lines[4].ID != "%9" {
		t.Fatalf("agent row lines: %+v %+v", lines[3], lines[4])
	}
	if lines[len(lines)-1].Kind != NoTarget {
		t.Fatal("footer carries no target")
	}
}

func TestKeysDriveTheView(t *testing.T) {
	m := model{view: view(t, "mixed.snapshot", "@2", "webapp", 0)}
	m.view.Cursor = -1
	press := func(k string) tea.Cmd {
		var msg tea.KeyMsg
		switch k {
		case "enter":
			msg = tea.KeyMsg{Type: tea.KeyEnter}
		case "esc":
			msg = tea.KeyMsg{Type: tea.KeyEsc}
		default:
			msg = tea.KeyMsg{Type: tea.KeyRunes, Runes: []rune(k)}
		}
		nm, cmd := m.Update(msg)
		m = nm.(model)
		return cmd
	}
	press("j")
	press("j")
	if m.view.Selected().ID != "%9" || !m.view.Focus {
		t.Fatalf("j j lands on the first workspace's first agent: %+v", m.view.Selected())
	}
	if cmd := press("enter"); cmd == nil || m.view.Focus {
		t.Fatal("enter on a row yields a jump command and leaves focus mode")
	}
	press("w")
	if !m.view.WaitOnly {
		t.Fatal("w toggles wait-only")
	}
	press("/au") // one read carrying three keystrokes, as tmux send-keys delivers them
	if !m.view.Filtering || m.view.Filter != "au" {
		t.Fatalf("typing builds the filter: %q filtering=%v", m.view.Filter, m.view.Filtering)
	}
	press("enter")
	if m.view.Filtering || m.view.Filter != "au" {
		t.Fatal("enter keeps the filter and stops typing")
	}
	if cmd := press("esc"); cmd == nil || m.view.Focus {
		t.Fatal("esc runs back and leaves focus mode")
	}
	if m.view.Filter != "au" {
		t.Fatal("esc keeps the filter")
	}
}

func TestStaleBanner(t *testing.T) {
	v := view(t, "stale.snapshot", "@1", "webapp", 0)
	v.Now = 1789500000
	out := plain(Render(v))
	if !strings.Contains(out, "⚠ stale — daemon down?") {
		t.Fatalf("expected stale banner:\n%s", out)
	}
	v.Now = v.Snap.Epoch + 2
	if strings.Contains(plain(Render(v)), "stale") {
		t.Fatal("fresh snapshot must not show the banner")
	}
}

func TestEmptyStates(t *testing.T) {
	out := plain(Render(view(t, "empty.snapshot", "@0", "home", 0)))
	if !strings.Contains(out, "(no workspaces)") || !strings.Contains(out, "(no agents)") {
		t.Fatalf("empty states:\n%s", out)
	}
	if strings.Contains(out, "stale") {
		t.Fatal("empty fleet at a fresh T is not stale")
	}
}

func TestCJKTruncatesByCellWidth(t *testing.T) {
	v := view(t, "pipe-name.snapshot", "@1", "webapp", 0)
	v.Snap.Agents[0].WindowName = "認証テーブルを移行してから統合テストを実行する"
	for _, l := range strings.Split(Render(v), "\n") {
		if w := lipgloss.Width(l); w > 30 {
			t.Fatalf("line wider than the rail (%d): %q", w, plain(l))
		}
	}
	if !strings.Contains(plain(Render(v)), "…") {
		t.Fatal("a long CJK title must be truncated with …")
	}
}

func TestAnimateNeedsVisibleAndWorking(t *testing.T) {
	v := view(t, "mixed.snapshot", "@2", "webapp", 0)
	if !v.Animate() {
		t.Fatal("visible + a working agent must animate")
	}
	v.Visible = false
	if v.Animate() {
		t.Fatal("hidden rail must not animate")
	}
	v = view(t, "remote-down.snapshot", "@1", "webapp", 0)
	if v.Animate() {
		t.Fatal("no working agent must not animate")
	}
}

func TestFooterPinnedToTheBottom(t *testing.T) {
	// A 40-row pane holding a 21-row fleet: the footer belongs on row 40, not
	// wherever the list happened to stop.
	out := plain(Render(view(t, "mixed.snapshot", "@2", "webapp", 40)))
	lines := strings.Split(out, "\n")
	if len(lines) != 40 {
		t.Fatalf("got %d lines, want the pane's 40:\n%s", len(lines), out)
	}
	if !strings.Contains(lines[39], "prefix+o open") {
		t.Fatalf("footer must be the last row, got %q", lines[39])
	}
	if strings.TrimSpace(lines[38]) != "" {
		t.Fatalf("row above the footer must be blank, got %q", lines[38])
	}
	// Uncapped (tests, unknown height) keeps the old shape: blank, then footer.
	u := strings.Split(plain(Render(view(t, "mixed.snapshot", "@2", "webapp", 0))), "\n")
	if !strings.Contains(u[len(u)-1], "prefix+o open") || strings.TrimSpace(u[len(u)-2]) != "" {
		t.Fatalf("uncapped rail must end with one blank then the footer:\n%s", strings.Join(u, "\n"))
	}
}

func TestNameCarriesItsState(t *testing.T) {
	th, err := theme.Load("../../..", "tokyo-night")
	if err != nil {
		t.Fatal(err)
	}
	// A rail whose window and workspace hold nothing, so every row renders in
	// its plain (unhighlighted) form.
	out := Render(view(t, "mixed.snapshot", "@9", "none", 0))
	bold := func(hex string) lipgloss.Style {
		return lipgloss.NewStyle().Foreground(lipgloss.Color(hex)).Bold(true)
	}
	plainFg := func(hex string) lipgloss.Style {
		return lipgloss.NewStyle().Foreground(lipgloss.Color(hex))
	}
	for _, c := range []struct {
		what, name string
		style      lipgloss.Style
	}{
		{"wait", "1:api-fix", bold(th.Wait)},
		{"done", "2:docs", bold(th.Done)},
		{"working", "1:code-review", bold(th.FG)},
		{"idle", "2:fix-tests.2", plainFg(th.Muted)},
	} {
		if !strings.Contains(out, c.style.Render(c.name)) {
			t.Errorf("%s row's name must be painted by its state: %q", c.what, c.name)
		}
	}
}

func TestNarrowRailDropsTheSummary(t *testing.T) {
	v := view(t, "mixed.snapshot", "@2", "webapp", 0)
	v.Cfg.Width = 18
	first := strings.Split(plain(Render(v)), "\n")[0]
	if lipgloss.Width(first) != 18 {
		t.Fatalf("the rule must fill a narrow rail exactly: %q", first)
	}
	if strings.ContainsAny(first, "◆⠿✓") {
		t.Fatalf("a styled slot that cannot fit whole is dropped, not cut: %q", first)
	}
}

func TestFilterStillFindsOwnWorkspaceByName(t *testing.T) {
	// webapp's own rows stop PRINTING "webapp", but typing it must still find
	// them: Rows() matches against the unabbreviated subtitle.
	v := view(t, "mixed.snapshot", "@2", "webapp", 0)
	v.Filter = "webapp"
	if n := len(v.Rows()) - len(v.Snap.Spaces); n != 3 {
		t.Fatalf("filtering by the current workspace's name: %d agent rows, want 3", n)
	}
}

func TestPinnedWorkspaceLeadsUnderItsLabel(t *testing.T) {
	v := view(t, "mixed.snapshot", "@2", "webapp", 24)
	v.Snap.Spaces[2].Pin = "desk" // notes: last in snapshot order
	if r := v.Rows()[0]; r.Target.ID != "notes" {
		t.Fatalf("a pinned workspace must lead the list, got %q", r.Target.ID)
	}
	out := strings.Split(plain(Render(v)), "\n")
	if strings.TrimSpace(out[1]) != "· desk" || strings.TrimSpace(out[2]) != "notes" {
		t.Fatalf("the pin label titles the row, the workspace moves to its subtitle: %q / %q", out[1], out[2])
	}
	if !strings.HasPrefix(strings.TrimSpace(out[3]), "┄") || strings.TrimSpace(out[4]) != "✓ api" {
		t.Fatalf("a rule must end the pinned shelf: %q / %q", out[3], out[4])
	}
	if len(out) != 24 {
		t.Fatalf("the rule replaces the gap line, so the frame still fits: %d lines, want 24", len(out))
	}
}

func TestRailFollowsItsWindowToANewWorkspace(t *testing.T) {
	// Launched in notes, then `af move` took the tab to webapp: @2 is an
	// agent window there, so the header highlight must move with it.
	v := view(t, "mixed.snapshot", "@2", "notes", 0)
	v.follow()
	if v.Cfg.Session != "webapp" {
		t.Fatalf("an agent window's rail follows its A record: session %q, want webapp", v.Cfg.Session)
	}
	// An agentless window is found through the client looking at it.
	v = view(t, "mixed.snapshot", "@77", "notes", 0)
	v.Snap.Clients = append(v.Snap.Clients, snapshot.Client{Name: "client-2", Session: "api", Window: "@77"})
	v.follow()
	if v.Cfg.Session != "api" {
		t.Fatalf("a viewed window's rail follows its C record: session %q, want api", v.Cfg.Session)
	}
	v = view(t, "mixed.snapshot", "@99", "notes", 0)
	v.follow()
	if v.Cfg.Session != "notes" {
		t.Fatalf("an unknown window keeps the last known session, got %q", v.Cfg.Session)
	}
}

func TestContextOnRowsAndSpendAtTheBottom(t *testing.T) {
	v := view(t, "usage.snapshot", "@5", "api", 20)
	out := strings.Split(plain(Render(v)), "\n")
	if len(out) != 20 {
		t.Fatalf("the spend line is budgeted, the frame still fits: %d lines, want 20", len(out))
	}
	if got := strings.Trim(out[4], " ▎│"); !strings.HasPrefix(got, "claude 71%") {
		t.Fatalf("context %% rides next to the agent kind: %q", got)
	}
	if got := strings.TrimSpace(out[len(out)-2]); got != "today $42.10 · 18 sessions" {
		t.Fatalf("spend sits above the footer: %q", got)
	}
	if strings.Contains(strings.Join(out[:len(out)-2], "\n"), "$") {
		t.Fatalf("no dollars on the rows")
	}
}
