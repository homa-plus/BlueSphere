// Package packq — контейнер PackQ: набор файлов, каждый из которых сжат zstd,
// плюс метаданные архива. Метаданные сериализуются в protobuf-формат.
//
// Формат файла:
//
//	[заголовок, 12 байт, big-endian]
//	    байты 0..3  — старшие 4 бита = 0b1101 (контроль), младшие 28 бит = длина сжатой структуры PackQ
//	    байты 4..7  — длина распакованной структуры PackQ (32 бита)
//	    байты 8..11 — crc32 (IEEE) сжатой структуры PackQ (32 бита)
//	[сжатая структура PackQ: protobuf → zstd, длина из заголовка]
//	[основной блок данных: сжатые файлы подряд, FileEntry.Offset — относительно начала блока]
//
// Читается только заголовок и структура PackQ. Данные файлов читаются по запросу
// (FileEntry.Read), каждый файл — отдельным ReadAt, весь архив в память не грузится.
package packq

import (
	"bufio"
	"encoding/binary"
	"errors"
	"fmt"
	"hash/crc32"
	"io"
	"maps"
	"math"
	"os"
	"path/filepath"
	"slices"
	"time"

	"github.com/klauspost/compress/dict"
	"github.com/klauspost/compress/zstd"
	"google.golang.org/protobuf/encoding/protowire"
)

// Ошибки формата.
var (
	ErrBadMagic = errors.New("packq: invalid header magic value")
	ErrChecksum = errors.New("packq: checksum mismatch")
	ErrCorrupt  = errors.New("packq: corrupted data")
	ErrNotBound = errors.New("packq: entry is not bound to an archive (obtain it through ReadPQ)")
	ErrTooLarge = errors.New("packq: metadata structure does not fit in the header fields")
)

const (
	headerSize    = 12
	headerMagic   = 0b1101    // контрольное значение, старшие 4 бита первого слова
	maxMetaZLen   = 1<<28 - 1 // сжатая структура PackQ: 28 бит
	maxMetaRawLen = 1<<32 - 1 // распакованная структура PackQ: 32 бита
	ioBufSize     = 1 << 20   // буфер при копировании блока данных

	dictMaxSize     = 110 << 10 // стандартный максимум zstd-словаря
	dictSampleLimit = 64 << 10  // с каждого файла берётся не больше такого префикса
	dictMinSamples  = 4         // меньше непустых файлов — словарь не строится
)

// PackQ — содержимое архива (то, что лежит в сжатой protobuf-структуре).
type PackQ struct {
	Files []FileEntry
	Meta  MetaData // любое поле может быть пустым
}

// MetaData — метаданные архива. Любое поле может быть пустым.
type MetaData struct {
	Name      string
	Owner     string
	Priority  uint
	Timestamp int64 // время создания пакета, Unix nanoseconds; 0 только для старых архивов
	// CompressionDict — zstd-словарь, которым сжаты файлы. Генерируется WritePQ из файлов;
	// значение из аргумента игнорируется. nil — словаря нет.
	CompressionDict *[]byte
	// CompressionDictSummChecksumm — crc32.ChecksumIEEE от CompressionDict.
	// При записи вычисляется автоматически.
	CompressionDictSummChecksumm uint32
	Tags                         map[string]string
}

// FileEntry — запись о файле в архиве.
type FileEntry struct {
	Name               string
	Length             uint64 // размер сжатых данных в блоке
	UncompressedLength uint64
	Offset             uint64 // смещение сжатых данных относительно начала блока данных
	Checksumm          uint32 // crc32.ChecksumIEEE от сжатых данных

	arc *archive // не сериализуется, проставляется в ReadPQ
}

// WFileEntry — файл для записи в архив.
type WFileEntry struct {
	Name string
	Data *[]byte // nil трактуется как пустой файл
}

// archive — всё, что нужно FileEntry.Read, чтобы достать данные из файла.
type archive struct {
	path      string
	dataStart uint64        // абсолютное смещение блока данных в файле
	dec       *zstd.Decoder // DecodeAll безопасен для параллельного вызова
}

