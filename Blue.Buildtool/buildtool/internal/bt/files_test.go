package bt

import (
	"bytes"
	"errors"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

var quiet Printer = func(int, string, ...any) {}

func writeTree(t *testing.T, root string, files map[string]string) {
	t.Helper()
	for name, body := range files {
		p := filepath.Join(root, filepath.FromSlash(name))
		if err := os.MkdirAll(filepath.Dir(p), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(p, []byte(body), 0o644); err != nil {
			t.Fatal(err)
		}
	}
}

func TestResolveCore(t *testing.T) {
	dir := t.TempDir()
	writeTree(t, dir, map[string]string{"server-1.2.3.pq": "x", "other.txt": "y"})
	path, version, err := ResolveCore(filepath.Join(dir, "server-%version%.pq"))
	if err != nil {
		t.Fatal(err)
	}
	if filepath.Base(path) != "server-1.2.3.pq" || version != "1.2.3" {
		t.Fatalf("path=%s version=%s", path, version)
	}

	writeTree(t, dir, map[string]string{"server-1.3.0.pq": "x"})
	if _, _, err := ResolveCore(filepath.Join(dir, "server-%version%.pq")); err == nil {
		t.Fatal("ожидалась ошибка: несколько версий")
	}

	if _, _, err := ResolveCore(filepath.Join(dir, "missing-%version%.pq")); err == nil {
		t.Fatal("ожидалась ошибка: файл не найден")
	}
}

func TestDiscoverPluginsRecursiveSortedExcludingCore(t *testing.T) {
	dir := t.TempDir()
	core := filepath.Join(dir, "server-1.0.0.pq")
	writeTree(t, dir, map[string]string{
		"server-1.0.0.pq":    "core",
		"plugins/b.pq":       "b",
		"plugins/a.pq":       "a",
		"plugins/sub/c.pq":   "c",
		"plugins/readme.txt": "skip",
	})
	files, err := DiscoverPlugins(filepath.Join(dir, "plugins"), core)
	if err != nil {
		t.Fatal(err)
	}
	var names []string
	for _, f := range files {
		names = append(names, filepath.Base(f))
	}
	if strings.Join(names, ",") != "a.pq,b.pq,c.pq" {
		t.Fatalf("порядок %v", names)
	}
}

// fakePackage создаёт пакет с файлами в памяти.
func fakePackage(t *testing.T, id string, files map[string]string) *Package {
	t.Helper()
	var entries []Entry
	for name, body := range files {
		data := []byte(body)
		entries = append(entries, Entry{
			Name: name,
			Size: uint64(len(data)),
			Read: func() ([]byte, error) { return data, nil },
		})
	}
	ver := "1.0.0"
	man := "{\"id\": \"" + id + "\", \"version\": \"" + ver + "\"}"
	entries = append(entries, Entry{Name: ManifestName, Read: func() ([]byte, error) { return []byte(man), nil }})
	p, err := LoadPackage(RolePlugin, id+".pq", entries)
	if err != nil {
		t.Fatal(err)
	}
	return p
}

func TestWritePackagesRemovesStaleFiles(t *testing.T) {
	build := t.TempDir()
	first := fakePackage(t, "core", map[string]string{
		"source/a.txt":  "a",
		"source/old.go": "old",
		"tools/t.sh":    "echo",
	})
	removedPackage := fakePackage(t, "removed-plugin", map[string]string{"source/old.txt": "old"})
	if err := WritePackages(build, []*Package{first, removedPackage}, quiet); err != nil {
		t.Fatal(err)
	}
	info, err := os.Stat(filepath.Join(build, "core", "tools", "t.sh"))
	if err != nil {
		t.Fatal(err)
	}
	if runtime.GOOS != "windows" && info.Mode().Perm()&0o100 == 0 {
		t.Fatal("tools/ должны быть исполняемыми")
	}

	// Пользовательский файл верхнего уровня и старый state-файл не должны
	// влиять на список файлов пакетов.
	writeTree(t, build, map[string]string{
		"bin/server":            "binary",
		".buildtool-state.json": "legacy state",
	})

	second := fakePackage(t, "core", map[string]string{"source/a.txt": "a2"})
	if err := WritePackages(build, []*Package{second}, quiet); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(filepath.Join(build, "core", "source", "old.go")); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("устаревший файл остался: %v", err)
	}
	if _, err := os.Stat(filepath.Join(build, "removed-plugin", "source", "old.txt")); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("файл удалённого пакета остался: %v", err)
	}
	data, _ := os.ReadFile(filepath.Join(build, "core", "source", "a.txt"))
	if string(data) != "a2" {
		t.Fatalf("содержимое %q", data)
	}
	if _, err := os.Stat(filepath.Join(build, "bin", "server")); err != nil {
		t.Fatalf("посторонний файл удалён: %v", err)
	}
	if _, err := os.Stat(filepath.Join(build, ".buildtool-state.json")); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("старый файл состояния не удалён: %v", err)
	}
}

