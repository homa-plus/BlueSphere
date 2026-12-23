//go:build cgo || windows

package main

import (
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"path"
	"path/filepath"
	"runtime"
	"sort"
	"strings"
	"sync"
	"time"

	"buildtool/internal/bt"

	"github.com/winfsp/cgofuse/fuse"
)

const (
	pqFSReadyFile     = ".buildtool-vfs-ready"
	pqFSOverlayMarker = ".buildtool-vfs-overlay"
)

type pqHandle struct {
	node   *pqNode    // файл overlay на диске
	mem    *pqMemFile // файл только в памяти
	append bool

	// файл из архива, открытый на чтение
	data    []byte
	mode    uint32
	modTime time.Time
}

type pqFS struct {
	fuse.FileSystemBase

	root      string
	entries   map[string]bt.Entry
	entryTime map[string]time.Time
	dirs      map[string]struct{}
	pinned    map[string]time.Time // guarded by mu

	mu       sync.RWMutex
	deleted  map[string]struct{}
	handles  map[uint64]*pqHandle
	nextFile uint64
	nodes    map[string]*pqNode // под mu

	memMu    sync.Mutex
	memFiles map[string]*pqMemFile

	sizeMu sync.Mutex
	sizes  map[string]pqSize

	born   time.Time            // время для путей без отметки
	pinned map[string]time.Time // под mu; mtime, который видит сборка
}

func cleanPQPath(name string) (string, error) {
	name = strings.ReplaceAll(name, "\\", "/")
	name = strings.TrimPrefix(name, "/")
	if name == "" {
		return "", nil
	}
	if path.IsAbs(name) {
		return "", fmt.Errorf("absolute path %q", name)
	}
	clean := path.Clean(name)
	if clean == "." || clean == ".." || strings.HasPrefix(clean, "../") {
		return "", fmt.Errorf("invalid path %q", name)
	}
	return clean, nil
}

func newPQFS(root string, pkgs []*bt.Package) (*pqFS, error) {
	absRoot, err := filepath.Abs(root)
	if err != nil {
		return nil, err
	}
	p := &pqFS{
		root:      absRoot,
		entries:   make(map[string]bt.Entry),
		entryTime: make(map[string]time.Time),
		dirs:      map[string]struct{}{"": {}},
		pinned:    make(map[string]time.Time),
		deleted:   make(map[string]struct{}),
		handles:   make(map[uint64]*pqHandle),

		nodes:    make(map[string]*pqNode),
		memFiles: make(map[string]*pqMemFile),
		sizes:    make(map[string]pqSize),

		born:   time.Now(),
		pinned: make(map[string]time.Time),
	}

	for _, pkg := range pkgs {
		if pkg.ID == "" || pkg.ID == "." || pkg.ID == ".." || strings.ContainsAny(pkg.ID, `/\\`) {
			return nil, fmt.Errorf("invalid package id %q", pkg.ID)
		}
		id, err := cleanPQPath(pkg.ID)
		if err != nil || id == "" || strings.Contains(id, "/") {
			return nil, fmt.Errorf("invalid package id %q", pkg.ID)
		}
		p.addDir(id)
		for _, entry := range pkg.Entries {
			name, err := cleanPQPath(entry.Name)
			if err != nil {
				return nil, fmt.Errorf("%s: %w", pkg.ID, err)
			}
			if name == "" || isPQDiff(name) {
				continue
			}
			if path.Base(name) == pqFSOverlayMarker {
				return nil, fmt.Errorf("%s: %s is a reserved virtual filesystem path", pkg.ID, name)
			}
			full := path.Join(id, name)
			if _, exists := p.entries[full]; exists {
				return nil, fmt.Errorf("duplicate virtual file %s", full)
			}
			if _, exists := p.dirs[full]; exists {
				return nil, fmt.Errorf("virtual file conflicts with directory %s", full)
			}
			p.entries[full] = entry
			p.entryTime[full] = pkg.Timestamp
			p.addDir(path.Dir(full))
		}
	}

	for name := range p.dirs {
		if _, exists := p.entries[name]; exists {
			return nil, fmt.Errorf("virtual directory conflicts with file %s", name)
		}
	}
	return p, nil
}

func isPQDiff(name string) bool {
	if !strings.HasPrefix(name, "diff/") {
		return false
	}
	switch path.Ext(name) {
	case ".diff", ".patch":
		return true
	default:
		return false
	}
}

func (p *pqFS) addDir(name string) {
	for name != "." && name != "/" && name != "" {
		p.dirs[name] = struct{}{}
		name = path.Dir(name)
	}
	p.dirs[""] = struct{}{}
}

func (p *pqFS) hostPath(rel string) string {
	if rel == "" {
		return p.root
	}
	return filepath.Join(p.root, filepath.FromSlash(rel))
}

func (p *pqFS) hidden(rel string) bool {
	p.mu.RLock()
	defer p.mu.RUnlock()
	for current := rel; current != "" && current != "."; current = path.Dir(current) {
		if _, ok := p.deleted[current]; ok {
			return true
		}
	}
	_, ok := p.deleted[""]
	return ok
}