// Read читает сжатые байты этой записи из архива и возвращает распакованные данные.
// Читается только диапазон записи; проверяются crc32 и размер после распаковки.
func (inst FileEntry) Read() ([]byte, error) {
	if inst.arc == nil {
		return nil, ErrNotBound
	}
	if inst.Length > math.MaxInt {
		return nil, ErrTooLarge
	}

	f, err := os.Open(inst.arc.path)
	if err != nil {
		return nil, err
	}
	defer f.Close()

	comp := make([]byte, inst.Length)
	if _, err := f.ReadAt(comp, int64(inst.arc.dataStart+inst.Offset)); err != nil {
		return nil, fmt.Errorf("packq: reading %q: %w", inst.Name, err)
	}
	if crc32.ChecksumIEEE(comp) != inst.Checksumm {
		return nil, fmt.Errorf("packq: file %q: %w", inst.Name, ErrChecksum)
	}

	raw, err := inst.arc.dec.DecodeAll(comp, nil)
	if err != nil {
		return nil, fmt.Errorf("packq: decompressing %q: %w", inst.Name, err)
	}
	if uint64(len(raw)) != inst.UncompressedLength {
		return nil, fmt.Errorf("packq: file %q: %w", inst.Name, ErrCorrupt)
	}
	return raw, nil
}

// ReadPQ открывает архив и читает только его структуру PackQ.
// Данные файлов не читаются; их достают через FileEntry.Read.
func ReadPQ(path string) (PackQ, error) {
	f, err := os.Open(path)
	if err != nil {
		return PackQ{}, err
	}
	defer f.Close()

	var hdr [headerSize]byte
	if _, err := io.ReadFull(f, hdr[:]); err != nil {
		return PackQ{}, fmt.Errorf("packq: header: %w", err)
	}
	compLen, rawLen, sum, err := decodeHeader(hdr)
	if err != nil {
		return PackQ{}, err
	}

	metaZ := make([]byte, compLen)
	if _, err := io.ReadFull(f, metaZ); err != nil {
		return PackQ{}, fmt.Errorf("packq: PackQ structure: %w", err)
	}
	if crc32.ChecksumIEEE(metaZ) != sum {
		return PackQ{}, fmt.Errorf("packq: PackQ structure: %w", ErrChecksum)
	}

	raw, err := zstdDecode(metaZ, rawLen)
	if err != nil {
		return PackQ{}, err
	}

	var pq PackQ
	if err := unmarshalPackQ(raw, &pq); err != nil {
		return PackQ{}, err
	}

	if d := pq.Meta.CompressionDict; d != nil && crc32.ChecksumIEEE(*d) != pq.Meta.CompressionDictSummChecksumm {
		return PackQ{}, fmt.Errorf("packq: dictionary: %w", ErrChecksum)
	}
	dec, err := newDataDecoder(pq.Meta.CompressionDict)
	if err != nil {
		return PackQ{}, fmt.Errorf("packq: compression dictionary: %w", err)
	}

	arc := &archive{
		path:      path,
		dataStart: headerSize + compLen,
		dec:       dec,
	}
	for i := range pq.Files {
		pq.Files[i].arc = arc
	}
	return pq, nil
}

// buildDictionary строит zstd-словарь по префиксам непустых файлов.
// Возвращает nil, если словарь строить не из чего (мало файлов) или построение не удалось
// из-за вырожденных входных данных: тогда файлы сжимаются без словаря.
func buildDictionary(files []WFileEntry) (d *[]byte, err error) {
	var samples [][]byte
	for _, wf := range files {
		if wf.Data == nil || len(*wf.Data) == 0 {
			continue
		}
		s := *wf.Data
		if len(s) > dictSampleLimit {
			s = s[:dictSampleLimit]
		}
		samples = append(samples, s)
	}
	if len(samples) < dictMinSamples {
		return nil, nil
	}

	defer func() {
		// dict.BuildZstdDict паникует на некоторых вырожденных входах; это значит «без словаря».
		if r := recover(); r != nil {
			d, err = nil, nil
		}
	}()
	raw, err := dict.BuildZstdDict(samples, dict.Options{MaxDictSize: dictMaxSize, HashBytes: 6})
	if err != nil {
		return nil, fmt.Errorf("packq: building dictionary: %w", err)
	}
	if len(raw) == 0 {
		return nil, nil
	}
	return &raw, nil
}

