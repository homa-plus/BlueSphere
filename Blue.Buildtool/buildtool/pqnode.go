//go:build cgo || windows

package main

import (
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"path"
	"strings"
	"sync"
	"time"
)

// pqNode — общее состояние файла overlay для всех его открытых дескрипторов.
// Благодаря этому файл можно распаковать или сжать, не ломая чужие дескрипторы.
//
// Порядок блокировок: сначала node.mu, затем pqFS.mu; не наоборот.
type pqNode struct {
	refs int // под pqFS.mu

	mu      sync.Mutex
	rel     string
	file    *os.File
	pack    *packReader // не nil, пока file сжат
	dirty   bool
	deleted bool
}

// pqMemFile — файл, живущий только в памяти (.pdb). Поля под pqFS.memMu.
type pqMemFile struct {
	data  []byte
	mode  uint32
	mtime time.Time
}

func (m *pqMemFile) resize(size int64) {
	if size <= int64(len(m.data)) {
		m.data = m.data[:size]
		return
	}
	m.data = append(m.data, make([]byte, size-int64(len(m.data)))...)
}

type pqSize struct {
	disk, raw int64
	mtime     time.Time
}

func (p *pqFS) mem(rel string) *pqMemFile {
	p.memMu.Lock()
	defer p.memMu.Unlock()
	return p.memFiles[rel]
}

func (p *pqFS) node(rel string) *pqNode {
	p.mu.RLock()
	defer p.mu.RUnlock()
	return p.nodes[rel]
}

// open открывает файл на диске, если он ещё не открыт. Вызывается под n.mu.
func (n *pqNode) open(p *pqFS) error {
	if n.file != nil {
		return nil
	}
	host := p.hostPath(n.rel)
	f, err := openShared(host, os.O_RDWR, 0)
	if errors.Is(err, fs.ErrPermission) {
		f, err = openShared(host, os.O_RDONLY, 0)
	}
	if err != nil {
		return err
	}
	n.file, n.pack = f, nil
	if _, ok := packedSize(f); ok {
		info, err := f.Stat()
		if err == nil {
			n.pack, err = newPackReader(f, info.Size())
		}
		if err != nil {
			n.file = nil
			_ = f.Close()
			return err
		}
	}
	return nil
}

// makeRaw готовит файл к изменению. discard — содержимое всё равно обрезается.
func (n *pqNode) makeRaw(p *pqFS, discard bool) error {
	if err := n.open(p); err != nil {
		return err
	}
	if n.pack == nil {
		return nil
	}
	if discard {
		if err := n.file.Truncate(0); err != nil {
			return err
		}
		n.pack, n.dirty = nil, true
		return nil
	}
	if n.deleted {
		return fs.ErrNotExist
	}
	f := n.file
	n.file, n.pack = nil, nil
	if err := unpackFile(p.hostPath(n.rel), f); err != nil {
		return err
	}
	n.dirty = true
	return n.open(p)
}

func (n *pqNode) size() (int64, error) {
	if n.pack != nil {
		return n.pack.size, nil
	}
	info, err := n.file.Stat()
	if err != nil {
		return 0, err
	}
	return info.Size(), nil
}

// close сжимает изменённый файл и закрывает его. Вызывается под n.mu.
func (n *pqNode) close(p *pqFS) error {
	f := n.file
	if f == nil {
		return nil
	}
	pack := n.dirty && !n.deleted && n.pack == nil && storeKindOf(n.rel) == storePacked
	n.file, n.pack, n.dirty = nil, nil, false
	if !pack {
		return f.Close()
	}
	if err := packFile(p.hostPath(n.rel), f); err != nil {
		// Файл остался несжатым и целым: это не ошибка сборки.
		fmt.Fprintln(os.Stderr, "buildtool: vfs: compression skipped:", err)
	}
	return nil
}

// acquire возвращает узел файла и увеличивает счётчик ссылок.
func (p *pqFS) acquire(rel string) (*pqNode, error) {
	p.mu.Lock()
	n := p.nodes[rel]
	if n == nil {
		n = &pqNode{rel: rel}
		p.nodes[rel] = n
	}
	n.refs++
	p.mu.Unlock()

	n.mu.Lock()
	err := n.open(p)
	n.mu.Unlock()
	if err != nil {
		_ = p.drop(n)
		return nil, err
	}
	return n, nil
}

func (p *pqFS) drop(n *pqNode) error {
	n.mu.Lock()
	defer n.mu.Unlock()
	p.mu.Lock()
	n.refs--
	last := n.refs == 0
	p.mu.Unlock()
	if !last {
		return nil
	}
	err := n.close(p)
	p.mu.Lock()
	if n.refs == 0 && p.nodes[n.rel] == n {
		delete(p.nodes, n.rel)
	}
	p.mu.Unlock()
	return err
}

