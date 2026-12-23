//go:build cgo || windows

package main

import (
	"os"
	"path/filepath"
	"testing"

	"buildtool/internal/bt"
	"github.com/winfsp/cgofuse/fuse"
)

func TestPQFSUsesArchiveLazilyAndPersistsWrites(t *testing.T) {
	root := t.TempDir()
	readCount := 0
	content := []byte("archive version")
	pkg := &bt.Package{
		ID: "core",
		Entries: []bt.Entry{
			{
				Name: "source/file.txt",
				Size: uint64(len(content)),
				Read: func() ([]byte, error) {
					readCount++
					return append([]byte(nil), content...), nil
				},
			},
		},
	}

	if err := markArchiveOverlay(root, []*bt.Package{pkg}); err != nil {
		t.Fatal(err)
	}
	filesystem, err := newPQFS(root, []*bt.Package{pkg})
	if err != nil {
		t.Fatal(err)
	}
	defer filesystem.Close()

	if readCount != 0 {
		t.Fatalf("archive data was read while mounting: %d reads", readCount)
	}

	rootNames, err := filesystem.dirNames("")
	if err != nil {
		t.Fatal(err)
	}
	foundCore := false
	for _, name := range rootNames {
		if name == "core" {
			foundCore = true
			break
		}
	}
	if !foundCore {
		t.Fatalf("package root is missing from virtual root: %v", rootNames)
	}
	coreNames, err := filesystem.dirNames("core")
	if err != nil {
		t.Fatal(err)
	}
	for _, name := range coreNames {
		if name == pqFSOverlayMarker {
			t.Fatal("internal overlay marker leaked into virtual directory listing")
		}
	}
	var markerStat fuse.Stat_t
	if rc := filesystem.Getattr("/core/"+pqFSOverlayMarker, &markerStat, 0); rc != -fuse.ENOENT {
		t.Fatalf("internal overlay marker Getattr returned %d, want ENOENT", rc)
	}

	var stat fuse.Stat_t
	if rc := filesystem.Getattr("/core/source/file.txt", &stat, 0); rc != 0 {
		t.Fatalf("Getattr returned %d", rc)
	}
	if readCount != 0 {
		t.Fatalf("Getattr decompressed archive data: %d reads", readCount)
	}

	rc, handle := filesystem.Open("/core/source/file.txt", fuse.O_RDONLY)
	if rc != 0 {
		t.Fatalf("Open returned %d", rc)
	}
	data := make([]byte, len(content))
	if n := filesystem.Read("/core/source/file.txt", data, 0, handle); n != len(content) {
		t.Fatalf("Read returned %d bytes, want %d", n, len(content))
	}
	if string(data) != string(content) {
		t.Fatalf("Read returned %q, want %q", data, content)
	}
	if rc := filesystem.Release("/core/source/file.txt", handle); rc != 0 {
		t.Fatalf("Release returned %d", rc)
	}
	if readCount != 1 {
		t.Fatalf("archive file should be decompressed once, got %d reads", readCount)
	}

	replacement := []byte("patched version")
	rc, handle = filesystem.Open("/core/source/file.txt", fuse.O_WRONLY|fuse.O_TRUNC)
	if rc != 0 {
		t.Fatalf("writable Open returned %d", rc)
	}
	if n := filesystem.Write("/core/source/file.txt", replacement, 0, handle); n != len(replacement) {
		t.Fatalf("Write returned %d bytes, want %d", n, len(replacement))
	}
	if rc := filesystem.Release("/core/source/file.txt", handle); rc != 0 {
		t.Fatalf("Release after write returned %d", rc)
	}

	onDisk, err := os.ReadFile(filepath.Join(root, "core", "source", "file.txt"))
	if err != nil {
		t.Fatalf("reading persisted overlay: %v", err)
	}
	if string(onDisk) != string(replacement) {
		t.Fatalf("disk overlay contains %q, want %q", onDisk, replacement)
	}

	rc, handle = filesystem.Open("/core/source/file.txt", fuse.O_RDONLY)
	if rc != 0 {
		t.Fatalf("reopening overlay returned %d", rc)
	}
	readBack := make([]byte, len(replacement))
	if n := filesystem.Read("/core/source/file.txt", readBack, 0, handle); n != len(replacement) {
		t.Fatalf("overlay Read returned %d bytes, want %d", n, len(replacement))
	}
	_ = filesystem.Release("/core/source/file.txt", handle)
	if string(readBack) != string(replacement) {
		t.Fatalf("virtual read returned %q after patch, want %q", readBack, replacement)
	}
}


