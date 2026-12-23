package packq

import (
	"bytes"
	"encoding/binary"
	"errors"
	"fmt"
	"hash/crc32"
	"math/rand"
	"os"
	"path/filepath"
	"reflect"
	"testing"
	"time"
)

func tmpArchive(t *testing.T) string {
	t.Helper()
	return filepath.Join(t.TempDir(), "test.pq")
}

func sampleFiles(t *testing.T) ([]WFileEntry, map[string][]byte) {
	t.Helper()
	rnd := rand.New(rand.NewSource(1))
	random := make([]byte, 300_000)
	rnd.Read(random)
	text := bytes.Repeat([]byte("hello packq, the quick brown fox jumps over the lazy dog\n"), 5000)

	want := map[string][]byte{
		"empty.txt":  {},
		"small.txt":  []byte("hi"),
		"random.bin": random,
		"text.txt":   text,
	}
	files := []WFileEntry{
		{Name: "empty.txt", Data: &[]byte{}},
		{Name: "nil.txt", Data: nil},
		{Name: "small.txt", Data: &[]byte{'h', 'i'}},
		{Name: "random.bin", Data: &random},
		{Name: "text.txt", Data: &text},
	}
	want["nil.txt"] = []byte{}
	return files, want
}

func checkFiles(t *testing.T, pq PackQ, files []WFileEntry, want map[string][]byte) {
	t.Helper()
	if len(pq.Files) != len(files) {
		t.Fatalf("файлов: got %d, want %d", len(pq.Files), len(files))
	}
	for i, fe := range pq.Files {
		if fe.Name != files[i].Name {
			t.Errorf("имя[%d]: got %q, want %q", i, fe.Name, files[i].Name)
		}
		got, err := fe.Read()
		if err != nil {
			t.Fatalf("Read(%q): %v", fe.Name, err)
		}
		if !bytes.Equal(got, want[fe.Name]) {
			t.Fatalf("Read(%q): содержимое не совпало (len %d, want %d)", fe.Name, len(got), len(want[fe.Name]))
		}
	}
}

func TestTimestampRoundTrip(t *testing.T) {
	path := tmpArchive(t)
	want := int64(1_765_000_000_123_456_789)
	if err := WritePQ(path, MetaData{Timestamp: want}, nil); err != nil {
		t.Fatalf("WritePQ: %v", err)
	}
	pq, err := ReadPQ(path)
	if err != nil {
		t.Fatalf("ReadPQ: %v", err)
	}
	if pq.Meta.Timestamp != want {
		t.Fatalf("timestamp: got %d, want %d", pq.Meta.Timestamp, want)
	}
}

func TestWritePQSetsTimestampWhenMissing(t *testing.T) {
	path := tmpArchive(t)
	before := time.Now().UnixNano()
	if err := WritePQ(path, MetaData{}, nil); err != nil {
		t.Fatalf("WritePQ: %v", err)
	}
	after := time.Now().UnixNano()
	pq, err := ReadPQ(path)
	if err != nil {
		t.Fatalf("ReadPQ: %v", err)
	}
	if pq.Meta.Timestamp < before || pq.Meta.Timestamp > after {
		t.Fatalf("timestamp %d outside [%d, %d]", pq.Meta.Timestamp, before, after)
	}
}

func TestRoundTripNoDict(t *testing.T) {
	path := tmpArchive(t)
	files, want := sampleFiles(t)
	meta := MetaData{
		Name:     "my-pack",
		Owner:    "owner",
		Priority: 7,
		Tags:     map[string]string{"env": "prod", "k": "", "": "v"},
	}

	if err := WritePQ(path, meta, files); err != nil {
		t.Fatalf("WritePQ: %v", err)
	}
	pq, err := ReadPQ(path)
	if err != nil {
		t.Fatalf("ReadPQ: %v", err)
	}

	if pq.Meta.Name != meta.Name || pq.Meta.Owner != meta.Owner || pq.Meta.Priority != meta.Priority {
		t.Errorf("meta: got %+v", pq.Meta)
	}
	if !reflect.DeepEqual(pq.Meta.Tags, meta.Tags) {
		t.Errorf("tags: got %v, want %v", pq.Meta.Tags, meta.Tags)
	}
	if pq.Meta.CompressionDict != nil {
		t.Errorf("словарь должен быть nil")
	}
	checkFiles(t, pq, files, want)
}

