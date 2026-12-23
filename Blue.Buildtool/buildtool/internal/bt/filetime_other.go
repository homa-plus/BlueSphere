//go:build !windows

package bt

import (
	"os"
	"time"
)

// На платформах без переносимого API для чтения/установки birth time
// используем ModTime как доступную аппроксимацию. Windows реализована отдельно.
// FileCreationTime returns the file's creation time where the platform exposes it.
func FileCreationTime(info os.FileInfo) time.Time {
	return info.ModTime()
}

func setFileCreationTime(path string, value time.Time) error {
	return nil
}