func (p *pqFS) pin(times map[string]time.Time) {
	p.mu.Lock()
	defer p.mu.Unlock()
	for rel, t := range times {
		p.pinned[rel] = t
	}
}

func (p *pqFS) unpin(rel string) {
	p.mu.Lock()
	delete(p.pinned, rel)
	p.mu.Unlock()
}

func (p *pqFS) pinnedTime(rel string) (time.Time, bool) {
	p.mu.RLock()
	defer p.mu.RUnlock()
	t, ok := p.pinned[rel]
	return t, ok
}

func (p *pqFS) setDeleted(rel string, deleted bool) {
	p.mu.Lock()
	defer p.mu.Unlock()
	if deleted {
		p.deleted[rel] = struct{}{}
	} else {
		delete(p.deleted, rel)
	}
}

func (p *pqFS) getHandle(id uint64) *pqHandle {
	if id == 0 {
		return nil
	}
	p.mu.RLock()
	defer p.mu.RUnlock()
	return p.handles[id]
}

func (p *pqFS) putHandle(h *pqHandle) uint64 {
	p.mu.Lock()
	defer p.mu.Unlock()
	p.nextFile++
	if p.nextFile == 0 {
		p.nextFile++
	}
	p.handles[p.nextFile] = h
	return p.nextFile
}

func (p *pqFS) removeHandle(id uint64) *pqHandle {
	p.mu.Lock()
	defer p.mu.Unlock()
	h := p.handles[id]
	delete(p.handles, id)
	return h
}

func pqErr(err error) int {
	switch {
	case err == nil:
		return 0
	case errors.Is(err, fs.ErrNotExist):
		return -fuse.ENOENT
	case errors.Is(err, fs.ErrExist):
		return -fuse.EEXIST
	case errors.Is(err, fs.ErrPermission):
		return -fuse.EACCES
	case errors.Is(err, fs.ErrInvalid):
		return -fuse.EINVAL
	default:
		// Windows reports EIO as a generic "I/O device error" (1117), which
		// hides the real cause, so print it.
		fmt.Fprintln(os.Stderr, "buildtool: vfs:", err)
		return -fuse.EIO
	}
}

func fillPQStat(stat *fuse.Stat_t, mode uint32, size int64, modified time.Time) {
	tm := fuse.NewTimespec(modified)
	stat.Mode = mode
	stat.Size = size
	stat.Nlink = 1
	stat.Atim = tm
	stat.Mtim = tm
	stat.Ctim = tm
	stat.Birthtim = tm
	stat.Blksize = 4096
	if size > 0 {
		stat.Blocks = (size + 511) / 512
	}
}

// fallbackTime — время файла из архива без отметки: время создания пакета.
// Нулевое время отдавать нельзя: в Windows оно превращается в далёкое будущее.
func (p *pqFS) fallbackTime(rel string) time.Time {
	if t := p.entryTime[rel]; !t.IsZero() {
		return t
	}
	return p.born
}

// pin задаёт mtime путей. Оно отдаётся вместо времени из overlay, пока файл
// не изменят: так отложенные закрытие и сжатие не могут его сдвинуть.
func (p *pqFS) pin(times map[string]time.Time) {
	p.mu.Lock()
	defer p.mu.Unlock()
	for rel, t := range times {
		p.pinned[rel] = t
	}
}

func (p *pqFS) unpin(rels ...string) {
	p.mu.Lock()
	defer p.mu.Unlock()
	for _, rel := range rels {
		delete(p.pinned, rel)
	}
}

// unpinEntry — имя появилось или исчезло: меняются и путь, и его каталог.
func (p *pqFS) unpinEntry(rel string) {
	p.unpin(rel, path.Dir(rel))
}

func (p *pqFS) pinnedTime(rel string) (time.Time, bool) {
	p.mu.RLock()
	defer p.mu.RUnlock()
	t, ok := p.pinned[rel]
	return t, ok
}

func statFromInfo(info fs.FileInfo, stat *fuse.Stat_t) {
	mode := uint32(info.Mode().Perm())
	switch {
	case info.Mode()&os.ModeSymlink != 0:
		mode |= fuse.S_IFLNK
	case info.IsDir():
		mode |= fuse.S_IFDIR
		stat.Nlink = 2
	default:
		mode |= fuse.S_IFREG
	}
	fillPQStat(stat, mode, info.Size(), info.ModTime())
	stat.Birthtim = fuse.NewTimespec(bt.FileCreationTime(info))
	if info.IsDir() {
		stat.Nlink = 2
	}
}

func pqMode(name string) uint32 {
	if strings.HasPrefix(name, "tools/") || strings.Contains(name, "/tools/") {
		return fuse.S_IFREG | 0o755
	}
	return fuse.S_IFREG | 0o644
}

func (p *pqFS) getattr(rel string, stat *fuse.Stat_t, fh uint64) int {
	rc := p.rawAttr(rel, stat, fh)
	if rc == 0 {
		if t, ok := p.pinnedTime(rel); ok {
			tm := fuse.NewTimespec(t)
			// Cargo uses mtime for incremental rebuilds; Birthtim exposes the
			// same logical timestamp as the file's creation time on Windows.
			stat.Mtim, stat.Ctim, stat.Birthtim = tm, tm, tm
		}
	}
	return rc
}

