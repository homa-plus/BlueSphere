package main

import (
	"bytes"
	"errors"
	"fmt"
	"path/filepath"
	"os"
	"time"

	applydiff "diffapply"
	"packq"
	"selfdata"

	"buildtool/internal/bt"
)

// Все обращения к внешним библиотекам собраны здесь, чтобы остальная логика
// оставалась в internal/bt без сторонних зависимостей.

// readEmbeddedConfig возвращает конфигурацию, вшитую в этот исполняемый файл, или nil.
func readEmbeddedConfig() ([]byte, error) {
	data, err := selfdata.ReadSelfData()
	if errors.Is(err, selfdata.ErrInvalidData) {
		return nil, nil
	}
	return data, err
}

// embedDistinfo дописывает distinfo в конец файла результата.
func embedDistinfo(path string, data []byte) error {
	return selfdata.AppendData(path, data)
}

// embeddedEquals сообщает, что в конце artifact вшит ровно distinfo.
func embeddedEquals(artifact string, info []byte) bool {
	data, err := selfdata.ReadData(artifact)
	return err == nil && bytes.Equal(data, info)
}

// applyPatch применяет один патч к одному файлу в памяти.
func applyPatch(src, patch []byte) ([]byte, error) {
	return applydiff.Apply(src, patch)
}

// loadPQ открывает .pq-архив и разбирает его манифест. Данные файлов не распаковываются,
// пока они не понадобятся (Read).
func loadPQ(path, role string) (*bt.Package, error) {
	arc, err := packq.ReadPQ(path)
	if err != nil {
		return nil, fmt.Errorf("%s: %w", path, err)
	}
	entries := make([]bt.Entry, 0, len(arc.Files))
	for _, fe := range arc.Files {
		entries = append(entries, bt.Entry{
			Name: fe.Name,
			Size: fe.UncompressedLength,
			CRC:  fe.Checksumm,
			Read: fe.Read,
		})
	}
	pkg, err := bt.LoadPackage(role, filepath.Base(path), entries)
	if err != nil {
		return nil, err
	}
	if arc.Meta.Timestamp != 0 {
		pkg.Timestamp = time.Unix(0, arc.Meta.Timestamp)
	} else if info, statErr := os.Stat(path); statErr == nil {
		// Старые архивы не содержат timestamp: используем время самого файла.
		pkg.Timestamp = bt.FileCreationTime(info)
	}
	return pkg, nil
}
