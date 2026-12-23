//go:build cgo && !windows

package main

import (
	"io/fs"
	"os"
)

// openShared: outside Windows open files can already be renamed and deleted.
func openShared(name string, flag int, perm fs.FileMode) (*os.File, error) {
	return os.OpenFile(name, flag, perm)
}
