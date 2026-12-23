//go:build cgo || windows

package main

import (
	"bytes"
	"io"
	"math/rand"
	"os"
	"path/filepath"
	"testing"

	"github.com/klauspost/compress/zstd"
	"github.com/winfsp/cgofuse/fuse"
)

func testData(n int) []byte {
	words := []string{"fn ", "let ", "entity", "chunk", " => ", "{}\n"}
	rng := rand.New(rand.NewSource(1))
	var b bytes.Buffer
	for b.Len() < n {
		b.WriteString(words[rng.Intn(len(words))])
	}
	return b.Bytes()[:n]
}

func putFile(t *testing.T, p *pqFS, name string, data []byte) {
	t.Helper()
	rc, h := p.Create(name, fuse.O_WRONLY, 0o644)
	if rc != 0 {
		t.Fatalf("Create %s: %d", name, rc)
	}
	if n := p.Write(name, data, 0, h); n != len(data) {
		t.Fatalf("Write %s: %d", name, n)
	}
	if rc := p.Release(name, h); rc != 0 {
		t.Fatalf("Release %s: %d", name, rc)
	}
}

func getFile(t *testing.T, p *pqFS, name string) []byte {
	t.Helper()
	var st fuse.Stat_t
	if rc := p.Getattr(name, &st, ^uint64(0)); rc != 0 {
		t.Fatalf("Getattr %s: %d", name, rc)
	}
	rc, h := p.Open(name, fuse.O_RDONLY)
	if rc != 0 {
		t.Fatalf("Open %s: %d", name, rc)
	}
	defer p.Release(name, h)
	data := make([]byte, st.Size)
	// Кусками с конца: проверяет произвольный доступ.
	for end := len(data); end > 0; end -= 70000 {
		start := max(0, end-70000)
		if n := p.Read(name, data[start:end], int64(start), h); n != end-start {
			t.Fatalf("Read %s: %d", name, n)
		}
	}
	return data
}

func TestPQStoreKinds(t *testing.T) {
	root := t.TempDir()
	p, err := newPQFS(root, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer p.Close()
	data := testData(1 << 20)

	for name, kind := range map[string]storeKind{
		"lib.rlib": storePacked, "a.json": storePacked, "a.rs": storePacked, "x.dll": storePacked,
		"invoked.timestamp": storeRaw, "noext": storeRaw, ".cargo-lock": storeRaw, "a.pdb": storeMemory,
	} {
		putFile(t, p, "/"+name, data)
		if !bytes.Equal(getFile(t, p, "/"+name), data) {
			t.Fatalf("%s: content differs", name)
		}
		disk, err := os.ReadFile(filepath.Join(root, name))
		switch kind {
		case storeMemory:
			if !os.IsNotExist(err) {
				t.Fatalf("%s reached the disk", name)
			}
		case storeRaw:
			if err != nil || !bytes.Equal(disk, data) {
				t.Fatalf("%s is not stored raw: %v", name, err)
			}
		case storePacked:
			if err != nil || len(disk) >= len(data)/2 {
				t.Fatalf("%s is not compressed: %d bytes, %v", name, len(disk), err)
			}
			// Обычный zstd-декодер читает тот же файл.
			dec, err := zstd.NewReader(bytes.NewReader(disk))
			if err != nil {
				t.Fatal(err)
			}
			plain, err := io.ReadAll(dec)
			dec.Close()
			if err != nil || !bytes.Equal(plain, data) {
				t.Fatalf("%s is not a standard zstd stream: %v", name, err)
			}
		}
	}
}

func TestPQStoreModifyRenameAndUnpack(t *testing.T) {
	root := t.TempDir()
	p, err := newPQFS(root, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer p.Close()
	data := testData(400000)
	putFile(t, p, "/a.rlib", data)
	old, _ := os.Stat(filepath.Join(root, "a.rlib"))

	// Читатель переживает перезапись середины другим дескриптором и переименование.
	_, reader := p.Open("/a.rlib", fuse.O_RDONLY)
	_, writer := p.Open("/a.rlib", fuse.O_RDWR)
	if fi, _ := os.Stat(filepath.Join(root, "a.rlib")); fi.Size() != old.Size() {
		t.Fatal("opening alone must not unpack")
	}
	if n := p.Write("/a.rlib", []byte("PATCH"), 200000, writer); n != 5 {
		t.Fatalf("Write: %d", n)
	}
	copy(data[200000:], "PATCH")
	got := make([]byte, 5)
	if p.Read("/a.rlib", got, 200000, reader) != 5 || string(got) != "PATCH" {
		t.Fatalf("reader sees %q", got)
	}
	if rc := p.Rename("/a.rlib", "/b.rlib"); rc != 0 {
		t.Fatalf("Rename: %d", rc)
	}
	p.Release("/b.rlib", writer)
	p.Release("/b.rlib", reader)
	if !bytes.Equal(getFile(t, p, "/b.rlib"), data) {
		t.Fatal("content differs after rename")
	}

	// Дозапись, обрезка до нуля и переезд pdb между памятью и диском.
	_, h := p.Open("/b.rlib", fuse.O_WRONLY)
	p.Write("/b.rlib", []byte("tail"), -1, h)
	p.Release("/b.rlib", h)
	data = append(data, "tail"...)
	if !bytes.Equal(getFile(t, p, "/b.rlib"), data) {
		t.Fatal("append failed")
	}
	if rc := p.Rename("/b.rlib", "/b.pdb"); rc != 0 || !bytes.Equal(getFile(t, p, "/b.pdb"), data) {
		t.Fatalf("to memory: %d", rc)
	}
	if rc := p.Rename("/b.pdb", "/c.rlib"); rc != 0 || !bytes.Equal(getFile(t, p, "/c.rlib"), data) {
		t.Fatalf("from memory: %d", rc)
	}
	putFile(t, p, "/d.rlib", data)
	if rc := p.Truncate("/d.rlib", 0, ^uint64(0)); rc != 0 || len(getFile(t, p, "/d.rlib")) != 0 {
		t.Fatalf("Truncate: %d", rc)
	}

	// Незакрытый файл сжимается при Close, unpackTree возвращает всё как было.
	_, h = p.Create("/e.rlib", fuse.O_WRONLY, 0o644)
	p.Write("/e.rlib", data, 0, h)
	p.Close()
	if fi, _ := os.Stat(filepath.Join(root, "e.rlib")); fi.Size() >= int64(len(data)) {
		t.Fatal("Close did not compress")
	}
	if err := unpackTree(root); err != nil {
		t.Fatal(err)
	}
	if disk, _ := os.ReadFile(filepath.Join(root, "e.rlib")); !bytes.Equal(disk, data) {
		t.Fatal("unpackTree did not restore the file")
	}
}
