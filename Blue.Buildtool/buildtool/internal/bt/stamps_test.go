package bt

import (
	"os"
	"path/filepath"
	"testing"
	"time"
)

func TestStamps(t *testing.T) {
	dir := t.TempDir()
	// build повторяет порядок buildtool: архив, патч, отметки, сохранение.
	build := func(crc uint32, src, patched string) (file, lib time.Time) {
		t.Helper()
		time.Sleep(time.Millisecond)
		read := func() ([]byte, error) { return []byte(src), nil }
		entries := []Entry{{Name: "source/lib.rs", CRC: crc, Read: read}}
		if patched != "" {
			entries = append(entries, Entry{Name: "diff/lib.rs.diff"})
		}
		pkgs := []*Package{{ID: "core", Entries: entries}}
		s := LoadStamps(dir)
		times, err := s.Packages(pkgs)
		if err != nil {
			t.Fatal(err)
		}
		if patched != "" {
			target := filepath.Join(dir, "core", "source", "lib.rs")
			os.MkdirAll(filepath.Dir(target), 0o755)
			os.WriteFile(target, []byte(patched), 0o644)
			p, err := s.Patched(dir, pkgs)
			if err != nil {
				t.Fatal(err)
			}
			for k, v := range p {
				times[k] = v
			}
		}
		if err := s.Save(); err != nil {
			t.Fatal(err)
		}
		return times["core/source/lib.rs"], times["core/source"]
	}
	same := func(what string, want, got time.Time) {
		t.Helper()
		if !want.Equal(got) {
			t.Errorf("%s: mtime changed", what)
		}
	}
	newer := func(what string, prev, got time.Time) {
		t.Helper()
		if !got.After(prev) {
			t.Errorf("%s: mtime is not newer", what)
		}
	}

	a, d := build(1, "a", "")
	a2, d2 := build(1, "a", "")
	same("unchanged", a, a2)
	same("unchanged dir", d, d2)
	repacked, _ := build(2, "a", "") // другой словарь zstd: CRC новый, текст прежний
	same("repacked", a, repacked)
	b, _ := build(3, "b", "")
	newer("changed", a, b)
	back, _ := build(1, "a", "")
	newer("rollback", b, back)
	p, _ := build(1, "a", "patched")
	newer("patch added", back, p)
	p2, _ := build(1, "a", "patched")
	same("patched again", p, p2)
	removed, _ := build(1, "a", "")
	newer("patch removed", p, removed)
}