func (p *pqFS) rawAttr(rel string, stat *fuse.Stat_t, fh uint64) int {
	if h := p.getHandle(fh); h != nil {
		switch {
		case h.node != nil:
			h.node.mu.Lock()
			defer h.node.mu.Unlock()
			return p.statNode(h.node, stat)
		case h.mem != nil:
			p.statMem(h.mem, stat)
		default:
			fillPQStat(stat, h.mode, int64(len(h.data)), h.modTime)
		}
		return 0
	}

	if rel == pqFSReadyFile {
		fillPQStat(stat, fuse.S_IFREG|0o444, 0, time.Time{})
		return 0
	}
	if path.Base(rel) == pqFSOverlayMarker {
		return -fuse.ENOENT
	}
	if m := p.mem(rel); m != nil {
		p.statMem(m, stat)
		return 0
	}
	if p.hidden(rel) {
		return -fuse.ENOENT
	}

	if n := p.node(rel); n != nil {
		n.mu.Lock()
		defer n.mu.Unlock()
		if n.file != nil {
			return p.statNode(n, stat)
		}
	}
	host := p.hostPath(rel)
	info, err := os.Lstat(host)
	if err == nil {
		statFromInfo(info, stat)
		if size := p.diskSize(host, info); size != info.Size() {
			stat.Size = size
			stat.Blocks = (size + 511) / 512
		}
		return 0
	}
	if !errors.Is(err, fs.ErrNotExist) {
		return pqErr(err)
	}

	if entry, ok := p.entries[rel]; ok {
		size := int64(entry.Size)
		if entry.Size > uint64(^uint64(0)>>1) {
			size = int64(^uint64(0) >> 1)
		}
		fillPQStat(stat, pqMode(rel), size, p.fallbackTime(rel))
		return 0
	}
	if _, ok := p.dirs[rel]; ok {
		fillPQStat(stat, fuse.S_IFDIR|0o755, 0, p.born)
		stat.Nlink = 2
		return 0
	}
	return -fuse.ENOENT
}

func (p *pqFS) statNode(n *pqNode, stat *fuse.Stat_t) int {
	if n.file == nil {
		return -fuse.EBADF
	}
	info, err := n.file.Stat()
	if err != nil {
		return pqErr(err)
	}
	statFromInfo(info, stat)
	if n.pack != nil {
		stat.Size = n.pack.size
		stat.Blocks = (n.pack.size + 511) / 512
	}
	return 0
}

func (p *pqFS) statMem(m *pqMemFile, stat *fuse.Stat_t) {
	p.memMu.Lock()
	defer p.memMu.Unlock()
	fillPQStat(stat, fuse.S_IFREG|m.mode, int64(len(m.data)), m.mtime)
}

func (p *pqFS) Getattr(name string, stat *fuse.Stat_t, fh uint64) int {
	rel, err := cleanPQPath(name)
	if err != nil {
		return -fuse.EINVAL
	}
	return p.getattr(rel, stat, fh)
}

func (p *pqFS) isDir(rel string) bool {
	var stat fuse.Stat_t
	if p.getattr(rel, &stat, 0) != 0 {
		return false
	}
	return stat.Mode&fuse.S_IFMT == fuse.S_IFDIR
}

func pqOpenFlags(flags int) int {
	var result int
	switch flags & fuse.O_ACCMODE {
	case fuse.O_WRONLY:
		result |= os.O_WRONLY
	case fuse.O_RDWR:
		result |= os.O_RDWR
	default:
		result |= os.O_RDONLY
	}
	if flags&fuse.O_APPEND != 0 {
		result |= os.O_APPEND
	}
	if flags&fuse.O_CREAT != 0 {
		result |= os.O_CREATE
	}
	if flags&fuse.O_EXCL != 0 {
		result |= os.O_EXCL
	}
	if flags&fuse.O_TRUNC != 0 {
		result |= os.O_TRUNC
	}
	return result
}

func pqWritable(flags int) bool {
	return flags&fuse.O_ACCMODE != fuse.O_RDONLY || flags&fuse.O_TRUNC != 0
}

func (p *pqFS) openBacking(rel string, flags int) (int, uint64) {
	n, err := p.acquire(rel)
	if err != nil {
		return pqErr(err), 0
	}
	h := &pqHandle{node: n, append: flags&fuse.O_APPEND != 0}
	if flags&fuse.O_TRUNC != 0 {
		p.unpin(rel)
		n.mu.Lock()
		err := n.truncate(p, 0)
		n.mu.Unlock()
		if err != nil {
			_ = p.drop(n)
			return pqErr(err), 0
		}
	}
	return 0, p.putHandle(h)
}

func (n *pqNode) truncate(p *pqFS, size int64) error {
	if err := n.makeRaw(p, size == 0); err != nil {
		return err
	}
	n.dirty = true
	return n.file.Truncate(size)
}

