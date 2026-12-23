//go:build cgo || windows

package main

import (
	"testing"
	"time"

	"buildtool/internal/bt"

	"github.com/winfsp/cgofuse/fuse"
)

// Отметка видна сборке, пока файл не изменён.
func TestPinnedMTime(t *testing.T) {
	read := func() ([]byte, error) { return []byte("x"), nil }
	p, err := newPQFS(t.TempDir(), []*bt.Package{{ID: "core", Entries: []bt.Entry{{Name: "source/a.rs", Size: 1, Read: read}}}})
	if err != nil {
		t.Fatal(err)
	}
	defer p.Close()

	want := time.Unix(1_700_000_000, 0)
	p.pin(map[string]time.Time{"core/source/a.rs": want, "core/source": want})
	mtime := func(name string) int64 {
		t.Helper()
		var st fuse.Stat_t
		if rc := p.Getattr(name, &st, 0); rc != 0 {
			t.Fatalf("getattr %s: %d", name, rc)
		}
		return st.Mtim.Sec
	}
	for _, name := range []string{"/core/source/a.rs", "/core/source"} {
		if got := mtime(name); got != want.Unix() {
			t.Errorf("%s: mtime %d, want %d", name, got, want.Unix())
		}
	}

	rc, fh := p.Open("/core/source/a.rs", fuse.O_WRONLY)
	if rc != 0 {
		t.Fatalf("open: %d", rc)
	}
	p.Write("/core/source/a.rs", []byte("y"), 0, fh)
	p.Release("/core/source/a.rs", fh)
	if got := mtime("/core/source/a.rs"); got <= want.Unix() {
		t.Errorf("after write: mtime %d is not newer", got)
	}
}
