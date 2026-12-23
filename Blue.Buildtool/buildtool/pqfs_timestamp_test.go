//go:build cgo || windows

package main

import (
	"os"
	"path/filepath"
	"testing"
	"time"

	"buildtool/internal/bt"

	"github.com/winfsp/cgofuse/fuse"
)

func TestPQFSPinnedTimestampOverridesOverlayAttributes(t *testing.T) {
	root := t.TempDir()
	target := filepath.Join(root, "core", "source", "file.rs")
	if err := os.MkdirAll(filepath.Dir(target), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(target, []byte("patched"), 0o644); err != nil {
		t.Fatal(err)
	}

	filesystem, err := newPQFS(root, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer filesystem.Close()

	want := time.Unix(1_700_000_123, 456_000_000)
	filesystem.pin(map[string]time.Time{"core/source/file.rs": want})

	var stat fuse.Stat_t
	if rc := filesystem.Getattr("/core/source/file.rs", &stat, 0); rc != 0 {
		t.Fatalf("Getattr returned %d", rc)
	}
	for name, got := range map[string]time.Time{
		"mtime":      stat.Mtim.Time(),
		"ctime":      stat.Ctim.Time(),
		"birth time": stat.Birthtim.Time(),
	} {
		if !got.Equal(want) {
			t.Errorf("%s = %s, want %s", name, got, want)
		}
	}
}

func TestDiffCreationTimeUsesLaterSourceOrDiffTime(t *testing.T) {
	workDir := t.TempDir()
	target := filepath.Join(workDir, "core", "source", "file.rs")
	if err := os.MkdirAll(filepath.Dir(target), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(target, []byte("source"), 0o644); err != nil {
		t.Fatal(err)
	}

	sourceTime := time.Now().Add(-2 * time.Hour).Truncate(time.Second)
	if err := os.Chtimes(target, sourceTime, sourceTime); err != nil {
		t.Fatal(err)
	}
	if err := bt.SetFileCreationTime(target, sourceTime); err != nil {
		t.Fatal(err)
	}
	diffTime := sourceTime.Add(time.Hour)
	pkg := &bt.Package{
		ID:        "core",
		Timestamp: diffTime,
		Entries:   []bt.Entry{{Name: "diff/file.rs.diff"}},
	}

	times, err := diffCreationTimes(workDir, []*bt.Package{pkg})
	if err != nil {
		t.Fatal(err)
	}
	key := "core/source/file.rs"
	if got := times[key]; !got.Equal(diffTime) {
		t.Fatalf("diff time won: got %s, want %s", got, diffTime)
	}

	pkg.Timestamp = sourceTime.Add(-time.Hour)
	times, err = diffCreationTimes(workDir, []*bt.Package{pkg})
	if err != nil {
		t.Fatal(err)
	}
	if got := times[key]; !got.Equal(sourceTime) {
		t.Fatalf("source time should win: got %s, want %s", got, sourceTime)
	}
}