func (p *pqFS) Open(name string, flags int) (int, uint64) {
	rel, err := cleanPQPath(name)
	if err != nil {
		return -fuse.EINVAL, 0
	}
	if rel == pqFSReadyFile {
		return 0, p.putHandle(&pqHandle{mode: fuse.S_IFREG | 0o444})
	}
	if path.Base(rel) == pqFSOverlayMarker {
		return -fuse.ENOENT, 0
	}
	if m := p.mem(rel); m != nil {
		if flags&fuse.O_TRUNC != 0 {
			p.unpin(rel)
			p.memMu.Lock()
			m.resize(0)
			p.memMu.Unlock()
		}
		return 0, p.putHandle(&pqHandle{mem: m, append: flags&fuse.O_APPEND != 0})
	}
	if p.hidden(rel) {
		return -fuse.ENOENT, 0
	}

	host := p.hostPath(rel)
	info, statErr := os.Lstat(host)
	if statErr == nil {
		if info.IsDir() {
			return -fuse.EISDIR, 0
		}
		return p.openBacking(rel, flags)
	}
	if !errors.Is(statErr, fs.ErrNotExist) {
		return pqErr(statErr), 0
	}

	entry, ok := p.entries[rel]
	if !ok {
		return -fuse.ENOENT, 0
	}
	if pqWritable(flags) {
		if err := p.materialize(rel); err != nil {
			return pqErr(err), 0
		}
		return p.openBacking(rel, flags)
	}
	data, err := entry.Read()
	if err != nil {
		return -fuse.EIO, 0
	}
	return 0, p.putHandle(&pqHandle{data: data, mode: pqMode(rel), modTime: p.fallbackTime(rel)})
}

func (p *pqFS) Create(name string, flags int, mode uint32) (int, uint64) {
	rel, err := cleanPQPath(name)
	if err != nil || rel == "" {
		return -fuse.EINVAL, 0
	}
	if path.Base(rel) == pqFSOverlayMarker {
		return -fuse.EACCES, 0
	}
	host := p.hostPath(rel)
	if err := os.MkdirAll(filepath.Dir(host), 0o755); err != nil {
		return pqErr(err), 0
	}
	p.setDeleted(rel, false)
	p.unpinEntry(rel)
	if storeKindOf(rel) == storeMemory {
		m := &pqMemFile{mode: mode & 0o777, mtime: time.Now()}
		p.memMu.Lock()
		p.memFiles[rel] = m
		p.memMu.Unlock()
		_ = os.Remove(host)
		return 0, p.putHandle(&pqHandle{mem: m, append: flags&fuse.O_APPEND != 0})
	}
	f, err := openShared(host, pqOpenFlags(flags)|os.O_CREATE, fs.FileMode(mode&0o7777)|0o200)
	if err != nil {
		return pqErr(err), 0
	}
	if err := f.Close(); err != nil {
		return pqErr(err), 0
	}
	return p.openBacking(rel, flags|fuse.O_TRUNC)
}

func (p *pqFS) Mknod(name string, mode uint32, dev uint64) int {
	if mode&fuse.S_IFMT != 0 && mode&fuse.S_IFMT != fuse.S_IFREG {
		return -fuse.ENOSYS
	}
	rc, fh := p.Create(name, fuse.O_WRONLY|fuse.O_CREAT|fuse.O_EXCL, mode)
	if rc == 0 {
		p.Release(name, fh)
	}
	return rc
}

func (p *pqFS) Read(name string, buff []byte, offset int64, fh uint64) int {
	if offset < 0 {
		return -fuse.EINVAL
	}
	h := p.getHandle(fh)
	if h == nil {
		return -fuse.EBADF
	}
	data := h.data
	if h.mem != nil {
		p.memMu.Lock()
		defer p.memMu.Unlock()
		data = h.mem.data
	}
	if n := h.node; n != nil {
		n.mu.Lock()
		defer n.mu.Unlock()
		if err := n.open(p); err != nil {
			return pqErr(err)
		}
		var r io.ReaderAt = n.file
		if n.pack != nil {
			r = n.pack
		}
		count, err := r.ReadAt(buff, offset)
		if err != nil && !errors.Is(err, io.EOF) {
			return pqErr(err)
		}
		return count
	}
	if offset >= int64(len(data)) {
		return 0
	}
	return copy(buff, data[offset:])
}

func (p *pqFS) Write(name string, buff []byte, offset int64, fh uint64) int {
	h := p.getHandle(fh)
	if h == nil || (h.node == nil && h.mem == nil) {
		return -fuse.EBADF
	}
	// WinFsp-FUSE represents FILE_WRITE_TO_END_OF_FILE with offset == -1,
	// which cgofuse forwards unchanged.
	toEnd := offset == -1 || h.append
	if !toEnd && offset < 0 {
		return -fuse.EINVAL
	}

	if rel, err := cleanPQPath(name); err == nil {
		p.unpin(rel)
	}

	if m := h.mem; m != nil {
		p.memMu.Lock()
		defer p.memMu.Unlock()
		if toEnd {
			offset = int64(len(m.data))
		}
		if end := offset + int64(len(buff)); end > int64(len(m.data)) {
			m.resize(end)
		}
		m.mtime = time.Now()
		return copy(m.data[offset:], buff)
	}

	n := h.node
	p.unpin(n.rel)
	n.mu.Lock()
	defer n.mu.Unlock()
	if err := n.makeRaw(p, false); err != nil {
		return pqErr(err)
	}
	n.dirty = true
	if toEnd {
		size, err := n.size()
		if err != nil {
			return pqErr(err)
		}
		offset = size
	}
	count, err := n.file.WriteAt(buff, offset)
	if err != nil {
		return pqErr(err)
	}
	return count
}

