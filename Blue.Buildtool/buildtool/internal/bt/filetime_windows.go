//go:build windows

package bt

import (
	"os"
	"syscall"
	"time"
)

// FileCreationTime returns the file's creation time where the platform exposes it.
func FileCreationTime(info os.FileInfo) time.Time {
	data, ok := info.Sys().(*syscall.Win32FileAttributeData)
	if !ok {
		return info.ModTime()
	}
	return time.Unix(0, data.CreationTime.Nanoseconds())
}

func SetFileCreationTime(path string, value time.Time) error {
	name, err := syscall.UTF16PtrFromString(path)
	if err != nil {
		return err
	}
	handle, err := syscall.CreateFile(
		name,
		syscall.FILE_WRITE_ATTRIBUTES,
		syscall.FILE_SHARE_READ|syscall.FILE_SHARE_WRITE|syscall.FILE_SHARE_DELETE,
		nil,
		syscall.OPEN_EXISTING,
		syscall.FILE_ATTRIBUTE_NORMAL,
		0,
	)
	if err != nil {
		return err
	}
	defer syscall.CloseHandle(handle)

	created := syscall.NsecToFiletime(value.UnixNano())
	return syscall.SetFileTime(handle, &created, nil, nil)
}
