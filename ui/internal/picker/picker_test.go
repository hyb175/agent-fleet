package picker

import (
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"

	tea "github.com/charmbracelet/bubbletea"
	"github.com/charmbracelet/lipgloss"
	"github.com/muesli/termenv"

	"github.com/hyb175/agent-fleet/ui/internal/snapshot"
	"github.com/hyb175/agent-fleet/ui/internal/tui"
)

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

func keys(items []Item) []string {
	out := make([]string, len(items))
	for i, it := range items {
		out[i] = it.Key
	}
	return out
}

func TestFleetItemsMatchPickerOrder(t *testing.T) {
	items := FleetItems(load(t, "mixed.snapshot"))
	want, err := os.ReadFile("../../../tests/fixtures/snapshot/mixed.picker-order")
	if err != nil {
		t.Fatal(err)
	}
	var got []string
	for _, it := range items {
		if p, ok := strings.CutPrefix(it.Key, "PANE:"); ok {
			got = append(got, p)
		}
	}
	if strings.Join(got, "\n") != strings.TrimSpace(string(want)) {
		t.Fatalf("agent order %v", got)
	}
	last := items[len(items)-1]
	if last.Key != "SESS:notes" || last.Meta != "notes" || last.Group != "workspaces" {
		t.Fatalf("agentless workspace must trail the agents: %+v", last)
	}
	// Row parts: title = window name, meta = sess:widx · intent, right = time in state, diff and iso as badges.
	if it := items[0]; it.Title != "api-fix" || it.Meta != "api:1 · migrate the auth table" || it.Right != "15m" || it.Diff != "+120-8" || it.Iso != "sbx" || it.Group != "needs you" {
		t.Fatalf("first row: %+v", it)
	}
	if it := items[1]; it.Title != "fix-tests.1" || it.Meta != "webapp:2 · fix the flaky spec" || it.Right != "4m" || it.Diff != "+31-2" || it.Iso != "" {
		t.Fatalf("second row: %+v", it)
	}
	if it := items[2]; it.Group != "working" || it.Right != "" || it.Diff != "" || it.Iso != "wt" {
		t.Fatalf("working row carries no age or diff, keeps its rung: %+v", it)
	}
}

func TestSpacesItems(t *testing.T) {
	items := SpacesItems(load(t, "mixed.snapshot"))
	if len(items) != 3 {
		t.Fatalf("spaces: %d", len(items))
	}
	if items[0].Meta != "main" || items[0].Right != "3 agents" || items[1].Meta != "feature/login ↑2" || items[2].Right != "shell" {
		t.Fatalf("rows: %+v %+v %+v", items[0], items[1], items[2])
	}
	if items[2].State != snapshot.StateIdle {
		t.Fatalf("no-agent rollup renders idle, got %q", items[2].State)
	}
}

func TestConnectDirsDiscovery(t *testing.T) {
	root := t.TempDir()
	mk := func(rel string, repo bool) string {
		d := filepath.Join(root, rel)
		os.MkdirAll(d, 0o755)
		if repo {
			os.MkdirAll(filepath.Join(d, ".git"), 0o755)
		}
		return d
	}
	seen := mk("proj/seen", true)
	fresh := mk("proj/fresh-clone", true) // never visited: only discoverable through the root
	plain := mk("proj/notes", false)
	mk("proj/.hidden", false)
	nested := mk("proj/seen/sub", false) // inside a repo: not a project
	gone := filepath.Join(root, "proj", "deleted")
	dirs := ConnectDirs([]string{seen, gone, filepath.Join(root, "x/.cache/y"), seen}, nil, IsDir, IsRepo)
	got := strings.Join(dirs, "\n")
	for _, want := range []string{seen, fresh, plain} {
		if !strings.Contains(got, want) {
			t.Errorf("missing %s in\n%s", want, got)
		}
	}
	for _, no := range []string{gone, ".hidden", ".cache", nested} {
		if strings.Contains(got, no) {
			t.Errorf("must not list %s:\n%s", no, got)
		}
	}
	if dirs[0] != seen || strings.Count(got, seen) != 1 {
		t.Errorf("zoxide order first, deduped: %v", dirs)
	}
	// Explicit roots replace derivation.
	other := mk("elsewhere", false)
	mk("elsewhere/a", true)
	dirs = ConnectDirs(nil, []string{other}, IsDir, IsRepo)
	if len(dirs) != 1 || filepath.Base(dirs[0]) != "a" {
		t.Errorf("explicit root children only: %v", dirs)
	}
}

