package main

import (
	"io/fs"
	"os"
	"strings"
	"syscall"
)

// openShared is os.OpenFile with FILE_SHARE_DELETE added. Go does not request
// that share mode, so renaming or deleting a file fails with a sharing
// violation while any handle to it is open. POSIX allows it, and WinFsp may
// close handles late, after the build tool has already renamed the file.
//
// O_APPEND is ignored here: pqFS.Write seeks to the end itself.
func openShared(name string, flag int, perm fs.FileMode) (*os.File, error) {
	fail := func(err error) (*os.File, error) {
		return nil, &os.PathError{Op: "open", Path: name, Err: err}
	}

	// Paths near MAX_PATH need the extended prefix; os.OpenFile adds it itself.
	long := name
	if len(long) >= 248 && !strings.HasPrefix(long, `\\`) {
		long = `\\?\` + long
	}
	namep, err := syscall.UTF16PtrFromString(long)
	if err != nil {
		return fail(err)
	}

	var access uint32
	switch flag & (os.O_RDONLY | os.O_WRONLY | os.O_RDWR) {
	case os.O_WRONLY:
		access = syscall.GENERIC_WRITE
	case os.O_RDWR:
		access = syscall.GENERIC_READ | syscall.GENERIC_WRITE
	default:
		access = syscall.GENERIC_READ
	}
	if flag&(os.O_CREATE|os.O_TRUNC) != 0 {
		access |= syscall.GENERIC_WRITE
	}

	var disposition uint32 = syscall.OPEN_EXISTING
	switch {
	case flag&(os.O_CREATE|os.O_EXCL) == os.O_CREATE|os.O_EXCL:
		disposition = syscall.CREATE_NEW
	case flag&os.O_CREATE != 0:
		disposition = syscall.OPEN_ALWAYS
	}

	var attrs uint32 = syscall.FILE_ATTRIBUTE_NORMAL
	if flag&os.O_CREATE != 0 && perm&0o200 == 0 {
		attrs = syscall.FILE_ATTRIBUTE_READONLY
	}

	share := uint32(syscall.FILE_SHARE_READ | syscall.FILE_SHARE_WRITE | syscall.FILE_SHARE_DELETE)
	h, err := syscall.CreateFile(namep, access, share, nil, disposition, attrs, 0)
	if err != nil {
		return fail(err)
	}
	if flag&os.O_TRUNC != 0 {
		if err := syscall.Ftruncate(h, 0); err != nil {
			_ = syscall.CloseHandle(h)
			return fail(err)
		}
	}
	return os.NewFile(uintptr(h), name), nil
}