// WritePQ упаковывает файлы и метаданные в архив по пути path.
// Словарь сжатия строится из переданных файлов перед записью; поле meta.CompressionDict
// на входе игнорируется и заполняется сгенерированным словарём (или остаётся nil).
// Сжатые файлы пишутся во временный файл рядом с целью, затем собирается итоговый файл
// (заголовок, структура, блок данных) и атомарно переименовывается в path.
func WritePQ(path string, meta MetaData, files []WFileEntry) (err error) {
	if meta.Timestamp == 0 {
		meta.Timestamp = time.Now().UnixNano()
	}
	dir := filepath.Dir(path)

	// Словарь никогда не приходит аргументом: строим его по данным и только потом пишем.
	meta.CompressionDict, err = buildDictionary(files)
	if err != nil {
		return err
	}

	var encOpts []zstd.EOption

	if d := meta.CompressionDict; d != nil {
		meta.CompressionDictSummChecksumm = crc32.ChecksumIEEE(*d)
		encOpts = append(encOpts, zstd.WithEncoderDict(*d), zstd.WithEncoderLevel(2))
	} else {
		meta.CompressionDictSummChecksumm = 0
	}

	enc, err := zstd.NewWriter(nil, encOpts...)
	if err != nil {
		return fmt.Errorf("packq: compression dictionary: %w", err)
	}
	defer enc.Close()

	// 1. Сжимаем файлы по одному во временный блок данных.
	data, err := os.CreateTemp(dir, ".packq-data-*")
	if err != nil {
		return err
	}
	defer func() {
		data.Close()
		os.Remove(data.Name())
	}()

	bw := bufio.NewWriterSize(data, ioBufSize)
	entries := make([]FileEntry, 0, len(files))
	var off uint64
	for _, wf := range files {
		var raw []byte
		if wf.Data != nil {
			raw = *wf.Data
		}
		comp := enc.EncodeAll(raw, nil)
		if _, err := bw.Write(comp); err != nil {
			return err
		}
		entries = append(entries, FileEntry{
			Name:               wf.Name,
			Length:             uint64(len(comp)),
			UncompressedLength: uint64(len(raw)),
			Offset:             off,
			Checksumm:          crc32.ChecksumIEEE(comp),
		})
		off += uint64(len(comp))
	}
	if err := bw.Flush(); err != nil {
		return err
	}

	// 2. Сериализуем и сжимаем структуру PackQ (без словаря — он внутри неё).
	raw := marshalPackQ(&PackQ{Files: entries, Meta: meta})
	if uint64(len(raw)) > maxMetaRawLen {
		return ErrTooLarge
	}
	metaZ, err := zstdEncode(raw)
	if err != nil {
		return err
	}
	if len(metaZ) > maxMetaZLen {
		return ErrTooLarge
	}
	hdr := encodeHeader(uint64(len(metaZ)), uint64(len(raw)), crc32.ChecksumIEEE(metaZ))

	// 3. Собираем итоговый файл во временном файле и переименовываем.
	out, err := os.CreateTemp(dir, ".packq-out-*")
	if err != nil {
		return err
	}
	defer func() {
		if err != nil {
			out.Close()
			os.Remove(out.Name())
		}
	}()

	if err = writeArchive(out, hdr, metaZ, data); err != nil {
		return err
	}
	if err = out.Close(); err != nil {
		return err
	}
	if err = os.Chmod(out.Name(), 0o644); err != nil {
		return err
	}
	return os.Rename(out.Name(), path)
}

func writeArchive(out *os.File, hdr [headerSize]byte, metaZ []byte, data *os.File) error {
	if _, err := out.Write(hdr[:]); err != nil {
		return err
	}
	if _, err := out.Write(metaZ); err != nil {
		return err
	}
	if _, err := data.Seek(0, io.SeekStart); err != nil {
		return err
	}
	_, err := io.CopyBuffer(out, data, make([]byte, ioBufSize))
	return err
}

// ---------- заголовок ----------

func encodeHeader(compLen, rawLen uint64, sum uint32) [headerSize]byte {
	var h [headerSize]byte
	binary.BigEndian.PutUint32(h[0:4], headerMagic<<28|uint32(compLen))
	binary.BigEndian.PutUint32(h[4:8], uint32(rawLen))
	binary.BigEndian.PutUint32(h[8:12], sum)
	return h
}

func decodeHeader(h [headerSize]byte) (compLen, rawLen uint64, sum uint32, err error) {
	w := binary.BigEndian.Uint32(h[0:4])
	if w>>28 != headerMagic {
		return 0, 0, 0, ErrBadMagic
	}
	compLen = uint64(w & (1<<28 - 1))
	rawLen = uint64(binary.BigEndian.Uint32(h[4:8]))
	sum = binary.BigEndian.Uint32(h[8:12])
	return compLen, rawLen, sum, nil
}