func TestConnectItemsOrderAndTags(t *testing.T) {
	root := t.TempDir()
	repo := filepath.Join(root, "repo")
	os.MkdirAll(filepath.Join(repo, ".git"), 0o755)
	plain := filepath.Join(root, "plain")
	os.MkdirAll(plain, 0o755)
	cwd := filepath.Join(root, "cwd")
	os.MkdirAll(cwd, 0o755)
	items := ConnectItems(cwd, []string{plain, repo}, map[string]string{repo: "main"}, IsRepo)
	if len(items) != 4 || items[0].Key != "NEW:" || items[0].Group != "new" {
		t.Fatalf("the new-workspace row is pinned first: %+v", items)
	}
	if items[1].Key != "CONNECT:"+cwd || items[1].Group != "current" {
		t.Fatalf("cwd next, under its own header: %+v", items)
	}
	if items[2].Key != "CONNECT:"+repo || !items[2].Repo || items[2].Right != "main" || items[2].Group != "repos" {
		t.Fatalf("repos before plain dirs, branch in the right column: %+v", items[2])
	}
	if items[3].Key != "CONNECT:"+plain || items[3].Repo || items[3].Group != "folders" || items[3].Right != "" {
		t.Fatalf("plain dir last: %+v", items[3])
	}
}

func TestMoveItemsExcludeHome(t *testing.T) {
	items := MoveItems([]Session{{"api", 3}, {"webapp", 1}, {"notes", 2}}, "webapp")
	if len(items) != 2 || items[0].Key != "MOVE:api" || items[0].Right != "3 tabs" || items[1].Right != "2 tabs" {
		t.Fatalf("%+v", items)
	}
	if len(MoveItems([]Session{{"only", 1}}, "only")) != 0 {
		t.Fatal("the tab's own workspace is not a destination")
	}
}

func TestFilterRanksAPrefixMatchAboveScatteredOnesDespiteALongTail(t *testing.T) {
	items := []Item{
		{Key: "tools", Search: "tools dev-tools:3 · tools idle    claude"},
		{Key: "voice", Search: "voice-mobile voice-tech:1 · Implement the work outline at: " + strings.Repeat("a long prompt ", 30)},
	}
	if got := Filter(items, "voice"); len(got) != 2 || got[0].Key != "voice" {
		t.Fatalf("the name match must lead: %v", keys(got))
	}
}

func TestFilterRanksTheQueryAsTypedAboveItsLettersApart(t *testing.T) {
	// fuzzy lands the last query byte after a separator far down the intent,
	// so shland-24 ("4" … "SHLAND-24") used to lead a search for "42".
	items := []Item{
		{Key: "24", Search: "shland-24 shland:4 · /implement SHLAND-24 https://example.test/browse/SHLAND-24"},
		{Key: "42", Search: "shland-42 shland:5 · /implement SHLAND-42 " + strings.Repeat("a long prompt ", 30) + "see page-2"},
	}
	got := Filter(items, "42")
	if len(got) != 2 || got[0].Key != "42" {
		t.Fatalf("the row holding the query as typed must lead: %v", keys(got))
	}
	if m := got[0].Match; len(m) != 2 || m[0] != 7 || m[1] != 8 {
		t.Fatalf("the accent sits on the adjacent hit in the title, got %v", m)
	}
}

