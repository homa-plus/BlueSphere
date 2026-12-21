package bt

import (
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"sync"
)

// stateFileName — файл в каталоге build со списком файлов, записанных прошлым запуском.
// По нему находятся устаревшие файлы, а сами файлы build-команды не трогаются.
const stateFileName = ".buildtool-state.json"

type buildState struct {
	Files []string `json:"files"` // пути «пакет/файл» через «/»
}

func readState(buildDir string) (map[string]bool, error) {
	prev := make(map[string]bool)
	data, err := os.ReadFile(filepath.Join(buildDir, stateFileName))
	if errors.Is(err, fs.ErrNotExist) {
		return prev, nil
	}
	if err != nil {
		return nil, err
	}
	var st buildState
	if err := json.Unmarshal(data, &st); err != nil {
		return nil, fmt.Errorf("%s: %w", stateFileName, err)
	}
	for _, f := range st.Files {
		prev[f] = true
	}
	return prev, nil
}

func writeState(buildDir string, files []string) error {
	data, err := json.MarshalIndent(buildState{Files: files}, "", "  ")
	if err != nil {
		return err
	}
	return os.WriteFile(filepath.Join(buildDir, stateFileName), data, 0o644)
}

// WritePackages копирует содержимое каждого пакета в buildDir/<id>/ (шаг 5.1).
// Пакеты пишутся параллельно. Файлы прошлого запуска, которых больше нет в пакетах,
// удаляются (шаг 5.0 — список текущих файлов в build).
func WritePackages(buildDir string, pkgs []*Package, say Printer) error {
	if err := os.MkdirAll(buildDir, 0o755); err != nil {
		return err
	}
	prev, err := readState(buildDir)
	if err != nil {
		return err
	}

	var (
		mu      sync.Mutex
		wg      sync.WaitGroup
		written = make(map[string]bool)
		errs    []error
	)
	for _, p := range pkgs {
		wg.Add(1)
		go func(p *Package) {
			defer wg.Done()
			files, err := writePackage(buildDir, p, say)
			mu.Lock()
			defer mu.Unlock()
			for _, f := range files {
				written[f] = true
			}
			if err != nil {
				errs = append(errs, err)
			}
		}(p)
	}
	wg.Wait()
	if len(errs) > 0 {
		return errors.Join(errs...)
	}

	var stale []string
	for f := range prev {
		if !written[f] {
			stale = append(stale, f)
		}
	}
	sort.Strings(stale)
	for _, f := range stale {
		if err := os.Remove(filepath.Join(buildDir, filepath.FromSlash(f))); err != nil && !errors.Is(err, fs.ErrNotExist) {
			return err
		}
		say("удалён устаревший файл %s", f)
	}

	list := make([]string, 0, len(written))
	for f := range written {
		list = append(list, f)
	}
	sort.Strings(list)
	return writeState(buildDir, list)
}

func writePackage(buildDir string, p *Package, say Printer) ([]string, error) {
	root := filepath.Join(buildDir, p.ID)
	if err := os.MkdirAll(root, 0o755); err != nil {
		return nil, err
	}
	var files []string
	for _, e := range p.Entries {
		name, err := cleanEntryName(e.Name)
		if err != nil {
			return files, fmt.Errorf("%s: %w", p.ID, err)
		}
		data, err := e.Read()
		if err != nil {
			return files, fmt.Errorf("%s: чтение %s: %w", p.ID, name, err)
		}

		mode := fs.FileMode(0o644)
		if strings.HasPrefix(name, "tools/") {
			mode = 0o755
		}
		dst := filepath.Join(root, filepath.FromSlash(name))
		if err := os.MkdirAll(filepath.Dir(dst), 0o755); err != nil {
			return files, err
		}
		if err := os.WriteFile(dst, data, mode); err != nil {
			return files, fmt.Errorf("%s: запись %s: %w", p.ID, name, err)
		}
		if err := os.Chmod(dst, mode); err != nil {
			return files, err
		}
		say("копирую %s: %s", p.ID, name)
		files = append(files, p.ID+"/"+name)
	}
	return files, nil
}