// manySimilarFiles даёт достаточно однотипных файлов, чтобы словарь построился.
func manySimilarFiles(n int) ([]WFileEntry, map[string][]byte) {
	files := make([]WFileEntry, 0, n)
	want := make(map[string][]byte, n)
	for i := 0; i < n; i++ {
		name := fmt.Sprintf("rec-%03d.txt", i)
		data := []byte(fmt.Sprintf("record %d: hello packq, the quick brown fox jumps over the lazy dog %d\n", i, i*i))
		data = bytes.Repeat(data, 20)
		files = append(files, WFileEntry{Name: name, Data: &data})
		want[name] = data
	}
	return files, want
}

func TestDictGeneratedFromFiles(t *testing.T) {
	path := tmpArchive(t)
	files, want := manySimilarFiles(40)

	// Словарь, переданный аргументом, должен игнорироваться.
	bogus := []byte("this is not used")
	if err := WritePQ(path, MetaData{Name: "dicted", CompressionDict: &bogus}, files); err != nil {
		t.Fatalf("WritePQ: %v", err)
	}
	pq, err := ReadPQ(path)
	if err != nil {
		t.Fatalf("ReadPQ: %v", err)
	}
	if pq.Meta.CompressionDict == nil || len(*pq.Meta.CompressionDict) == 0 {
		t.Fatalf("словарь не сгенерирован")
	}
	if bytes.Equal(*pq.Meta.CompressionDict, bogus) {
		t.Fatalf("словарь из аргумента не должен попадать в архив")
	}
	if pq.Meta.CompressionDictSummChecksumm != crc32.ChecksumIEEE(*pq.Meta.CompressionDict) {
		t.Errorf("чексумма словаря не совпала")
	}
	checkFiles(t, pq, files, want)
}

func TestNoDictForFewFiles(t *testing.T) {
	path := tmpArchive(t)
	files, _ := sampleFiles(t) // 5 записей, словарь не строится
	bogus := []byte("ignored")
	if err := WritePQ(path, MetaData{CompressionDict: &bogus}, files); err != nil {
		t.Fatalf("WritePQ: %v", err)
	}
	pq, err := ReadPQ(path)
	if err != nil {
		t.Fatalf("ReadPQ: %v", err)
	}
	if pq.Meta.CompressionDict != nil {
		t.Fatalf("при малом числе файлов словарь должен быть nil")
	}
}

func TestEmptyMetaAndNoFiles(t *testing.T) {
	path := tmpArchive(t)
	if err := WritePQ(path, MetaData{}, nil); err != nil {
		t.Fatalf("WritePQ: %v", err)
	}
	pq, err := ReadPQ(path)
	if err != nil {
		t.Fatalf("ReadPQ: %v", err)
	}
	if len(pq.Files) != 0 {
		t.Errorf("ожидали 0 файлов, получили %d", len(pq.Files))
	}
	if pq.Meta.Name != "" || pq.Meta.Owner != "" || pq.Meta.Priority != 0 ||
		pq.Meta.CompressionDict != nil || pq.Meta.Tags != nil {
		t.Errorf("ожидали пустые метаданные, получили %+v", pq.Meta)
	}
}

// Присутствие пустого словаря (non-nil указатель) сохраняется на уровне protobuf.
func TestEmptyDictPresenceWire(t *testing.T) {
	empty := []byte{}
	in := PackQ{Meta: MetaData{CompressionDict: &empty}}
	var out PackQ
	if err := unmarshalPackQ(marshalPackQ(&in), &out); err != nil {
		t.Fatalf("unmarshal: %v", err)
	}
	if out.Meta.CompressionDict == nil {
		t.Fatalf("присутствие пустого словаря потеряно")
	}
	if len(*out.Meta.CompressionDict) != 0 {
		t.Fatalf("словарь должен быть пустым")
	}
}