func TestFilterIsFuzzyAndKeepsOrderWhenEmpty(t *testing.T) {
	items := FleetItems(load(t, "mixed.snapshot"))
	if got := Filter(items, ""); len(got) != len(items) || got[0].Key != items[0].Key {
		t.Fatal("empty query keeps order")
	}
	got := Filter(items, "dcs") // subsequence of "docs", the window name
	if len(got) == 0 || got[0].Key != "PANE:%10" {
		t.Fatalf("fuzzy match on the title: %v", keys(got))
	}
	if got := Filter(items, "changelog"); len(got) != 1 || got[0].Key != "PANE:%10" {
		t.Fatalf("the intent stays searchable: %v", keys(got))
	}
	if got := Filter(items, "webapp"); len(got) != 3 {
		t.Fatalf("match on the subtitle (session): %v", keys(got))
	}
	if got := Filter(items, "zzzz"); len(got) != 0 {
		t.Fatal("no match yields no rows")
	}
}

func TestViewSwitchAndKeys(t *testing.T) {
	m := model{cfg: Config{Width: 80, Height: 20}, view: Fleet, st: newStyles(themeForTest())}
	m.items = FleetItems(load(t, "mixed.snapshot"))
	m.refilter()
	press := func(k string) {
		var msg tea_key
		msg = tea_key{k}
		nm, _ := m.Update(msg.msg())
		m = nm.(model)
	}
	press("j") // plain letters filter, they do not move
	if m.query != "j" {
		t.Fatalf("typing filters: %q", m.query)
	}
	press("backspace")
	press("ctrl+n")
	press("ctrl+n")
	if m.cursor != 2 {
		t.Fatalf("ctrl+n moves: %d", m.cursor)
	}
	press("ctrl+p")
	press("ctrl+p")
	press("ctrl+p")
	if m.cursor != len(m.shown)-1 {
		t.Fatalf("moving above the top cycles to the bottom: %d", m.cursor)
	}
	press("tab")
	if m.view != Spaces || m.query != "" || m.cursor != 0 {
		t.Fatalf("tab cycles to spaces and resets: view=%v query=%q cursor=%d", m.view, m.query, m.cursor)
	}
	press("ctrl+z")
	if m.view != Connect {
		t.Fatal("ctrl+z jumps to connect")
	}
	press("tab")
	if m.view != Fleet {
		t.Fatal("connect wraps to fleet")
	}
}

func TestViewLayout(t *testing.T) {
	m := model{cfg: Config{Width: 78, Height: 22}, view: Fleet, st: newStyles(themeForTest()), hints: tui.NewPalette(themeForTest())}
	m.items = FleetItems(load(t, "mixed.snapshot"))
	m.refilter()
	out := plainText(m.View())
	t.Logf("\n%s", out)
	lines := strings.Split(out, "\n")
	if !strings.Contains(lines[0], "fleet") || !strings.Contains(lines[0], "connect") {
		t.Fatalf("tab strip: %q", lines[0])
	}
	if !strings.HasPrefix(lines[1], "╭") || !strings.Contains(lines[2], "7 of 7") || !strings.HasPrefix(lines[3], "╰") {
		t.Fatalf("search box: %q %q %q", lines[1], lines[2], lines[3])
	}
	for _, hdr := range []string{"NEEDS YOU", "WORKING", "DONE", "IDLE", "WORKSPACES"} {
		if !strings.Contains(out, hdr) {
			t.Fatalf("missing group header %s:\n%s", hdr, out)
		}
	}
	// Selected row wears the bar; the time column hugs the right edge.
	sel := ""
	for _, l := range lines {
		if strings.HasPrefix(l, "▎") {
			sel = l
		}
	}
	if !strings.Contains(sel, "api-fix") || !strings.Contains(sel, "migrate the a…") || !strings.HasSuffix(strings.TrimRight(sel, " "), "15m") {
		t.Fatalf("selected row: %q", sel)
	}
	if !strings.Contains(out, "+120 −8") || !strings.Contains(out, "[sbx]") {
		t.Fatalf("spaced diffstat and rung badge:\n%s", out)
	}
	if !strings.Contains(lines[len(lines)-1], "⏎ jump") {
		t.Fatalf("footer hints: %q", lines[len(lines)-1])
	}
	// A query flattens the groups.
	m.query = "a"
	m.refilter()
	if strings.Contains(plainText(m.View()), "NEEDS YOU") {
		t.Fatal("headers must disappear while filtering")
	}
	for _, l := range strings.Split(plainText(m.View()), "\n") {
		if w := runewidthWidth(l); w > 78 {
			t.Fatalf("line wider than the popup (%d): %q", w, l)
		}
	}
}