func (p *pqFS) Truncate(name string, size int64, fh uint64) int {
	if size < 0 {
		return -fuse.EINVAL
	}
	rel, err := cleanPQPath(name)
	if err != nil {
		return -fuse.EINVAL
	}
	p.unpin(rel)
	h := p.getHandle(fh)
	m := p.mem(rel)
	if h != nil && h.mem != nil {
		m = h.mem
	}
	if m != nil {
		p.memMu.Lock()
		defer p.memMu.Unlock()
		m.resize(size)
		m.mtime = time.Now()
		return 0
	}
	var n *pqNode
	if h != nil {
		n = h.node
	}
	p.unpin(rel)
	if n == nil {
		if err := p.materialize(rel); err != nil {
			return pqErr(err)
		}
		if n, err = p.acquire(rel); err != nil {
			return pqErr(err)
		}
		defer func() { _ = p.drop(n) }()
	}
	n.mu.Lock()
	defer n.mu.Unlock()
	return pqErr(n.truncate(p, size))
}

func (p *pqFS) Flush(name string, fh uint64) int {
	if h := p.getHandle(fh); h != nil && h.node != nil {
		n := h.node
		n.mu.Lock()
		defer n.mu.Unlock()
		if n.dirty && n.file != nil {
			return pqErr(n.file.Sync())
		}
	}
	return 0
}

func (p *pqFS) Fsync(name string, datasync bool, fh uint64) int {
	return p.Flush(name, fh)
}

func (p *pqFS) Release(name string, fh uint64) int {
	h := p.removeHandle(fh)
	if h == nil || h.node == nil {
		return 0
	}
	return pqErr(p.drop(h.node))
}

func (p *pqFS) Opendir(name string) (int, uint64) {
	rel, err := cleanPQPath(name)
	if err != nil {
		return -fuse.EINVAL, 0
	}
	var stat fuse.Stat_t
	if rc := p.getattr(rel, &stat, 0); rc != 0 {
		return rc, 0
	}
	if stat.Mode&fuse.S_IFMT != fuse.S_IFDIR {
		return -fuse.ENOTDIR, 0
	}
	return 0, 0
}

func (p *pqFS) Releasedir(name string, fh uint64) int {
	return 0
}

func (p *pqFS) dirNames(rel string) ([]string, error) {
	if !p.isDir(rel) {
		return nil, fs.ErrInvalid
	}
	names := make(map[string]struct{})
	host := p.hostPath(rel)
	physical, err := os.ReadDir(host)
	if err == nil {
		for _, entry := range physical {
			if entry.Name() != pqFSOverlayMarker && !strings.HasSuffix(entry.Name(), packTmpSuffix) {
				names[entry.Name()] = struct{}{}
			}
		}
	} else if !errors.Is(err, fs.ErrNotExist) {
		return nil, err
	}

	for name := range p.dirs {
		if name == "" {
			continue
		}
		parent := path.Dir(name)
		if parent == "." {
			parent = ""
		}
		if parent == rel {
			names[path.Base(name)] = struct{}{}
		}
	}
	for name := range p.entries {
		parent := path.Dir(name)
		if parent == "." {
			parent = ""
		}
		if parent == rel {
			names[path.Base(name)] = struct{}{}
		}
	}

	p.memChildren(rel, names)

	result := make([]string, 0, len(names))
	for name := range names {
		child := name
		if rel != "" {
			child = path.Join(rel, name)
		}
		if p.mem(child) != nil || !p.hidden(child) {
			result = append(result, name)
		}
	}
	sort.Strings(result)
	return result, nil
}

func (p *pqFS) Readdir(name string, fill func(name string, stat *fuse.Stat_t, ofst int64) bool, offset int64, fh uint64) int {
	rel, err := cleanPQPath(name)
	if err != nil {
		return -fuse.EINVAL
	}
	names, err := p.dirNames(rel)
	if err != nil {
		if errors.Is(err, fs.ErrInvalid) {
			return -fuse.ENOTDIR
		}
		return pqErr(err)
	}

	all := make([]string, 0, len(names)+2)
	all = append(all, ".", "..")
	all = append(all, names...)
	if offset < 0 {
		return -fuse.EINVAL
	}
	for i := int(offset); i < len(all); i++ {
		child := all[i]
		var childRel string
		switch child {
		case ".":
			childRel = rel
		case "..":
			childRel = path.Dir(rel)
			if childRel == "." {
				childRel = ""
			}
		default:
			childRel = child
			if rel != "" {
				childRel = path.Join(rel, child)
			}
		}
		var stat fuse.Stat_t
		if p.getattr(childRel, &stat, 0) != 0 {
			continue
		}
		if !fill(child, &stat, int64(i+1)) {
			break
		}
	}
	return 0
}