func TestCleanupArchiveBackingRemovesVFSAndLegacyPackageRoots(t *testing.T) {
	buildDir := t.TempDir()
	for _, root := range []string{"vfs-package", "legacy-package"} {
		dir := filepath.Join(buildDir, root)
		if err := os.MkdirAll(dir, 0o755); err != nil {
			t.Fatal(err)
		}
	}
	if err := os.WriteFile(filepath.Join(buildDir, "vfs-package", pqFSOverlayMarker), []byte("marker"), 0o600); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(buildDir, "legacy-package", bt.ManifestName), []byte("{}"), 0o644); err != nil {
		t.Fatal(err)
	}
	keep := filepath.Join(buildDir, "generated")
	if err := os.MkdirAll(keep, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(keep, "output.txt"), []byte("keep"), 0o644); err != nil {
		t.Fatal(err)
	}

	if err := cleanupArchiveBacking(buildDir); err != nil {
		t.Fatal(err)
	}
	for _, root := range []string{"vfs-package", "legacy-package"} {
		if _, err := os.Stat(filepath.Join(buildDir, root)); !os.IsNotExist(err) {
			t.Fatalf("package root %s still exists after cleanup (err=%v)", root, err)
		}
	}
	if data, err := os.ReadFile(filepath.Join(keep, "output.txt")); err != nil || string(data) != "keep" {
		t.Fatalf("unrelated build output was changed: data=%q err=%v", data, err)
	}
}


func TestPQFSWriteToEndOfFileOffset(t *testing.T) {
	root := t.TempDir()
	pkg := &bt.Package{
		ID: "core",
		Entries: []bt.Entry{{
			Name: "source/file.txt",
			Read: func() ([]byte, error) { return []byte("archive"), nil },
		}},
	}
	if err := markArchiveOverlay(root, []*bt.Package{pkg}); err != nil {
		t.Fatal(err)
	}
	filesystem, err := newPQFS(root, []*bt.Package{pkg})
	if err != nil {
		t.Fatal(err)
	}
	defer filesystem.Close()

	file := filepath.Join(root, "core", "source", "file.txt")
	if err := os.MkdirAll(filepath.Dir(file), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(file, []byte("existing"), 0o644); err != nil {
		t.Fatal(err)
	}

	rc, handle := filesystem.Open("/core/source/file.txt", fuse.O_WRONLY)
	if rc != 0 {
		t.Fatalf("Open returned %d", rc)
	}
	suffix := []byte("-appended")
	if n := filesystem.Write("/core/source/file.txt", suffix, -1, handle); n != len(suffix) {
		t.Fatalf("Write at EOF returned %d, want %d", n, len(suffix))
	}
	if rc := filesystem.Release("/core/source/file.txt", handle); rc != 0 {
		t.Fatalf("Release returned %d", rc)
	}

	got, err := os.ReadFile(file)
	if err != nil {
		t.Fatal(err)
	}
	want := "existing-appended"
	if string(got) != want {
		t.Fatalf("file contains %q, want %q", got, want)
	}

	rc, handle = filesystem.Open("/core/source/file.txt", fuse.O_WRONLY)
	if rc != 0 {
		t.Fatalf("reopen returned %d", rc)
	}
	if got := filesystem.Write("/core/source/file.txt", []byte("bad"), -2, handle); got != -fuse.EINVAL {
		t.Fatalf("Write with invalid offset returned %d, want %d", got, -fuse.EINVAL)
	}
	_ = filesystem.Release("/core/source/file.txt", handle)
}

func TestPQFSRenameAndUnlinkWithOpenHandle(t *testing.T) {
	filesystem, err := newPQFS(t.TempDir(), nil)
	if err != nil {
		t.Fatal(err)
	}
	defer filesystem.Close()

	rc, handle := filesystem.Create("/tmp.rmeta", fuse.O_RDWR, 0o644)
	if rc != 0 {
		t.Fatalf("Create returned %d", rc)
	}
	if n := filesystem.Write("/tmp.rmeta", []byte("data"), 0, handle); n != 4 {
		t.Fatalf("Write returned %d", n)
	}
	if rc := filesystem.Rename("/tmp.rmeta", "/lib.rmeta"); rc != 0 {
		t.Fatalf("Rename with an open handle returned %d", rc)
	}
	if rc := filesystem.Unlink("/lib.rmeta"); rc != 0 {
		t.Fatalf("Unlink with an open handle returned %d", rc)
	}
	_ = filesystem.Release("/lib.rmeta", handle)
}
