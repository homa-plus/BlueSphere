package bt

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path"
	"path/filepath"
	"sort"
	"strings"
	"time"
)

// StampsFile — файл в каталоге сборки, где между запусками живут времена изменения.
const StampsFile = ".buildtool-mtimes.json"

// Cargo решает, что пересобирать, по mtime исходников. Поэтому время файла
// меняется только вместе с его содержимым: новое содержимое получает текущее
// время (даже если это откат на старую версию), прежнее — прежнее время.

type stamp struct {
	Tag   string `json:"tag,omitempty"` // CRC и размер из архива: совпали — файл не читаем
	Hash  string `json:"hash"`
	MTime int64  `json:"mtime"`
}

// Stamps — времена файлов и каталогов. Ключ — путь внутри каталога сборки
// через "/", у каталогов с "/" на конце.
type Stamps struct {
	path     string
	now      int64
	old, new map[string]stamp
}

// LoadStamps читает состояние прошлого запуска. Если файла нет или он испорчен,
// все файлы считаются новыми: это одна полная пересборка, а не ошибка.
func LoadStamps(buildDir string) *Stamps {
	s := &Stamps{
		path: filepath.Join(buildDir, StampsFile),
		// NTFS хранит время с шагом 100 нс.
		now: time.Now().Truncate(100 * time.Nanosecond).UnixNano(),
		old: map[string]stamp{},
		new: map[string]stamp{},
	}
	if data, err := os.ReadFile(s.path); err == nil {
		if json.Unmarshal(data, &s.old) != nil {
			s.old = map[string]stamp{}
		}
	}
	return s
}

// Save записывает состояние текущего запуска.
func (s *Stamps) Save() error {
	data, err := json.Marshal(s.new)
	if err != nil {
		return err
	}
	if err := os.MkdirAll(filepath.Dir(s.path), 0o755); err != nil {
		return err
	}
	tmp := s.path + ".tmp"
	if err := os.WriteFile(tmp, data, 0o644); err != nil {
		return err
	}
	return os.Rename(tmp, s.path)
}

func (s *Stamps) stamp(key, tag string, read func() ([]byte, error)) (time.Time, error) {
	prev, ok := s.old[key]
	if ok && tag != "" && prev.Tag == tag {
		s.new[key] = prev
		return time.Unix(0, prev.MTime), nil
	}
	data, err := read()
	if err != nil {
		return time.Time{}, err
	}
	sum := sha256.Sum256(data)
	cur := stamp{Tag: tag, Hash: hex.EncodeToString(sum[:]), MTime: s.now}
	if ok && prev.Hash == cur.Hash {
		cur.MTime = prev.MTime
	}
	s.new[key] = cur
	return time.Unix(0, cur.MTime), nil
}

// Packages возвращает времена файлов пакетов и их каталогов в том виде, как они
// лежат в архиве (без патчей).
func (s *Stamps) Packages(pkgs []*Package) (map[string]time.Time, error) {
	times := map[string]time.Time{}
	children := map[string]map[string]bool{}
	for _, p := range pkgs {
		for _, e := range p.Entries {
			name, err := cleanEntryName(e.Name)
			if err != nil {
				return nil, fmt.Errorf("%s: %w", p.ID, err)
			}
			if isPatchEntry(name) {
				continue
			}
			key := p.ID + "/" + name
			t, err := s.stamp(key, fmt.Sprintf("%08x:%d", e.CRC, e.Size), e.Read)
			if err != nil {
				return nil, fmt.Errorf("%s: read %s: %w", p.ID, name, err)
			}
			times[key] = t
			for child := key; path.Dir(child) != "."; child = path.Dir(child) {
				dir := path.Dir(child)
				if children[dir] == nil {
					children[dir] = map[string]bool{}
				}
				children[dir][path.Base(child)] = true
			}
		}
	}
	// Время каталога меняется, когда в нём появляются или исчезают имена:
	// так cargo замечает удалённые файлы в rerun-if-changed=<каталог>.
	for dir, set := range children {
		names := make([]string, 0, len(set))
		for name := range set {
			names = append(names, name)
		}
		sort.Strings(names)
		t, err := s.stamp(dir+"/", "", func() ([]byte, error) {
			return []byte(strings.Join(names, "\x00")), nil
		})
		if err != nil {
			return nil, err
		}
		times[dir] = t
	}
	return times, nil
}

// Patched возвращает времена файлов, изменённых патчами. Вызывается после
// ApplyDiffs и заменяет то, что Packages насчитала для этих же путей.
func (s *Stamps) Patched(buildDir string, order []*Package) (map[string]time.Time, error) {
	times := map[string]time.Time{}
	for _, p := range order {
		for _, e := range p.Entries {
			name, err := cleanEntryName(e.Name)
			if err != nil {
				return nil, fmt.Errorf("%s: %w", p.ID, err)
			}
			if !isPatchEntry(name) {
				continue
			}
			rel := strings.TrimSuffix(strings.TrimPrefix(name, "diff/"), path.Ext(name))
			key := p.ID + "/source/" + rel
			target := filepath.Join(buildDir, filepath.FromSlash(key))
			t, err := s.stamp(key, "", func() ([]byte, error) { return os.ReadFile(target) })
			if errors.Is(err, fs.ErrNotExist) {
				continue // патч удалил файл
			}
			if err != nil {
				return nil, fmt.Errorf("%s: stamping %s: %w", p.ID, rel, err)
			}
			times[key] = t
		}
	}
	return times, nil
}

func isPatchEntry(name string) bool {
	return strings.HasPrefix(name, "diff/") && isDiffSuffix(path.Ext(name))
}

// SetTimes проставляет времена файлам на диске (режим с распаковкой).
func SetTimes(buildDir string, times map[string]time.Time) error {
	for rel, t := range times {
		err := os.Chtimes(filepath.Join(buildDir, filepath.FromSlash(rel)), t, t)
		if err != nil && !errors.Is(err, fs.ErrNotExist) {
			return err
		}
	}
	return nil
}
