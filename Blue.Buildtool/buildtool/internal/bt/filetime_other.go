//go:build !windows

package bt

import (
	"os"
	"time"
)

// FileCreationTime falls back to ModTime where no portable birth-time API exists.
func FileCreationTime(info os.FileInfo) time.Time {
	return info.ModTime()
}

func SetFileCreationTime(path string, value time.Time) error {
	return nil
}
