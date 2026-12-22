package bt

import (
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"sync"
)

// WritePackages копирует содержимое каждого пакета в buildDir/<id>/ (шаг 5.1).
// Перед копированием запоминаются существующие файлы каталогов пакетов.
// После успешного копирования удаляются файлы, которых больше нет в пакетах.
// Пакеты пишутся параллельно; состояние между запусками не сохраняется.
func WritePackages(buildDir string, pkgs []*Package, say Printer) error {
	if err := os.MkdirAll(buildDir, 0o755); err != nil {
		return err
	}

	// Снимок существующих файлов делается до копирования. Каталог пакета
	// определяется по наличию <package-id>/manifest.json. Так обнаруживаются
	// и пакеты, удалённые из текущей конфигурации, но оставшиеся в buildDir.
	// Каталоги сборочных результатов (например, target/) не затрагиваются.
	allFiles, err := listFiles(buildDir)
	if err != nil {
		return fmt.Errorf("список файлов build: %w", err)
	}
	packageRoots := make(map[string]struct{})
	for _, file := range allFiles {
		rel, err := filepath.Rel(buildDir, file)
		if err != nil {
			return err
		}
		parts := strings.Split(rel, string(filepath.Separator))
		if len(parts) == 2 && parts[1] == ManifestName {
			packageRoots[parts[0]] = struct{}{}
		}
	}

	previous := make(map[string]struct{})
	for _, file := range allFiles {
		rel, err := filepath.Rel(buildDir, file)
		if err != nil {
			return err
		}
		parts := strings.Split(rel, string(filepath.Separator))
		if len(parts) > 1 {
			if _, ok := packageRoots[parts[0]]; ok {
				previous[filepath.Clean(file)] = struct{}{}
			}
		}
	}

	var (
		mu      sync.Mutex
		wg      sync.WaitGroup
		written = make(map[string]struct{})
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
				written[filepath.Clean(filepath.Join(buildDir, filepath.FromSlash(f)))] = struct{}{}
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
	for file := range previous {
		if _, ok := written[file]; !ok {
			stale = append(stale, file)
		}
	}
	sort.Strings(stale)
	for _, file := range stale {
		if err := os.Remove(file); err != nil && !errors.Is(err, fs.ErrNotExist) {
			return fmt.Errorf("удаление устаревшего файла %s: %w", file, err)
		}
		rel, err := filepath.Rel(buildDir, file)
		if err != nil {
			rel = file
		}
		say("удалён устаревший файл %s", filepath.ToSlash(rel))
	}

	// Удаляем файл состояния, оставшийся от старых версий buildtool.
	if err := os.Remove(filepath.Join(buildDir, ".buildtool-state.json")); err != nil && !errors.Is(err, fs.ErrNotExist) {
		return err
	}
	return nil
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
		// Патчи применяются напрямую из Entry.Read в ApplyDiffs и не
		// требуют промежуточного файла в build/<id>/diff.
		if strings.HasPrefix(name, "diff/") && isDiffSuffix(filepath.Ext(name)) {
			continue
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
