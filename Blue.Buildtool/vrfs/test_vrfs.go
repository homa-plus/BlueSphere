package vrfs

import (
	"os"
	"testing"

	"github.com/winfsp/cgofuse/fuse"
)

func TestMemoryFS(t *testing.T) {
	memfs := NewMemfs()
	host := fuse.NewFileSystemHost(memfs)
	host.SetCapReaddirPlus(true)
	host.SetUseIno(true)
	host.Mount("", os.Args[1:])
}
