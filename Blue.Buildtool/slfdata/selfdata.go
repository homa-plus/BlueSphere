package selfdata

import (
	"encoding/binary"
	"errors"
	"hash/crc32"
	"os"

	"github.com/klauspost/compress/zstd"
)

const footerSize = 12

var (
	ErrInvalidData = errors.New("invalid appended data")
	ErrChecksum    = errors.New("checksum mismatch")
)

// AppendData дописывает сжатый массив байт в конец файла.
//
// Формат:
// [compressed data]
// [uncompressed size: uint32]
// [compressed size: uint32]
// [CRC32: uint32]
func AppendData(path string, data []byte) error {
	if uint64(len(data)) > uint64(^uint32(0)) {
		return errors.New("data is too large")
	}

	encoder, err := zstd.NewWriter(nil)
	if err != nil {
		return err
	}
	defer encoder.Close()

	compressed := encoder.EncodeAll(data, nil)

	if uint64(len(compressed)) > uint64(^uint32(0)) {
		return errors.New("compressed data is too large")
	}

	footer := make([]byte, footerSize)

	binary.LittleEndian.PutUint32(footer[0:4], uint32(len(data)))
	binary.LittleEndian.PutUint32(footer[4:8], uint32(len(compressed)))
	binary.LittleEndian.PutUint32(footer[8:12], crc32.ChecksumIEEE(compressed))

	file, err := os.OpenFile(path, os.O_WRONLY|os.O_APPEND, 0)
	if err != nil {
		return err
	}
	defer file.Close()

	if _, err = file.Write(compressed); err != nil {
		return err
	}

	_, err = file.Write(footer)
	return err
}

// ReadData читает данные, добавленные в конец указанного файла.
//
// Возвращает nil, nil если дополнительного блока нет.
func ReadData(path string) ([]byte, error) {
	file, err := os.Open(path)
	if err != nil {
		return nil, err
	}
	defer file.Close()

	stat, err := file.Stat()
	if err != nil {
		return nil, err
	}

	if stat.Size() < footerSize {
		return nil, nil
	}

	footer := make([]byte, footerSize)
	if _, err = file.ReadAt(footer, stat.Size()-footerSize); err != nil {
		return nil, err
	}

	uncompressedSize := binary.LittleEndian.Uint32(footer[0:4])
	compressedSize := binary.LittleEndian.Uint32(footer[4:8])
	expectedCRC := binary.LittleEndian.Uint32(footer[8:12])

	if compressedSize == 0 ||
		int64(compressedSize) > stat.Size()-footerSize {
		return nil, ErrInvalidData
	}

	offset := stat.Size() - footerSize - int64(compressedSize)
	compressed := make([]byte, int(compressedSize))

	if _, err = file.ReadAt(compressed, offset); err != nil {
		return nil, err
	}

	if crc32.ChecksumIEEE(compressed) != expectedCRC {
		return nil, ErrChecksum
	}

	decoder, err := zstd.NewReader(nil)
	if err != nil {
		return nil, err
	}
	defer decoder.Close()

	data, err := decoder.DecodeAll(compressed, nil)
	if err != nil {
		return nil, err
	}

	if uint64(len(data)) != uint64(uncompressedSize) {
		return nil, ErrInvalidData
	}

	return data, nil
}

// ReadSelfData читает данные, добавленные в конец собственного EXE.
//
// Возвращает nil, nil если дополнительного блока нет.
func ReadSelfData() ([]byte, error) {
	path, err := os.Executable()
	if err != nil {
		return nil, err
	}

	return ReadData(path)
}
