package main

import (
	"buildtool/vrfs"
	"os"

	"github.com/winfsp/cgofuse/fuse"
)

func main() {
	memfs := vrfs.NewMemfs()
	host := fuse.NewFileSystemHost(memfs)
	host.SetCapReaddirPlus(true)
	host.SetUseIno(true) // FUSE3 only
	host.Mount("VR1", os.Args[1:])
}