func TestApplyDiffsTargetsSameFile(t *testing.T) {
	build := t.TempDir()
	p := fakePackage(t, "core", map[string]string{
		"source/src/main.txt":    "before",
		"diff/src/main.txt.diff": "PATCH:",
		"diff/new.txt.patch":     "CREATE",
		"diff/readme.md":         "not a patch",
	})
	if err := WritePackages(build, []*Package{p}, quiet); err != nil {
		t.Fatal(err)
	}
	for _, name := range []string{"core/diff/src/main.txt.diff", "core/diff/new.txt.patch"} {
		if _, err := os.Stat(filepath.Join(build, filepath.FromSlash(name))); !errors.Is(err, os.ErrNotExist) {
			t.Fatalf("патч неожиданно извлечён: %s (%v)", name, err)
		}
	}
	apply := func(src, patch []byte) ([]byte, error) {
		return append(append([]byte{}, patch...), src...), nil
	}
	if err := ApplyDiffs(build, []*Package{p}, apply, quiet); err != nil {
		t.Fatal(err)
	}
	got, _ := os.ReadFile(filepath.Join(build, "core", "source", "src", "main.txt"))
	if string(got) != "PATCH:before" {
		t.Fatalf("main.txt = %q", got)
	}
	got, _ = os.ReadFile(filepath.Join(build, "core", "source", "new.txt"))
	if string(got) != "CREATE" {
		t.Fatalf("new.txt = %q", got)
	}
	if _, err := os.Stat(filepath.Join(build, "core", "source", "readme.md")); err == nil {
		t.Fatal("readme.md не должен трактоваться как патч")
	}
}

func TestApplyDiffsReportsFailure(t *testing.T) {
	build := t.TempDir()
	p := fakePackage(t, "core", map[string]string{"diff/a.diff": "bad"})
	if err := WritePackages(build, []*Package{p}, quiet); err != nil {
		t.Fatal(err)
	}
	fail := func([]byte, []byte) ([]byte, error) { return nil, errors.New("конфликт") }
	err := ApplyDiffs(build, []*Package{p}, fail, quiet)
	if err == nil || !strings.Contains(err.Error(), "a.diff") {
		t.Fatalf("ошибка должна называть патч: %v", err)
	}
}

func TestRunToolsPerFileAndPlaceholders(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("тест использует sh")
	}
	build := t.TempDir()
	// Инструмент пишет свои аргументы в журнал.
	tool := "for a in \"$@\"; do printf '%s\\n' \"$a\" >> \"$BT_BUILD/journal.txt\"; done\n"
	writeTree(t, build, map[string]string{
		"app/tools/log.sh":  tool,
		"app/source/one.go": "1",
		"app/source/two.go": "2",
	})
	owner := fakePackage(t, "app", map[string]string{"source/one.go": "1"})
	owner.Manifest.Tools = []Tool{{
		Name:  "log",
		Path:  "tools/log.sh",
		Phase: PhasePrepare,
		Apply: ApplySelf,
		Args:  []string{"--file", "{file_name}", "--pkg", "{package}"},
	}}
	r := &Runner{Stdout: &bytes.Buffer{}, Stderr: &bytes.Buffer{}, Env: append(os.Environ(), "BT_BUILD="+build)}
	if err := RunTools(r, build, []*Package{owner}, PhasePrepare, quiet); err != nil {
		t.Fatal(err)
	}
	journal, _ := os.ReadFile(filepath.Join(build, "journal.txt"))
	got := string(journal)
	for _, want := range []string{"--file", "one.go", "two.go", "--pkg", "app"} {
		if !strings.Contains(got, want) {
			t.Errorf("в журнале нет %q:\n%s", want, got)
		}
	}
	if strings.Contains(got, "{file_name}") {
		t.Errorf("подстановка не выполнена:\n%s", got)
	}
}

func TestEnsureEnvSetupsWhenCheckFails(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("тест использует sh")
	}
	dir := t.TempDir()
	marker := filepath.Join(dir, "ready")
	r := &Runner{Stdout: &bytes.Buffer{}, Stderr: &bytes.Buffer{}, Env: os.Environ()}
	p := Profile{
		CheckEnv: Step{Command: "test -f " + marker + " && echo tool-v1", Result: "tool-v1"},
		SetupEnv: Step{Command: "touch " + marker},
	}
	if err := EnsureEnv(r, p, dir, quiet); err != nil {
		t.Fatalf("EnsureEnv: %v", err)
	}
	if _, err := os.Stat(marker); err != nil {
		t.Fatal("setup_env не выполнен")
	}

	p.SetupEnv = Step{Command: "true"}
	os.Remove(marker)
	if err := EnsureEnv(r, p, dir, quiet); err == nil {
		t.Fatal("ожидалась ошибка: check_env не проходит после setup_env")
	}
}

func TestBuildDistinfoIsDeterministic(t *testing.T) {
	core := fakePackage(t, "core", map[string]string{"source/b.go": "b", "source/a.go": "a"})
	step := Step{Command: "make", Result: "bin/server"}
	first, err := BuildDistinfo("server-1.0.0.pq", "1.0.0", step, []*Package{core})
	if err != nil {
		t.Fatal(err)
	}
	second, _ := BuildDistinfo("server-1.0.0.pq", "1.0.0", step, []*Package{core})
	if !bytes.Equal(first, second) {
		t.Fatal("distinfo недетерминирован")
	}
	if len(first) < 4 || !bytes.Equal(first[:4], []byte{0x28, 0xb5, 0x2f, 0xfd}) {
		t.Fatal("distinfo is not a Zstandard frame")
	}
	other, _ := BuildDistinfo("server-1.0.0.pq", "1.0.0", Step{Command: "make -j8", Result: "bin/server"}, []*Package{core})
	if bytes.Equal(first, other) {
		t.Fatal("смена build-команды должна менять distinfo")
	}
}