// detach отвязывает открытый узел от имени после удаления или замены файла.
func (p *pqFS) detach(rel string) {
	n := p.node(rel)
	if n == nil {
		return
	}
	n.mu.Lock()
	defer n.mu.Unlock()
	n.deleted = true
	p.mu.Lock()
	if p.nodes[rel] == n {
		delete(p.nodes, rel)
	}
	p.mu.Unlock()
}

// renameHost переименовывает файл или каталог, не давая открытым узлам
// сжаться по старому имени.
func (p *pqFS) renameHost(oldRel, newRel string) error {
	under := func(name string) bool { return name == oldRel || strings.HasPrefix(name, oldRel+"/") }
	p.mu.RLock()
	var moved []*pqNode
	for name, n := range p.nodes {
		if under(name) {
			moved = append(moved, n)
		}
	}
	p.mu.RUnlock()
	for _, n := range moved {
		n.mu.Lock()
		defer n.mu.Unlock()
	}

	target := p.node(newRel)
	if err := os.Rename(p.hostPath(oldRel), p.hostPath(newRel)); err != nil {
		return err
	}
	if target != nil {
		p.detach(newRel)
	}
	p.mu.Lock()
	for _, n := range moved {
		if p.nodes[n.rel] == n {
			delete(p.nodes, n.rel)
			n.rel = newRel + strings.TrimPrefix(n.rel, oldRel)
			p.nodes[n.rel] = n
		}
	}
	p.mu.Unlock()

	p.memMu.Lock()
	defer p.memMu.Unlock()
	for name, m := range p.memFiles {
		if under(name) {
			delete(p.memFiles, name)
			p.memFiles[newRel+strings.TrimPrefix(name, oldRel)] = m
		}
	}
	return nil
}

// diskSize возвращает несжатый размер файла на диске. Заголовок читается только
// когда меняется размер или mtime.
func (p *pqFS) diskSize(host string, info fs.FileInfo) int64 {
	if !info.Mode().IsRegular() || info.Size() < packHeaderSize {
		return info.Size()
	}
	p.sizeMu.Lock()
	c, ok := p.sizes[host]
	p.sizeMu.Unlock()
	if ok && c.disk == info.Size() && c.mtime.Equal(info.ModTime()) {
		return c.raw
	}
	f, err := openShared(host, os.O_RDONLY, 0)
	if err != nil {
		return info.Size()
	}
	defer f.Close()
	raw, packed := packedSize(f)
	if !packed {
		raw = info.Size()
	}
	p.sizeMu.Lock()
	p.sizes[host] = pqSize{disk: info.Size(), raw: raw, mtime: info.ModTime()}
	p.sizeMu.Unlock()
	return raw
}

// memRename переносит файл из памяти или в память. handled=false — обычный случай.
func (p *pqFS) memRename(oldRel, newRel string) (handled bool, err error) {
	src := p.mem(oldRel)
	toMemory := storeKindOf(newRel) == storeMemory
	switch {
	case src != nil && toMemory:
		p.memMu.Lock()
		delete(p.memFiles, oldRel)
		p.memFiles[newRel] = src
		p.memMu.Unlock()
		_ = os.Remove(p.hostPath(newRel))
		return true, nil
	case src != nil:
		p.memMu.Lock()
		data := append([]byte(nil), src.data...)
		p.memMu.Unlock()
		if err := os.WriteFile(p.hostPath(newRel), data, 0o644); err != nil {
			return true, err
		}
		p.memMu.Lock()
		delete(p.memFiles, oldRel)
		p.memMu.Unlock()
		return true, nil
	case toMemory && !p.isDir(oldRel):
		data, err := p.readWhole(oldRel)
		if err != nil {
			return true, err
		}
		p.memMu.Lock()
		p.memFiles[newRel] = &pqMemFile{data: data, mode: 0o644, mtime: time.Now()}
		p.memMu.Unlock()
		_ = os.Remove(p.hostPath(oldRel))
		_ = os.Remove(p.hostPath(newRel))
		return true, nil
	}
	return false, nil
}

func (p *pqFS) readWhole(rel string) ([]byte, error) {
	n, err := p.acquire(rel)
	if err != nil {
		return nil, err
	}
	defer func() { _ = p.drop(n) }()
	n.mu.Lock()
	defer n.mu.Unlock()
	size, err := n.size()
	if err != nil {
		return nil, err
	}
	var r io.ReaderAt = n.file
	if n.pack != nil {
		r = n.pack
	}
	return io.ReadAll(io.NewSectionReader(r, 0, size))
}

// memChildren добавляет в names файлы из памяти, лежащие прямо в каталоге rel.
func (p *pqFS) memChildren(rel string, names map[string]struct{}) {
	p.memMu.Lock()
	defer p.memMu.Unlock()
	for name := range p.memFiles {
		parent := path.Dir(name)
		if parent == "." {
			parent = ""
		}
		if parent == rel {
			names[path.Base(name)] = struct{}{}
		}
	}
}
