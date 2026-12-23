package main

// Сжатые файлы overlay лежат на диске под своими обычными именами в стандартном
// seekable zstd: skippable-заголовок с меткой и исходным размером, независимые
// кадры и seek table в конце. Такой файл распаковывается любым zstd.

import (
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"path"
	"path/filepath"
	"sort"
	"strings"
	"sync"
	"time"

	"github.com/klauspost/compress/zstd"
)

const (
	packHeaderMagic = 0x184D2A5B
	seekTableMagic  = 0x184D2A5E
	seekFooterMagic = 0x8F92EAB1
	packHeaderSize  = 24
	packFrameSize   = 128 << 10
	packTmpSuffix   = ".bt-pack-tmp"
)

type storeKind int

const (
	storeRaw    storeKind = iota // .timestamp и файлы без расширения
	storePacked                  // zstd уровня 1
	storeMemory                  // .pdb: только в памяти, пропадает после размонтирования
)

func storeKindOf(name string) storeKind {
	base := strings.ToLower(path.Base(filepath.ToSlash(name)))
	// Ведущая точка — не расширение: ".cargo-lock" и ".tmpAb12" без расширения.
	switch path.Ext(strings.TrimPrefix(base, ".")) {
	case "", ".timestamp":
		return storeRaw
	case ".pdb":
		return storeMemory
	default:
		return storePacked
	}
}

var (
	packCodecOnce sync.Once
	packEncoder   *zstd.Encoder
	packDecoder   *zstd.Decoder
	packCodecErr  error
)

func packCodec() error {
	packCodecOnce.Do(func() {
		packEncoder, packCodecErr = zstd.NewWriter(nil, zstd.WithEncoderLevel(zstd.SpeedFastest))
		if packCodecErr == nil {
			packDecoder, packCodecErr = zstd.NewReader(nil)
		}
	})
	return packCodecErr
}

// packedSize читает заголовок. ok=false — файл хранится без сжатия.
func packedSize(r io.ReaderAt) (size int64, ok bool) {
	var h [packHeaderSize]byte
	if _, err := r.ReadAt(h[:], 0); err != nil {
		return 0, false
	}
	le := binary.LittleEndian
	if le.Uint32(h[0:]) != packHeaderMagic || le.Uint32(h[4:]) != 16 || string(h[8:12]) != "BTZ1" {
		return 0, false
	}
	return int64(le.Uint64(h[16:])), true
}

// compressTo пишет size байт из src в dst и возвращает длину результата.
func compressTo(dst io.Writer, src io.ReaderAt, size int64) (int64, error) {
	if err := packCodec(); err != nil {
		return 0, err
	}
	le := binary.LittleEndian
	head := make([]byte, packHeaderSize)
	le.PutUint32(head[0:], packHeaderMagic)
	le.PutUint32(head[4:], 16)
	copy(head[8:], "BTZ1")
	le.PutUint64(head[16:], uint64(size))
	if _, err := dst.Write(head); err != nil {
		return 0, err
	}
	written := int64(len(head))
	// Заголовок — тоже кадр и должен быть в seek table.
	table := le.AppendUint32(le.AppendUint32(nil, packHeaderSize), 0)
	frames := 1

	buf := make([]byte, packFrameSize)
	var out []byte
	for off := int64(0); off < size; {
		chunk := buf[:min(int64(len(buf)), size-off)]
		if n, err := src.ReadAt(chunk, off); n != len(chunk) {
			return 0, fmt.Errorf("short read at %d: %w", off, err)
		}
		out = packEncoder.EncodeAll(chunk, out[:0])
		if _, err := dst.Write(out); err != nil {
			return 0, err
		}
		table = le.AppendUint32(le.AppendUint32(table, uint32(len(out))), uint32(len(chunk)))
		frames++
		off += int64(len(chunk))
		written += int64(len(out))
	}

	tail := le.AppendUint32(le.AppendUint32(nil, seekTableMagic), uint32(len(table)+9))
	tail = append(tail, table...)
	tail = le.AppendUint32(tail, uint32(frames))
	tail = append(tail, 0) // дескриптор: без контрольных сумм в таблице
	tail = le.AppendUint32(tail, seekFooterMagic)
	if _, err := dst.Write(tail); err != nil {
		return 0, err
	}
	return written + int64(len(tail)), nil
}

type packFrame struct {
	rawOff, off  int64
	rawLen, size uint32
}

// packReader читает сжатый файл с любого места, распаковывая только нужные кадры.
// Не безопасен для параллельных вызовов.
type packReader struct {
	src    io.ReaderAt
	size   int64
	frames []packFrame
	cached int
	cache  []byte
}

var errBadPack = errors.New("damaged compressed overlay file")

