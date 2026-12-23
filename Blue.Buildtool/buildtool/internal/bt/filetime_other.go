//go:build !windows

package bt

import (
	"os"
	"time"
)

// На платформах без переносимого API для чтения/установки birth time
// используем ModTime как доступную аппроксимацию. Windows реализована отдельно.
func fileCreationTime(info os.FileInfo) time.Time {
	return info.ModTime()
}

func setFileCreationTime(path string, value time.Time) error {
	return nil
}