func (p *pqFS) Mkdir(name string, mode uint32) int {
	rel, err := cleanPQPath(name)
	if err != nil || rel == "" {
		return -fuse.EINVAL
	}
	if _, ok := p.dirs[rel]; ok && !p.hidden(rel) {
		return -fuse.EEXIST
	}
	p.setDeleted(rel, false)
	if err := os.MkdirAll(filepath.Dir(p.hostPath(rel)), 0o755); err != nil {
		return pqErr(err)
	}
	return pqErr(os.Mkdir(p.hostPath(rel), fs.FileMode(mode&0o7777)))
}

func (p *pqFS) Unlink(name string) int {
	rel, err := cleanPQPath(name)
	if err != nil || rel == "" {
		return -fuse.EINVAL
	}
	if p.isDir(rel) {
		return -fuse.EISDIR
	}
	p.unpin(rel)
	p.memMu.Lock()
	delete(p.memFiles, rel)
	p.memMu.Unlock()
	err = os.Remove(p.hostPath(rel))
	if err != nil && !errors.Is(err, fs.ErrNotExist) {
		return pqErr(err)
	}
	p.detach(rel)
	p.setDeleted(rel, true)
	p.unpinEntry(rel)
	return 0
}

func (p *pqFS) Rmdir(name string) int {
	rel, err := cleanPQPath(name)
	if err != nil || rel == "" {
		return -fuse.EINVAL
	}
	names, err := p.dirNames(rel)
	if err != nil {
		return pqErr(err)
	}
	if len(names) != 0 {
		return -fuse.ENOTEMPTY
	}
	err = os.Remove(p.hostPath(rel))
	if err != nil && !errors.Is(err, fs.ErrNotExist) {
		return pqErr(err)
	}
	p.setDeleted(rel, true)
	p.unpinEntry(rel)
	return 0
}

func (p *pqFS) materialize(rel string) error {
	if rel == "" {
		return nil
	}
	if p.hidden(rel) {
		return fs.ErrNotExist
	}
	if _, ok := p.dirs[rel]; ok {
		if err := os.MkdirAll(p.hostPath(rel), 0o755); err != nil {
			return err
		}
		prefix := rel + "/"
		for name := range p.dirs {
			if strings.HasPrefix(name, prefix) {
				if err := os.MkdirAll(p.hostPath(name), 0o755); err != nil {
					return err
				}
			}
		}
		for name, entry := range p.entries {
			if strings.HasPrefix(name, prefix) {
				if _, err := os.Lstat(p.hostPath(name)); err == nil {
					continue
				} else if !errors.Is(err, fs.ErrNotExist) {
					return err
				}
				data, err := entry.Read()
				if err != nil {
					return err
				}
				if err := os.MkdirAll(filepath.Dir(p.hostPath(name)), 0o755); err != nil {
					return err
				}
				mode := fs.FileMode(pqMode(name) & 0o777)
				if err := os.WriteFile(p.hostPath(name), data, mode); err != nil {
					return err
				}
			}
		}
		return nil
	}

	if _, err := os.Lstat(p.hostPath(rel)); err == nil {
		return nil
	} else if !errors.Is(err, fs.ErrNotExist) {
		return err
	}
	entry, ok := p.entries[rel]
	if !ok || p.hidden(rel) {
		return fs.ErrNotExist
	}
	data, err := entry.Read()
	if err != nil {
		return err
	}
	if err := os.MkdirAll(filepath.Dir(p.hostPath(rel)), 0o755); err != nil {
		return err
	}
	mode := fs.FileMode(pqMode(rel) & 0o777)
	return os.WriteFile(p.hostPath(rel), data, mode)
}

func (p *pqFS) Rename(oldName, newName string) int {
	oldRel, err := cleanPQPath(oldName)
	if err != nil || oldRel == "" {
		return -fuse.EINVAL
	}
	newRel, err := cleanPQPath(newName)
	if err != nil || newRel == "" || oldRel == newRel {
		if oldRel == newRel && err == nil {
			return 0
		}
		return -fuse.EINVAL
	}
	if p.hidden(oldRel) && p.mem(oldRel) == nil {
		return -fuse.ENOENT
	}
	if p.mem(oldRel) == nil {
		if err := p.materialize(oldRel); err != nil {
			return pqErr(err)
		}
	}
	if p.isDir(newRel) {
		if err := p.materialize(newRel); err != nil {
			return pqErr(err)
		}
	}
	if err := os.MkdirAll(filepath.Dir(p.hostPath(newRel)), 0o755); err != nil {
		return pqErr(err)
	}
	handled, err := p.memRename(oldRel, newRel)
	if !handled {
		err = p.renameHost(oldRel, newRel)
	}
	if err != nil {
		return pqErr(err)
	}
	p.setDeleted(oldRel, true)
	p.setDeleted(newRel, false)
	if t, ok := p.pinnedTime(oldRel); ok {
		p.mu.Lock()
		delete(p.pinned, oldRel)
		p.pinned[newRel] = t
		p.mu.Unlock()
	}
	return 0
}