// ---------- zstd ----------

func zstdEncode(src []byte) ([]byte, error) {
	enc, err := zstd.NewWriter(nil)
	if err != nil {
		return nil, err
	}
	defer enc.Close()
	return enc.EncodeAll(src, nil), nil
}

func zstdDecode(src []byte, wantLen uint64) ([]byte, error) {
	dec, err := zstd.NewReader(nil)
	if err != nil {
		return nil, err
	}
	defer dec.Close()

	out, err := dec.DecodeAll(src, nil)
	if err != nil {
		return nil, fmt.Errorf("packq: decompressing PackQ structure: %w", err)
	}
	if uint64(len(out)) != wantLen {
		return nil, fmt.Errorf("packq: PackQ structure: %w", ErrCorrupt)
	}
	return out, nil
}

func newDataDecoder(d *[]byte) (*zstd.Decoder, error) {
	var opts []zstd.DOption
	if d != nil && len(*d) > 0 {
		opts = append(opts, zstd.WithDecoderDicts(*d))
	}
	return zstd.NewReader(nil, opts...)
}

// ---------- protobuf ----------
//
// Схема (см. packq.proto). Пустые скалярные поля не кодируются (как в proto3),
// CompressionDict кодируется по наличию указателя (proto3 optional).

const (
	fPackQFiles protowire.Number = 1
	fPackQMeta  protowire.Number = 2

	fMetaName     protowire.Number = 1
	fMetaOwner    protowire.Number = 2
	fMetaPriority protowire.Number = 3
	fMetaDict     protowire.Number = 4
	fMetaDictSum  protowire.Number = 5
	fMetaTags      protowire.Number = 6
	fMetaTimestamp protowire.Number = 7

	fMapKey   protowire.Number = 1
	fMapValue protowire.Number = 2

	fFileName     protowire.Number = 1
	fFileLength   protowire.Number = 2
	fFileUncomp   protowire.Number = 3
	fFileOffset   protowire.Number = 4
	fFileChecksum protowire.Number = 5
)

func marshalPackQ(pq *PackQ) []byte {
	var b []byte
	for i := range pq.Files {
		b = appendBytesField(b, fPackQFiles, marshalFileEntry(&pq.Files[i]))
	}
	b = appendBytesField(b, fPackQMeta, marshalMeta(&pq.Meta))
	return b
}

func marshalFileEntry(fe *FileEntry) []byte {
	var b []byte
	b = appendString(b, fFileName, fe.Name)
	b = appendVarint(b, fFileLength, fe.Length)
	b = appendVarint(b, fFileUncomp, fe.UncompressedLength)
	b = appendVarint(b, fFileOffset, fe.Offset)
	b = appendVarint(b, fFileChecksum, uint64(fe.Checksumm))
	return b
}

func marshalMeta(m *MetaData) []byte {
	var b []byte
	b = appendString(b, fMetaName, m.Name)
	b = appendString(b, fMetaOwner, m.Owner)
	b = appendVarint(b, fMetaPriority, uint64(m.Priority))
	b = appendVarint(b, fMetaTimestamp, uint64(m.Timestamp))
	if m.CompressionDict != nil {
		b = appendBytesField(b, fMetaDict, *m.CompressionDict)
	}
	b = appendVarint(b, fMetaDictSum, uint64(m.CompressionDictSummChecksumm))
	// Ключи в отсортированном порядке — детерминированный вывод.
	for _, k := range slices.Sorted(maps.Keys(m.Tags)) {
		var e []byte
		e = appendString(e, fMapKey, k)
		e = appendString(e, fMapValue, m.Tags[k])
		b = appendBytesField(b, fMetaTags, e)
	}
	return b
}

func appendString(b []byte, num protowire.Number, s string) []byte {
	if s == "" {
		return b
	}
	b = protowire.AppendTag(b, num, protowire.BytesType)
	return protowire.AppendString(b, s)
}

func appendVarint(b []byte, num protowire.Number, v uint64) []byte {
	if v == 0 {
		return b
	}
	b = protowire.AppendTag(b, num, protowire.VarintType)
	return protowire.AppendVarint(b, v)
}

func appendBytesField(b []byte, num protowire.Number, v []byte) []byte {
	b = protowire.AppendTag(b, num, protowire.BytesType)
	return protowire.AppendBytes(b, v)
}