func newPackReader(src io.ReaderAt, diskSize int64) (*packReader, error) {
	size, ok := packedSize(src)
	if !ok || diskSize < packHeaderSize+17 {
		return nil, errBadPack
	}
	if err := packCodec(); err != nil {
		return nil, err
	}
	le := binary.LittleEndian
	var foot [9]byte
	if _, err := src.ReadAt(foot[:], diskSize-9); err != nil {
		return nil, err
	}
	count := int64(le.Uint32(foot[:]))
	if le.Uint32(foot[5:]) != seekFooterMagic || foot[4] != 0 || count*8 > diskSize-9 {
		return nil, errBadPack
	}
	table := make([]byte, count*8)
	if _, err := src.ReadAt(table, diskSize-9-count*8); err != nil {
		return nil, err
	}
	r := &packReader{src: src, size: size, cached: -1}
	var off, rawOff int64
	for i := int64(0); i < count; i++ {
		f := packFrame{off: off, rawOff: rawOff, size: le.Uint32(table[i*8:]), rawLen: le.Uint32(table[i*8+4:])}
		off += int64(f.size)
		rawOff += int64(f.rawLen)
		if f.rawLen > 0 {
			r.frames = append(r.frames, f)
		}
	}
	if rawOff != size || off > diskSize {
		return nil, errBadPack
	}
	return r, nil
}

func (r *packReader) ReadAt(p []byte, off int64) (int, error) {
	if off < 0 {
		return 0, fs.ErrInvalid
	}
	total := 0
	for len(p) > 0 && off < r.size {
		i := sort.Search(len(r.frames), func(i int) bool {
			return r.frames[i].rawOff+int64(r.frames[i].rawLen) > off
		})
		if i != r.cached {
			f := r.frames[i]
			in := make([]byte, f.size)
			if _, err := r.src.ReadAt(in, f.off); err != nil {
				return total, err
			}
			out, err := packDecoder.DecodeAll(in, r.cache[:0])
			r.cached = -1
			if err != nil {
				return total, err
			}
			if len(out) != int(f.rawLen) {
				return total, errBadPack
			}
			r.cache, r.cached = out, i
		}
		n := copy(p, r.cache[off-r.frames[i].rawOff:])
		p, off, total = p[n:], off+int64(n), total+n
	}
	if len(p) > 0 {
		return total, io.EOF
	}
	return total, nil
}

// replaceFile переименовывает tmp поверх name. Антивирус или параллельный stat
// могут на мгновение держать name открытым, поэтому есть повторы.
func replaceFile(tmp, name string) error {
	var err error
	for i := 0; i < 50; i++ {
		if err = os.Rename(tmp, name); err == nil {
			return nil
		}
		time.Sleep(10 * time.Millisecond)
	}
	return err
}

// rewriteFile заменяет файл name тем, что запишет fill, сохраняя права и mtime
// (по mtime cargo решает, что пересобирать). keep=false отменяет замену.
// src закрывается до переименования.
func rewriteFile(name string, src *os.File, fill func(dst *os.File) (keep bool, err error)) (bool, error) {
	info, err := src.Stat()
	if err != nil {
		_ = src.Close()
		return false, err
	}
	tmp := name + packTmpSuffix
	dst, err := openShared(tmp, os.O_WRONLY|os.O_CREATE|os.O_TRUNC, info.Mode().Perm()|0o200)
	if err != nil {
		_ = src.Close()
		return false, err
	}
	keep, err := fill(dst)
	if closeErr := dst.Close(); err == nil {
		err = closeErr
	}
	_ = src.Close()
	if err == nil && keep {
		if err = os.Chtimes(tmp, time.Time{}, info.ModTime()); err == nil {
			err = replaceFile(tmp, name)
		}
	}
	if err != nil || !keep {
		_ = os.Remove(tmp)
		return false, err
	}
	return true, nil
}

// packFile сжимает файл, если от этого он станет меньше. src закрывается всегда.
func packFile(name string, src *os.File) error {
	info, err := src.Stat()
	if err != nil {
		_ = src.Close()
		return err
	}
	if _, ok := packedSize(src); ok || info.Size() <= packHeaderSize {
		return src.Close()
	}
	_, err = rewriteFile(name, src, func(dst *os.File) (bool, error) {
		n, err := compressTo(dst, src, info.Size())
		return n < info.Size(), err
	})
	return err
}

// unpackFile распаковывает файл на месте. src закрывается всегда.
func unpackFile(name string, src *os.File) error {
	info, err := src.Stat()
	if err != nil {
		_ = src.Close()
		return err
	}
	r, err := newPackReader(src, info.Size())
	if err != nil {
		_ = src.Close()
		return err
	}
	_, err = rewriteFile(name, src, func(dst *os.File) (bool, error) {
		_, err := io.Copy(dst, io.NewSectionReader(r, 0, r.size))
		return true, err
	})
	return err
}

// unpackTree нужен legacy-режиму: там cargo читает buildDir напрямую.
func unpackTree(root string) error {
	return filepath.WalkDir(root, func(name string, entry fs.DirEntry, err error) error {
		if err != nil || !entry.Type().IsRegular() {
			return err
		}
		f, err := openShared(name, os.O_RDONLY, 0)
		if err != nil {
			return err
		}
		if _, ok := packedSize(f); !ok {
			return f.Close()
		}
		return unpackFile(name, f)
	})
}