func (p *pqFS) Chmod(name string, mode uint32) int {
	rel, err := cleanPQPath(name)
	if err != nil {
		return -fuse.EINVAL
	}
	if p.mem(rel) != nil {
		return 0
	}
	if err := p.materialize(rel); err != nil {
		return pqErr(err)
	}
	return pqErr(os.Chmod(p.hostPath(rel), fs.FileMode(mode&0o7777)))
}

func (p *pqFS) Chown(name string, uid, gid uint32) int {
	rel, err := cleanPQPath(name)
	if err != nil {
		return -fuse.EINVAL
	}
	if p.mem(rel) != nil {
		return 0
	}
	if err := p.materialize(rel); err != nil {
		return pqErr(err)
	}
	return pqErr(os.Chown(p.hostPath(rel), int(uid), int(gid)))
}

func (p *pqFS) Utimens(name string, times []fuse.Timespec) int {
	rel, err := cleanPQPath(name)
	if err != nil {
		return -fuse.EINVAL
	}
	if m := p.mem(rel); m != nil {
		p.memMu.Lock()
		defer p.memMu.Unlock()
		m.mtime = time.Now()
		if len(times) >= 2 {
			m.mtime = times[1].Time()
		}
		return 0
	}
	p.unpin(rel)
	if err := p.materialize(rel); err != nil {
		return pqErr(err)
	}
	var atime, mtime time.Time
	if len(times) >= 2 {
		atime = times[0].Time()
		mtime = times[1].Time()
	} else {
		atime = time.Now()
		mtime = atime
	}
	return pqErr(os.Chtimes(p.hostPath(rel), atime, mtime))
}

func (p *pqFS) Access(name string, mask uint32) int {
	rel, err := cleanPQPath(name)
	if err != nil {
		return -fuse.EINVAL
	}
	var stat fuse.Stat_t
	return p.getattr(rel, &stat, 0)
}

func (p *pqFS) Symlink(target, name string) int {
	rel, err := cleanPQPath(name)
	if err != nil || rel == "" {
		return -fuse.EINVAL
	}
	if err := os.MkdirAll(filepath.Dir(p.hostPath(rel)), 0o755); err != nil {
		return pqErr(err)
	}
	p.setDeleted(rel, false)
	return pqErr(os.Symlink(target, p.hostPath(rel)))
}

func (p *pqFS) Readlink(name string) (int, string) {
	rel, err := cleanPQPath(name)
	if err != nil {
		return -fuse.EINVAL, ""
	}
	target, err := os.Readlink(p.hostPath(rel))
	if err != nil {
		return pqErr(err), ""
	}
	return 0, target
}

func (p *pqFS) Link(oldName, newName string) int {
	oldRel, err := cleanPQPath(oldName)
	if err != nil {
		return -fuse.EINVAL
	}
	newRel, err := cleanPQPath(newName)
	if err != nil || newRel == "" {
		return -fuse.EINVAL
	}
	if p.mem(oldRel) != nil {
		return -fuse.ENOSYS
	}
	if err := p.materialize(oldRel); err != nil {
		return pqErr(err)
	}
	if err := os.MkdirAll(filepath.Dir(p.hostPath(newRel)), 0o755); err != nil {
		return pqErr(err)
	}
	p.setDeleted(newRel, false)
	return pqErr(os.Link(p.hostPath(oldRel), p.hostPath(newRel)))
}

func (p *pqFS) Statfs(name string, stat *fuse.Statfs_t) int {
	stat.Bsize = 4096
	stat.Frsize = 4096
	stat.Blocks = 1 << 20
	stat.Bfree = 1 << 20
	stat.Bavail = 1 << 20
	stat.Files = 1 << 20
	stat.Ffree = 1 << 20
	stat.Favail = 1 << 20
	stat.Namemax = 255
	return 0
}

func (p *pqFS) Destroy() {
	p.Close()
}

func (p *pqFS) Close() {
	p.mu.Lock()
	nodes := make([]*pqNode, 0, len(p.nodes))
	for _, n := range p.nodes {
		nodes = append(nodes, n)
	}
	clear(p.nodes)
	clear(p.handles)
	p.mu.Unlock()

	// WinFsp закрывает дескрипторы с задержкой: дожимаем всё, что осталось.
	for _, n := range nodes {
		n.mu.Lock()
		if err := n.close(p); err != nil {
			fmt.Fprintln(os.Stderr, "buildtool: vfs:", err)
		}
		n.mu.Unlock()
	}
}

func markArchiveOverlay(buildDir string, pkgs []*bt.Package) error {
	for _, pkg := range pkgs {
		if pkg.ID == "" || pkg.ID == "." || pkg.ID == ".." || strings.ContainsAny(pkg.ID, `/\\`) {
			return fmt.Errorf("invalid package id %q", pkg.ID)
		}
		root := filepath.Join(buildDir, pkg.ID)
		if err := os.MkdirAll(root, 0o755); err != nil {
			return err
		}
		marker := filepath.Join(root, pqFSOverlayMarker)
		if err := os.WriteFile(marker, []byte("BlueSphere buildtool overlay\n"), 0o600); err != nil {
			return fmt.Errorf("writing overlay marker for %s: %w", pkg.ID, err)
		}
	}
	return nil
}