func TestMatchHighlightStaysInsideTitle(t *testing.T) {
	lipgloss.SetColorProfile(termenv.TrueColor) // go test has no tty; force colors so styling is observable
	m := model{cfg: Config{Width: 78, Height: 22}, view: Fleet, st: newStyles(themeForTest())}
	m.items = FleetItems(load(t, "mixed.snapshot"))
	m.query = "docs" // the window name: the title is the name, the intent is detail
	m.refilter()
	if len(m.shown) == 0 || m.shown[0].Key != "PANE:%10" {
		t.Fatalf("filter: %v", keys(m.shown))
	}
	raw := m.row(m.shown[0], false, 78)
	if !strings.Contains(plainText(raw), "write the changelog") || strings.Count(raw, "\x1b[") < 6 {
		t.Fatalf("expected the matched runes styled separately in %q", raw)
	}
	if got := highlight("abc", []int{0, 2, 9}, lipgloss.NewStyle(), lipgloss.NewStyle().Bold(true)); plainText(got) != "abc" {
		t.Fatalf("out-of-range match indexes must be ignored: %q", got)
	}
	// Section headers wear their state's color: NEEDS YOU in the wait color, IDLE muted.
	m.query = ""
	m.refilter()
	th := themeForTest()
	hex := func(h string) string { // "#rrggbb" -> the SGR truecolor parameters lipgloss emits
		var r, g, b int
		fmt.Sscanf(h, "#%02x%02x%02x", &r, &g, &b)
		return fmt.Sprintf("38;2;%d;%d;%d", r, g, b)
	}
	out := m.View()
	if !strings.Contains(out, hex(th.Wait)+"mNEEDS YOU") || !strings.Contains(out, hex(th.Muted)+"mIDLE") {
		t.Fatalf("headers must be state-colored:\n%q", out)
	}
}

func TestSearchBoxKeepsCountInNarrowPopup(t *testing.T) {
	m := model{cfg: Config{Width: 48, Height: 20}, view: Fleet, st: newStyles(themeForTest()), hints: tui.NewPalette(themeForTest())}
	m.items = FleetItems(load(t, "mixed.snapshot"))
	m.query = "a very long query that would not fit in the box at all"
	m.refilter()
	lines := strings.Split(plainText(m.View()), "\n")
	if !strings.Contains(lines[2], fmt.Sprintf("%d of %d", len(m.shown), len(m.items))) {
		t.Fatalf("count must survive a long query: %q", lines[2])
	}
	for i, l := range lines[:4] {
		if w := runewidthWidth(l); w != 48 && i > 0 {
			t.Fatalf("box line %d is %d cells wide, want 48: %q", i, w, l)
		}
	}
}

// Items can land before the first WindowSizeMsg (height 0): the viewport must
// not stay scrolled past the group header once the real size arrives.
func TestHeaderShowsWhenSizeArrivesAfterItems(t *testing.T) {
	m := model{view: Fleet, st: newStyles(themeForTest())}
	nm, _ := m.Update(itemsMsg{view: Fleet, items: FleetItems(load(t, "mixed.snapshot"))})
	nm, _ = nm.(model).Update(tea.WindowSizeMsg{Width: 80, Height: 24})
	if m = nm.(model); m.offset != 0 {
		t.Fatalf("offset %d after the resize: the first group header is scrolled off", m.offset)
	}
}