func TestHeaderLayout(t *testing.T) {
	path := tmpArchive(t)
	files, _ := sampleFiles(t)
	if err := WritePQ(path, MetaData{Name: "x"}, files); err != nil {
		t.Fatalf("WritePQ: %v", err)
	}
	raw, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	w := binary.BigEndian.Uint32(raw[0:4])
	if w>>28 != 0b1101 {
		t.Fatalf("контрольное значение: %04b", w>>28)
	}
	compLen := uint64(w & (1<<28 - 1))
	rawLen := uint64(binary.BigEndian.Uint32(raw[4:8]))
	sum := binary.BigEndian.Uint32(raw[8:12])

	metaZ := raw[headerSize : headerSize+compLen]
	if crc32.ChecksumIEEE(metaZ) != sum {
		t.Fatalf("чексумма структуры не совпала")
	}
	dataStart := headerSize + compLen
	pqRaw, err := zstdDecode(metaZ, rawLen)
	if err != nil {
		t.Fatal(err)
	}
	var pq PackQ
	if err := unmarshalPackQ(pqRaw, &pq); err != nil {
		t.Fatal(err)
	}
	last := pq.Files[len(pq.Files)-1]
	if uint64(len(raw)) != dataStart+last.Offset+last.Length {
		t.Errorf("размер файла %d, ожидали %d", len(raw), dataStart+last.Offset+last.Length)
	}
}

func TestBadMagic(t *testing.T) {
	path := tmpArchive(t)
	if err := WritePQ(path, MetaData{}, nil); err != nil {
		t.Fatal(err)
	}
	raw, _ := os.ReadFile(path)
	raw[0] = 0x00
	_ = os.WriteFile(path, raw, 0o644)
	if _, err := ReadPQ(path); !errors.Is(err, ErrBadMagic) {
		t.Fatalf("ожидали ErrBadMagic, получили %v", err)
	}
}

func TestCorruptedMetaDetected(t *testing.T) {
	path := tmpArchive(t)
	files, _ := sampleFiles(t)
	if err := WritePQ(path, MetaData{Name: "m"}, files); err != nil {
		t.Fatal(err)
	}
	raw, _ := os.ReadFile(path)
	raw[headerSize+2] ^= 0xFF
	_ = os.WriteFile(path, raw, 0o644)
	if _, err := ReadPQ(path); !errors.Is(err, ErrChecksum) {
		t.Fatalf("ожидали ErrChecksum, получили %v", err)
	}
}

func TestCorruptedDataDetected(t *testing.T) {
	path := tmpArchive(t)
	files, _ := sampleFiles(t)
	if err := WritePQ(path, MetaData{}, files); err != nil {
		t.Fatal(err)
	}
	pq, err := ReadPQ(path)
	if err != nil {
		t.Fatal(err)
	}
	target := pq.Files[3] // random.bin
	raw, _ := os.ReadFile(path)
	raw[headerSize+binaryLen(t, path)+int(target.Offset)+1] ^= 0xFF
	_ = os.WriteFile(path, raw, 0o644)

	pq, err = ReadPQ(path)
	if err != nil {
		t.Fatalf("ReadPQ: %v", err)
	}
	if _, err := pq.Files[3].Read(); !errors.Is(err, ErrChecksum) {
		t.Fatalf("ожидали ErrChecksum при чтении файла, получили %v", err)
	}
	// Соседний файл не задет.
	if _, err := pq.Files[4].Read(); err != nil {
		t.Fatalf("соседний файл: %v", err)
	}
}

// binaryLen возвращает длину сжатой структуры PackQ из заголовка.
func binaryLen(t *testing.T, path string) int {
	t.Helper()
	raw, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	return int(binary.BigEndian.Uint32(raw[0:4]) & (1<<28 - 1))
}

func TestUnboundEntry(t *testing.T) {
	if _, err := (FileEntry{Name: "x"}).Read(); !errors.Is(err, ErrNotBound) {
		t.Fatalf("ожидали ErrNotBound, получили %v", err)
	}
}

func TestWriteReplacesExistingAtomically(t *testing.T) {
	path := tmpArchive(t)
	if err := os.WriteFile(path, []byte("old"), 0o644); err != nil {
		t.Fatal(err)
	}
	files, want := sampleFiles(t)
	if err := WritePQ(path, MetaData{Name: "new"}, files); err != nil {
		t.Fatal(err)
	}
	pq, err := ReadPQ(path)
	if err != nil {
		t.Fatal(err)
	}
	checkFiles(t, pq, files, want)

	// Временные файлы не должны оставаться в каталоге.
	entries, _ := os.ReadDir(filepath.Dir(path))
	for _, e := range entries {
		if e.Name() != filepath.Base(path) {
			t.Errorf("остался лишний файл: %s", e.Name())
		}
	}
}