func cleanupArchiveBacking(buildDir string) error {
	if err := os.MkdirAll(buildDir, 0o755); err != nil {
		return err
	}
	roots := make(map[string]struct{})
	err := filepath.WalkDir(buildDir, func(name string, entry fs.DirEntry, walkErr error) error {
		if walkErr != nil {
			return walkErr
		}
		if entry.IsDir() || (entry.Name() != bt.ManifestName && entry.Name() != pqFSOverlayMarker) {
			return nil
		}
		rel, err := filepath.Rel(buildDir, name)
		if err != nil {
			return err
		}
		parts := strings.Split(rel, string(filepath.Separator))
		if len(parts) == 2 {
			roots[parts[0]] = struct{}{}
		}
		return nil
	})
	if err != nil {
		return err
	}
	for root := range roots {
		if err := os.RemoveAll(filepath.Join(buildDir, root)); err != nil {
			return fmt.Errorf("cleaning previous package %s: %w", root, err)
		}
	}
	return nil
}

type pqMountResult struct {
	ok  bool
	err error
}

type mountedPQFS struct {
	filesystem *pqFS
	host       *fuse.FileSystemHost
	filesystem *pqFS
	mountpoint string
	done       chan pqMountResult
	once       sync.Once
	closeErr   error
}

func mountPQFS(buildDir string, pkgs []*bt.Package, times map[string]time.Time) (*mountedPQFS, error) {
	if err := cleanupArchiveBacking(buildDir); err != nil {
		return nil, fmt.Errorf("preparing archive overlay: %w", err)
	}
	mountpoint := filepath.Dir(buildDir) + string(os.PathSeparator) + "build_vr0"

	filesystem, err := newPQFS(buildDir, pkgs)
	if err != nil {
		_ = os.RemoveAll(mountpoint)
		return nil, err
	}
	if err := markArchiveOverlay(buildDir, pkgs); err != nil {
		filesystem.Close()
		_ = os.RemoveAll(mountpoint)
		return nil, err
	}
	filesystem.pin(times)
	host := fuse.NewFileSystemHost(filesystem)
	mounted := &mountedPQFS{
		filesystem: filesystem,
		host:       host,
		filesystem: filesystem,
		mountpoint: mountpoint,
		done:       make(chan pqMountResult, 1),
	}

	go func() {
		result := pqMountResult{}
		defer func() {
			if recovered := recover(); recovered != nil {
				result.err = fmt.Errorf("mount panic: %v", recovered)
			}
			mounted.done <- result
		}()
		// WinFsp-FUSE derives a Windows security descriptor from POSIX
		// uid/gid/mode, and a mismatch there surfaces as "Access is denied".
		// The mount is a private build view, so permissions are not emulated:
		//   uid=-1           files are owned by the mounting user (default is 0);
		//   umask=0          every file and directory is reported as rwx for all;
		//   AddWriteEaAccess write access includes FILE_WRITE_EA, which
		//                    GENERIC_WRITE (os.WriteFile) requests, even when
		//                    access is granted through the group or world ACE.
		var mountOpts []string
		if runtime.GOOS == "windows" {
			mountOpts = []string{"-o", "uid=-1,umask=0,AddWriteEaAccess"}
		}
		result.ok = host.Mount(mountpoint, mountOpts)
	}()

	ticker := time.NewTicker(25 * time.Millisecond)
	defer ticker.Stop()
	timeout := time.NewTimer(8 * time.Second)
	defer timeout.Stop()
	for {
		select {
		case result := <-mounted.done:
			_ = os.RemoveAll(mountpoint)
			if result.err != nil {
				return nil, result.err
			}
			return nil, fmt.Errorf("mount exited before becoming ready (success=%t)", result.ok)
		case <-ticker.C:
			if _, err := os.Stat(filepath.Join(mountpoint, pqFSReadyFile)); err == nil {
				return mounted, nil
			}
		case <-timeout.C:
			_ = host.Unmount()
			select {
			case <-mounted.done:
			case <-time.After(3 * time.Second):
			}
			_ = os.RemoveAll(mountpoint)
			return nil, fmt.Errorf("mount did not become ready in time")
		}
	}
}

func (m *mountedPQFS) pin(times map[string]time.Time) {
	m.filesystem.pin(times)
}

func (m *mountedPQFS) Close() error {
	m.once.Do(func() {
		_ = m.host.Unmount()
		select {
		case <-m.done:
		case <-time.After(5 * time.Minute): // сжатие оставшихся файлов
			m.closeErr = fmt.Errorf("timed out waiting for virtual filesystem to unmount")
		}
		if err := os.RemoveAll(m.mountpoint); err != nil && m.closeErr == nil {
			m.closeErr = err
		}
	})
	return m.closeErr
}