func unmarshalPackQ(b []byte, pq *PackQ) error {
	for len(b) > 0 {
		num, typ, val, rest, err := nextField(b)
		if err != nil {
			return err
		}
		b = rest
		if typ != protowire.BytesType {
			continue // неизвестные/несовпадающие поля пропускаем
		}
		switch num {
		case fPackQFiles:
			v, err := asBytes(val)
			if err != nil {
				return err
			}
			fe, err := unmarshalFileEntry(v)
			if err != nil {
				return err
			}
			pq.Files = append(pq.Files, fe)
		case fPackQMeta:
			v, err := asBytes(val)
			if err != nil {
				return err
			}
			if err := unmarshalMeta(v, &pq.Meta); err != nil {
				return err
			}
		}
	}
	return nil
}

func unmarshalFileEntry(b []byte) (FileEntry, error) {
	var fe FileEntry
	for len(b) > 0 {
		num, typ, val, rest, err := nextField(b)
		if err != nil {
			return fe, err
		}
		b = rest

		switch {
		case typ == protowire.BytesType && num == fFileName:
			v, err := asBytes(val)
			if err != nil {
				return fe, err
			}
			fe.Name = string(v)

		case typ == protowire.VarintType:
			v, err := asVarint(val)
			if err != nil {
				return fe, err
			}
			switch num {
			case fFileLength:
				fe.Length = v
			case fFileUncomp:
				fe.UncompressedLength = v
			case fFileOffset:
				fe.Offset = v
			case fFileChecksum:
				if v > math.MaxUint32 {
					return fe, ErrCorrupt
				}
				fe.Checksumm = uint32(v)
			}
		}
	}
	return fe, nil
}

func unmarshalMeta(b []byte, m *MetaData) error {
	for len(b) > 0 {
		num, typ, val, rest, err := nextField(b)
		if err != nil {
			return err
		}
		b = rest

		switch typ {
		case protowire.BytesType:
			v, err := asBytes(val)
			if err != nil {
				return err
			}
			switch num {
			case fMetaName:
				m.Name = string(v)
			case fMetaOwner:
				m.Owner = string(v)
			case fMetaDict:
				d := make([]byte, len(v)) // presence важна: пустой словарь != nil
				copy(d, v)
				m.CompressionDict = &d
			case fMetaTags:
				k, mv, err := unmarshalMapEntry(v)
				if err != nil {
					return err
				}
				if m.Tags == nil {
					m.Tags = make(map[string]string)
				}
				m.Tags[k] = mv
			}

		case protowire.VarintType:
			v, err := asVarint(val)
			if err != nil {
				return err
			}
			switch num {
			case fMetaPriority:
				m.Priority = uint(v)
			case fMetaTimestamp:
				m.Timestamp = int64(v)
			case fMetaDictSum:
				if v > math.MaxUint32 {
					return ErrCorrupt
				}
				m.CompressionDictSummChecksumm = uint32(v)
			}
		}
	}
	return nil
}

func unmarshalMapEntry(b []byte) (string, string, error) {
	var k, v string
	for len(b) > 0 {
		num, typ, val, rest, err := nextField(b)
		if err != nil {
			return "", "", err
		}
		b = rest
		if typ != protowire.BytesType {
			continue
		}
		s, err := asBytes(val)
		if err != nil {
			return "", "", err
		}
		switch num {
		case fMapKey:
			k = string(s)
		case fMapValue:
			v = string(s)
		}
	}
	return k, v, nil
}

// nextField разбирает следующее поле сообщения. val — сырое значение поля вместе с префиксом длины/varint.
func nextField(b []byte) (protowire.Number, protowire.Type, []byte, []byte, error) {
	num, typ, n := protowire.ConsumeTag(b)
	if n < 0 {
		return 0, 0, nil, nil, protowire.ParseError(n)
	}
	b = b[n:]
	m := protowire.ConsumeFieldValue(num, typ, b)
	if m < 0 {
		return 0, 0, nil, nil, protowire.ParseError(m)
	}
	return num, typ, b[:m], b[m:], nil
}

func asBytes(val []byte) ([]byte, error) {
	v, n := protowire.ConsumeBytes(val)
	if n < 0 {
		return nil, protowire.ParseError(n)
	}
	return v, nil
}

func asVarint(val []byte) (uint64, error) {
	v, n := protowire.ConsumeVarint(val)
	if n < 0 {
		return 0, protowire.ParseError(n)
	}
	return v, nil
}
